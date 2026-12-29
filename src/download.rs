//! Optional pure-Rust Hugging Face model downloader (`feature = "download"`).
//!
//! Fetches the four required Orono Tiny assets from a pinned immutable commit
//! revision on Hugging Face using `ureq` + `rustls` (no OpenSSL, no `tokio`),
//! streams each file into a same-directory `.part` temporary file while computing
//! SHA-256, verifies the digest before performing an atomic rename, and cleans up
//! temporary files on any failure.

use std::env;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use url::Url;

use crate::error::OronoError;
use crate::manifest::{AssetByteLimits, OFFICIAL_ASSETS, OFFICIAL_HF_REPO, OFFICIAL_HF_REVISION};

const ENV_CACHE_DIR: &str = "ORONO_CACHE_DIR";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_REDIRECTS: u32 = 10;
/// Bounded retry count for `.part` name collisions. Names already include pid, sequence,
/// and nanoseconds; an exhausted retry loop indicates persistent interference or exhaustion.
const MAX_PART_CREATE_ATTEMPTS: u32 = 16;
/// Upper bound for the redirect `Location` header value in bytes.
const MAX_LOCATION_BYTES: usize = 8 * 1024;
const STREAM_BUF_SIZE: usize = 64 * 1024;
/// Leftover `.part` files older than this come from a killed process.
const STALE_PART_AGE: Duration = Duration::from_secs(60 * 60);
/// An asset lock older than this is treated as abandoned.
const STALE_LOCK_AGE: Duration = Duration::from_secs(10 * 60);
/// How long to wait for another process downloading the same asset.
const LOCK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const LOCK_RETRY: Duration = Duration::from_millis(100);
/// Redirect targets are accepted only on the origin host of the request or under
/// this CDN namespace.
///
/// Observed on 2026-12-14 (Japan): `huggingface.co/.../resolve/...` answers 302 to
/// `us.aws.cdn.hf.co` for the ONNX assets (Xet bridge), and 307 to a relative
/// `/api/resolve-cache/...` on the origin for `vocab.json`. Regional bridges may
/// use other prefixes, so the namespace is trusted as a whole; any other host
/// must be added here together with an observation.
const ALLOWED_REDIRECT_HOST_SUFFIX: &str = ".cdn.hf.co";

static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard that removes only the `.part` path that this process successfully created.
///
/// The guard is constructed exclusively after an exclusive (`create_new`) open succeeds;
/// collision paths and pre-existing files/symlinks are never handed to it. After a successful
/// install the guard is disarmed so it cannot remove a file later placed at the old path.
#[derive(Debug)]
struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Resolves the model cache directory according to precedence:
/// explicit argument > `ORONO_CACHE_DIR` environment variable > OS standard cache
/// (`<os_cache>/orono-tiny/<revision>`).
///
/// Unlike earlier versions this never falls back to the shared `env::temp_dir()`; when no
/// trusted cache base can be determined it returns an [`OronoError::Download`] telling the
/// caller to set `ORONO_CACHE_DIR`.
pub(crate) fn resolve_cache_dir(explicit: Option<PathBuf>) -> Result<PathBuf, OronoError> {
    let env_override = env::var(ENV_CACHE_DIR).ok();
    resolve_cache_dir_with(
        explicit,
        env_override.as_deref(),
        platform_cache_base_dir(),
        OFFICIAL_HF_REVISION,
    )
}

pub(crate) fn resolve_cache_dir_with(
    explicit: Option<PathBuf>,
    env_override: Option<&str>,
    platform_cache_base: Option<PathBuf>,
    revision: &str,
) -> Result<PathBuf, OronoError> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    if let Some(val) = env_override {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let base = platform_cache_base.ok_or_else(|| {
        OronoError::Download(format!(
            "could not determine a model cache directory; set {ENV_CACHE_DIR} to a writable directory"
        ))
    })?;
    Ok(base.join("orono-tiny").join(revision))
}

fn platform_cache_base_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library").join("Caches"))
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return Some(PathBuf::from(local));
            }
        }
        env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Local"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
            if !xdg.is_empty() {
                return Some(PathBuf::from(xdg));
            }
        }
        env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache"))
    }
}

/// Builds the pinned Hugging Face `/resolve/<revision>` base URL.
pub(crate) fn hf_resolve_base_url(repo: &str, revision: &str) -> String {
    format!("https://huggingface.co/{repo}/resolve/{revision}")
}

/// Builds the full asset URL from a base URL and file name.
pub(crate) fn asset_url(base_url: &str, filename: &str) -> String {
    format!("{}/{}", base_url.trim_end_matches('/'), filename)
}

/// Generates a unique `.part` temporary path inside `cache_dir` (same filesystem for atomic rename).
pub(crate) fn temp_part_path(cache_dir: &Path, filename: &str) -> PathBuf {
    let seq = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    cache_dir.join(format!(".{filename}.{pid}.{seq}.{nanos}.part"))
}

/// Creates `cache_dir` and any missing ancestors, applying mode 0700 to newly created
/// directories on Unix without modifying existing directories.
///
/// Limitation: standard library APIs cannot verify the owner of an existing directory or
/// reject a pre-existing world-writable directory without platform uid calls; this function
/// only guarantees that directories it creates itself are owner-only.
fn ensure_cache_dir(cache_dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(cache_dir)
}

/// Opens `path` exclusively for writing, never following or truncating an existing file or
/// symlink. On Unix the new file is created with mode 0600.
fn open_part_exclusive(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Creates a new `.part` file using an exclusive open, retrying with a fresh candidate path
/// on collisions up to [`MAX_PART_CREATE_ATTEMPTS`] times.
///
/// The [`TempFileGuard`] is only created for the path that was actually opened by this
/// process, so a collision or failure never causes another owner's file to be removed.
fn create_part_file_with(
    cache_dir: &Path,
    filename: &str,
    next_path: &mut dyn FnMut(&Path, &str) -> PathBuf,
) -> Result<(File, TempFileGuard), OronoError> {
    let mut last_collision = None;
    for _ in 0..MAX_PART_CREATE_ATTEMPTS {
        let path = next_path(cache_dir, filename);
        match open_part_exclusive(&path) {
            Ok(file) => return Ok((file, TempFileGuard::new(path))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                last_collision = Some(path);
            }
            Err(e) => {
                return Err(OronoError::io("creating temporary download file", &path, e));
            }
        }
    }
    let last = last_collision
        .map(|p| format!(" (last collision: `{}`)", p.display()))
        .unwrap_or_default();
    Err(OronoError::Download(format!(
        "could not create a unique temporary file for `{filename}` in `{}` after {MAX_PART_CREATE_ATTEMPTS} attempts{last}",
        cache_dir.display()
    )))
}

/// Computes the lowercase hexadecimal SHA-256 digest of a file via streaming I/O.
fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; STREAM_BUF_SIZE];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(digest_to_hex(hasher.finalize().as_slice()))
}

fn digest_to_hex(digest: &[u8]) -> String {
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn cached_file_valid(path: &Path, expected_sha256: &str, max_bytes: u64) -> bool {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= max_bytes => {}
        _ => return false,
    }
    match sha256_file_hex(path) {
        Ok(actual) => actual.eq_ignore_ascii_case(expected_sha256),
        Err(_) => false,
    }
}

/// Removes `.part` files left behind by killed processes.
///
/// Only files older than [`STALE_PART_AGE`] are touched, so an active download
/// in this or another process keeps its temporary file.
fn cleanup_stale_parts(cache_dir: &Path) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "part") {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= STALE_PART_AGE);
        if stale {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Cross-process lock for one asset download, released on drop.
///
/// The lock is a `create_new` file recording the owner pid. A lock older than
/// [`STALE_LOCK_AGE`] is reclaimed; this bounds the wait after a crash without
/// platform-specific pid checks.
#[derive(Debug)]
struct AssetLock {
    path: PathBuf,
}

impl AssetLock {
    fn acquire(cache_dir: &Path, filename: &str) -> Result<Self, OronoError> {
        Self::acquire_with(cache_dir, filename, LOCK_TIMEOUT, LOCK_RETRY)
    }

    fn acquire_with(
        cache_dir: &Path,
        filename: &str,
        timeout: Duration,
        retry: Duration,
    ) -> Result<Self, OronoError> {
        let path = cache_dir.join(format!(".{filename}.lock"));
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = write!(file, "{}", std::process::id());
                    return Ok(Self { path });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    if lock_is_stale(&path) {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(OronoError::Download(format!(
                            "timed out waiting for another process downloading `{filename}`"
                        )));
                    }
                    std::thread::sleep(retry);
                }
                Err(err) => return Err(OronoError::io("creating asset lock", &path, err)),
            }
        }
    }
}

impl Drop for AssetLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn lock_is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= STALE_LOCK_AGE)
}

/// Ensures all four official Orono Tiny assets exist and match their pinned SHA-256 digests
/// in the resolved cache directory, downloading missing or invalid files from Hugging Face.
pub(crate) fn ensure_official_models(cache_dir: Option<PathBuf>) -> Result<PathBuf, OronoError> {
    let target_dir = resolve_cache_dir(cache_dir)?;
    let base_url = hf_resolve_base_url(OFFICIAL_HF_REPO, OFFICIAL_HF_REVISION);
    ensure_assets_from_base_url(&target_dir, &base_url, &OFFICIAL_ASSETS)?;
    Ok(target_dir)
}

/// Ensures all `(filename, expected_sha256)` assets are cached and verified under `cache_dir`,
/// downloading any missing or stale assets from `base_url`.
pub(crate) fn ensure_assets_from_base_url(
    cache_dir: &Path,
    base_url: &str,
    assets: &[(&str, &str)],
) -> Result<(), OronoError> {
    ensure_assets_with_max_bytes(
        cache_dir,
        base_url,
        assets,
        AssetByteLimits::OFFICIAL.max_bytes(),
    )
}

/// Same as [`ensure_assets_from_base_url`] with an explicit per-asset body cap.
pub(crate) fn ensure_assets_with_max_bytes(
    cache_dir: &Path,
    base_url: &str,
    assets: &[(&str, &str)],
    max_bytes: u64,
) -> Result<(), OronoError> {
    ensure_assets_with_max_bytes_and_part_path(
        cache_dir,
        base_url,
        assets,
        max_bytes,
        &mut |dir, name| temp_part_path(dir, name),
    )
}

/// Same as [`ensure_assets_with_max_bytes`] with an injectable `.part` path provider for tests.
pub(crate) fn ensure_assets_with_max_bytes_and_part_path(
    cache_dir: &Path,
    base_url: &str,
    assets: &[(&str, &str)],
    max_bytes: u64,
    next_part_path: &mut dyn FnMut(&Path, &str) -> PathBuf,
) -> Result<(), OronoError> {
    for (name, _) in assets {
        validate_asset_filename(name)?;
    }
    // Official assets use their per-asset limit from the shared table; custom
    // assets (test servers) fall back to the caller's single cap.
    let limit_for = |name: &str| {
        AssetByteLimits::OFFICIAL
            .for_asset(name)
            .unwrap_or(max_bytes)
    };
    // Fast path: if every asset is already cached and matches SHA-256, do zero network I/O.
    // There is a TOCTOU window between this check and the per-file download below, but
    // it is benign: each file is re-verified by SHA-256 before the atomic rename, so a
    // replaced or corrupted file simply triggers a re-download rather than a silent failure.
    if assets
        .iter()
        .all(|(name, expected)| cached_file_valid(&cache_dir.join(name), expected, limit_for(name)))
    {
        return Ok(());
    }

    ensure_cache_dir(cache_dir)
        .map_err(|e| OronoError::io("creating cache directory", cache_dir, e))?;
    cleanup_stale_parts(cache_dir);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .redirects(0)
        .user_agent(concat!("orono-tiny/", env!("CARGO_PKG_VERSION")))
        .build();

    for &(filename, expected_sha256) in assets {
        let dest = cache_dir.join(filename);
        if cached_file_valid(&dest, expected_sha256, limit_for(filename)) {
            continue;
        }
        // One downloader per asset across processes; the lock is released on
        // drop, including the error path.
        let _lock = AssetLock::acquire(cache_dir, filename)?;
        // Another process may have completed the download while we waited.
        if cached_file_valid(&dest, expected_sha256, limit_for(filename)) {
            continue;
        }
        let url = asset_url(base_url, filename);
        download_and_verify_one(
            &agent,
            &url,
            cache_dir,
            &dest,
            filename,
            expected_sha256,
            limit_for(filename),
            next_part_path,
        )?;
    }

    Ok(())
}

/// Accepts only a single plain path component so joining onto `cache_dir` cannot escape it.
pub(crate) fn validate_asset_filename(filename: &str) -> Result<(), OronoError> {
    let mut components = Path::new(filename).components();
    let single_normal = matches!(
        (components.next(), components.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    let bad_char = filename
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '\0'));
    if filename.is_empty() || !single_normal || bad_char {
        return Err(OronoError::Download(format!(
            "invalid asset file name `{filename}`: must be a single path component"
        )));
    }
    Ok(())
}

/// Host allow-list check shared by redirects.
fn host_allowed(host: &str, origin_host: &str) -> bool {
    let apex = ALLOWED_REDIRECT_HOST_SUFFIX.trim_start_matches('.');
    host == origin_host || host == apex || host.ends_with(ALLOWED_REDIRECT_HOST_SUFFIX)
}

/// Explicit ports are allowed only for the origin's own authority (local test
/// servers) or the scheme's default port; an arbitrary port on a trusted host
/// would widen the reachable surface without need.
///
/// The origin exception requires the same scheme as well: `http://host:9999`
/// does not legitimize `https://host:9999`.
fn port_allowed(target: &Url, origin: &Url) -> bool {
    let Some(port) = target.port() else {
        return true;
    };
    if target.scheme() == origin.scheme()
        && target.host_str() == origin.host_str()
        && Some(port) == origin.port()
    {
        return true;
    }
    matches!((target.scheme(), port), ("https", 443) | ("http", 80))
}

/// Resolves a `Location` header against `current` and enforces the redirect policy.
///
/// `origin` is the initially requested URL: its host is always allowed and its
/// explicit port stays usable so local/test servers keep working. Both the
/// target and the origin go through the same WHATWG parser the HTTP client uses,
/// so the validated host is the host that will be contacted.
fn resolve_redirect(current: &str, origin: &str, location: &str) -> Result<String, OronoError> {
    let deny =
        |why: &str| OronoError::Download(format!("redirect to `{location}` rejected: {why}"));
    let current = Url::parse(current).map_err(|_| deny("unparsable current URL"))?;
    let origin = Url::parse(origin).map_err(|_| deny("unparsable origin URL"))?;
    // Preserve the supported forms: absolute-path references and absolute
    // http(s) URLs. Other relative forms stay rejected (PBI-53).
    let target = if location.starts_with('/') && !location.starts_with("//") {
        current
            .join(location)
            .map_err(|_| deny("unparsable target"))?
    } else if location.starts_with("https://") || location.starts_with("http://") {
        Url::parse(location).map_err(|_| deny("unparsable target"))?
    } else {
        return Err(deny("unsupported Location form"));
    };
    if current.scheme() == "https" && target.scheme() != "https" {
        return Err(deny("scheme downgrade"));
    }
    // No legitimate redirect needs userinfo.
    if !target.username().is_empty() || target.password().is_some() {
        return Err(deny("authority contains userinfo or unsafe characters"));
    }
    if !host_allowed(
        target.host_str().unwrap_or_default(),
        origin.host_str().unwrap_or_default(),
    ) {
        return Err(deny("host is not allowed"));
    }
    if !port_allowed(&target, &origin) {
        return Err(deny("port is not allowed"));
    }
    Ok(target.to_string())
}

fn check_location_length(location: &str, filename: &str) -> Result<(), OronoError> {
    if location.len() > MAX_LOCATION_BYTES {
        return Err(OronoError::Download(format!(
            "Location header while fetching `{filename}` exceeds the {MAX_LOCATION_BYTES} byte limit"
        )));
    }
    Ok(())
}

fn fetch_following_redirects(
    agent: &ureq::Agent,
    url: &str,
    filename: &str,
) -> Result<ureq::Response, OronoError> {
    if Url::parse(url).is_err() {
        return Err(OronoError::Download(format!("invalid URL `{url}`")));
    }
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = match agent.get(&current).call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, resp)) => {
                return Err(OronoError::Download(format!(
                    "HTTP {code} ({}) while fetching `{filename}` from `{current}`",
                    resp.status_text()
                )));
            }
            Err(ureq::Error::Transport(transport)) => {
                return Err(OronoError::Download(format!(
                    "transport error while fetching `{filename}` from `{current}`: {transport}"
                )));
            }
        };
        if (300..400).contains(&response.status()) {
            let location = response.header("Location").ok_or_else(|| {
                OronoError::Download(format!(
                    "redirect without Location while fetching `{filename}`"
                ))
            })?;
            check_location_length(location, filename)?;
            current = resolve_redirect(&current, url, location)?;
            continue;
        }
        return Ok(response);
    }
    Err(OronoError::Download(format!(
        "too many redirects while fetching `{filename}`"
    )))
}

#[allow(clippy::too_many_arguments)]
fn download_and_verify_one(
    agent: &ureq::Agent,
    url: &str,
    cache_dir: &Path,
    dest: &Path,
    filename: &str,
    expected_sha256: &str,
    max_bytes: u64,
    next_part_path: &mut dyn FnMut(&Path, &str) -> PathBuf,
) -> Result<(), OronoError> {
    let response = fetch_following_redirects(agent, url, filename)?;

    let expected_len = response
        .header("Content-Length")
        .and_then(|v| v.trim().parse::<u64>().ok());
    if let Some(declared) = expected_len {
        if declared > max_bytes {
            return Err(OronoError::Download(format!(
                "`{filename}` declares {declared} bytes, exceeding the {max_bytes} byte limit"
            )));
        }
    }

    let (out, mut guard) = create_part_file_with(cache_dir, filename, next_part_path)?;
    let part_path = guard.path().to_path_buf();

    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;

    {
        let mut out = out;
        // Content-Length is untrusted; the cap applies to bytes actually read (+1 to detect overflow).
        let mut reader = response.into_reader().take(max_bytes.saturating_add(1));
        let mut buf = [0u8; STREAM_BUF_SIZE];
        loop {
            let n = reader.read(&mut buf).map_err(|e| {
                OronoError::Download(format!(
                    "stream read error while fetching `{filename}`: {e}"
                ))
            })?;
            if n == 0 {
                break;
            }
            total_bytes += n as u64;
            if total_bytes > max_bytes {
                return Err(OronoError::Download(format!(
                    "`{filename}` exceeded the {max_bytes} byte limit; aborting download"
                )));
            }
            out.write_all(&buf[..n])
                .map_err(|e| OronoError::io("writing temporary download file", &part_path, e))?;
            hasher.update(&buf[..n]);
        }
        out.flush()
            .map_err(|e| OronoError::io("flushing temporary download file", &part_path, e))?;
    }

    if let Some(declared) = expected_len {
        if total_bytes != declared {
            return Err(OronoError::Download(format!(
                "truncated download for `{filename}`: expected {declared} bytes, received {total_bytes} bytes"
            )));
        }
    }

    let actual_hex = digest_to_hex(hasher.finalize().as_slice());
    if !actual_hex.eq_ignore_ascii_case(expected_sha256) {
        return Err(OronoError::ChecksumMismatch {
            file: filename.to_string(),
            expected: expected_sha256.to_ascii_lowercase(),
            actual: actual_hex,
        });
    }

    install_part(&part_path, dest, expected_sha256, max_bytes, |from, to| {
        fs::rename(from, to)
    })?;
    // The verified file was renamed away; disarm so a later file placed at the old
    // `.part` path by another process is not removed when the guard drops.
    guard.disarm();
    Ok(())
}

/// Moves a verified `.part` file into place. `rename` is injectable for fault-injection tests.
/// The `.part` file is left for the caller's guard to remove on any error or when another
/// process already installed a valid file.
fn install_part<F>(
    part_path: &Path,
    dest: &Path,
    expected_sha256: &str,
    max_bytes: u64,
    rename: F,
) -> Result<(), OronoError>
where
    F: Fn(&Path, &Path) -> io::Result<()>,
{
    let first_err = match rename(part_path, dest) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    // On Windows, `rename` fails if `dest` exists. A valid file placed by another process
    // is kept untouched; only a stale or corrupt `dest` is replaced. Use the
    // asset's own cap so a coincidentally matching oversized file is not trusted.
    if cached_file_valid(dest, expected_sha256, max_bytes) {
        return Ok(());
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
        return rename(part_path, dest)
            .map_err(|e| OronoError::io("renaming downloaded file", dest, e));
    }
    Err(OronoError::io("renaming downloaded file", dest, first_err))
}

/// Classifies errors from the initial cache load that a fresh download could fix.
///
/// Exhaustive without a wildcard so a newly added [`OronoError`] variant forces an explicit
/// recovery decision at compile time.
#[cfg(feature = "download")]
pub(crate) fn is_cache_recoverable_error(err: &OronoError) -> bool {
    match err {
        OronoError::MissingModelFile(_)
        | OronoError::ChecksumMismatch { .. }
        | OronoError::ModelFormat { .. } => true,
        OronoError::InvalidConfig(_)
        | OronoError::InvalidVocab(_)
        | OronoError::UnsupportedRuntime(_)
        | OronoError::BackendInit(_)
        | OronoError::Inference(_)
        | OronoError::UnexpectedOutputShape { .. }
        | OronoError::InputTooLarge { .. }
        | OronoError::BudgetExceeded(_)
        | OronoError::Download(_)
        | OronoError::Io { .. } => false,
    }
}

/// Loads the cached bundle once; only failures that re-downloading could fix fall back to
/// `download` followed by a single reload. Any other error is returned unchanged.
#[cfg(feature = "download")]
pub(crate) fn load_with_cache_fallback<T>(
    dir: &Path,
    mut load: impl FnMut(&Path) -> Result<T, OronoError>,
    mut download: impl FnMut(&Path) -> Result<(), OronoError>,
) -> Result<T, OronoError> {
    match load(dir) {
        Ok(loaded) => Ok(loaded),
        Err(err) if is_cache_recoverable_error(&err) => {
            download(dir)?;
            load(dir)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::sha256_hex;

    #[test]
    fn cache_dir_precedence_prefers_explicit_then_env_then_platform_default() {
        let explicit = PathBuf::from("/custom/explicit");
        let platform = Some(PathBuf::from("/os/cache"));

        // Explicit wins over env & platform
        assert_eq!(
            resolve_cache_dir_with(
                Some(explicit.clone()),
                Some("/from/env"),
                platform.clone(),
                "rev123"
            )
            .unwrap(),
            explicit
        );

        // Env wins over platform when explicit is None
        assert_eq!(
            resolve_cache_dir_with(None, Some("/from/env"), platform.clone(), "rev123").unwrap(),
            PathBuf::from("/from/env")
        );

        // Blank env falls back to platform standard `<base>/orono-tiny/<revision>`
        assert_eq!(
            resolve_cache_dir_with(None, Some("   "), platform.clone(), "rev123").unwrap(),
            PathBuf::from("/os/cache/orono-tiny/rev123")
        );
        assert_eq!(
            resolve_cache_dir_with(None, Some(""), platform.clone(), "rev123").unwrap(),
            PathBuf::from("/os/cache/orono-tiny/rev123")
        );
        assert_eq!(
            resolve_cache_dir_with(None, None, platform, "rev123").unwrap(),
            PathBuf::from("/os/cache/orono-tiny/rev123")
        );
    }

    #[test]
    fn cached_file_valid_rejects_oversized_files_before_hashing() {
        let dir = std::env::temp_dir().join(format!(
            "orono_tiny_cached_valid_{}_{}",
            std::process::id(),
            PART_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("asset.onnx");
        fs::write(&path, b"small").unwrap();
        let sha = sha256_hex(b"small");
        assert!(cached_file_valid(&path, &sha, 5));
        assert!(
            !cached_file_valid(&path, &sha, 4),
            "the size limit is checked before the digest is trusted"
        );
        assert!(!cached_file_valid(&path, &sha256_hex(b"other"), 5));
        assert!(!cached_file_valid(&dir.join("missing"), &sha, 5));
        fs::remove_dir_all(&dir).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orono_tiny_{tag}_{}_{}",
            std::process::id(),
            PART_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn age_file(path: &Path, age: Duration) {
        let modified = SystemTime::now() - age - Duration::from_secs(1);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
    }

    #[test]
    fn stale_part_files_are_removed_and_fresh_ones_survive() {
        let dir = temp_dir("parts");
        let stale = dir.join(".a.1.2.3.part");
        let fresh = dir.join(".b.1.2.3.part");
        fs::write(&stale, b"old").unwrap();
        fs::write(&fresh, b"new").unwrap();
        age_file(&stale, STALE_PART_AGE);
        cleanup_stale_parts(&dir);
        assert!(!stale.exists(), "a stale .part file must be removed");
        assert!(fresh.exists(), "an active .part file must survive");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn asset_lock_is_exclusive_and_released() {
        let dir = temp_dir("lock");
        let held = AssetLock::acquire_with(
            &dir,
            "asset.onnx",
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap();
        let err = AssetLock::acquire_with(
            &dir,
            "asset.onnx",
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap_err();
        assert!(matches!(err, OronoError::Download(_)), "{err:?}");
        drop(held);
        let again = AssetLock::acquire_with(
            &dir,
            "asset.onnx",
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap();
        drop(again);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stale_asset_lock_is_reclaimed() {
        let dir = temp_dir("stale_lock");
        let path = dir.join(".asset.onnx.lock");
        fs::write(&path, b"999999").unwrap();
        age_file(&path, STALE_LOCK_AGE);
        let lock = AssetLock::acquire_with(
            &dir,
            "asset.onnx",
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap();
        drop(lock);
        assert!(!path.exists(), "the reclaimed lock is removed on drop");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cache_dir_resolution_errors_without_shared_temp_fallback() {
        for (env_override, platform) in [(None, None), (Some(""), None), (Some("   \t"), None)] {
            let err = resolve_cache_dir_with(None, env_override, platform, "rev123").unwrap_err();
            let OronoError::Download(message) = &err else {
                panic!("expected Download error, got {err:?}");
            };
            assert!(
                message.contains("ORONO_CACHE_DIR"),
                "error must tell user to set ORONO_CACHE_DIR: {message}"
            );
        }
        // Explicit argument and non-blank env still succeed without a platform base.
        assert_eq!(
            resolve_cache_dir_with(Some("/x".into()), None, None, "rev").unwrap(),
            PathBuf::from("/x")
        );
        assert_eq!(
            resolve_cache_dir_with(None, Some(" /env "), None, "rev").unwrap(),
            PathBuf::from("/env")
        );
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "orono_tiny_unit_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn create_part_file_retries_on_collision_without_touching_existing_file() {
        let dir = unique_test_dir("collision_file");
        let existing = dir.join(".vocab.json.collide.part");
        fs::write(&existing, b"other-owner").unwrap();
        let fresh = dir.join(".vocab.json.fresh.part");

        let mut candidates = vec![existing.clone(), fresh.clone()].into_iter();
        let (file, guard) = create_part_file_with(&dir, "vocab.json", &mut |_, _| {
            candidates.next().expect("candidate path")
        })
        .expect("collision must be retried with a fresh name");
        drop(file);
        assert_eq!(guard.path(), fresh.as_path());
        assert_eq!(fs::read(&existing).unwrap(), b"other-owner");
        assert!(fresh.exists());
        drop(guard);
        assert!(existing.exists(), "existing file must never be deleted");
        assert_eq!(fs::read(&existing).unwrap(), b"other-owner");
        assert!(!fresh.exists(), "own file must be removed on failure/drop");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn create_part_file_does_not_follow_or_replace_symlink_on_collision() {
        use std::os::unix::fs::symlink;

        let dir = unique_test_dir("collision_symlink");
        let target = dir.join("precious.bin");
        fs::write(&target, b"precious").unwrap();
        let link = dir.join(".vocab.json.link.part");
        symlink(&target, &link).unwrap();
        let fresh = dir.join(".vocab.json.retry.part");

        let mut candidates = vec![link.clone(), fresh.clone()].into_iter();
        let (file, guard) = create_part_file_with(&dir, "vocab.json", &mut |_, _| {
            candidates.next().expect("candidate path")
        })
        .expect("symlink collision must retry");
        drop(file);
        assert_eq!(guard.path(), fresh.as_path());
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "colliding symlink must be preserved as a symlink"
        );
        assert_eq!(fs::read(&target).unwrap(), b"precious");
        drop(guard);
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(fs::read(&target).unwrap(), b"precious");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_part_file_fails_after_bounded_collisions_and_preserves_files() {
        let dir = unique_test_dir("collision_limit");
        let paths: Vec<PathBuf> = (0..MAX_PART_CREATE_ATTEMPTS)
            .map(|i| dir.join(format!(".vocab.json.{i}.part")))
            .collect();
        for path in &paths {
            fs::write(path, b"keep").unwrap();
        }

        let err = create_part_file_with(&dir, "vocab.json", &mut |_, _| {
            // Always collide on the first existing candidate.
            paths[0].clone()
        })
        .unwrap_err();
        assert!(
            matches!(err, OronoError::Download(_)),
            "expected Download error, got {err:?}"
        );
        for path in &paths {
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn guard_removes_only_the_path_it_created() {
        let dir = unique_test_dir("guard_own_only");
        let own = dir.join("own.part");
        let other = dir.join("other.part");
        fs::write(&other, b"other").unwrap();

        let file = File::create(&own).unwrap();
        let guard = TempFileGuard::new(own.clone());
        drop(file);
        assert!(own.exists());
        drop(guard);
        assert!(!own.exists());
        assert_eq!(fs::read(&other).unwrap(), b"other");

        // A disarmed guard leaves even its own path alone.
        let own2 = dir.join("own2.part");
        fs::write(&own2, b"renamed-away-then-recreated").unwrap();
        let mut guard = TempFileGuard::new(own2.clone());
        guard.disarm();
        drop(guard);
        assert!(own2.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_new_cache_dirs_are_0700_parts_0600_and_existing_dirs_unchanged() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique_test_dir("perms");
        let existing_parent = root.join("existing");
        fs::create_dir_all(&existing_parent).unwrap();
        fs::set_permissions(&existing_parent, fs::Permissions::from_mode(0o755)).unwrap();

        let new_cache = existing_parent.join("a").join("b");
        ensure_cache_dir(&new_cache).unwrap();
        for dir in [existing_parent.join("a"), new_cache.clone()] {
            let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "new dir {} mode", dir.display());
        }
        let parent_mode = fs::metadata(&existing_parent).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            parent_mode, 0o755,
            "existing directory permissions must not change"
        );

        let (file, guard) = create_part_file_with(&new_cache, "vocab.json", &mut |dir, name| {
            temp_part_path(dir, name)
        })
        .expect("create part file");
        let mode = fs::metadata(guard.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "part file must be created with 0600");
        drop(file);
        drop(guard);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn redirect_location_length_boundary_is_enforced() {
        let at_limit = format!("/{}", "a".repeat(MAX_LOCATION_BYTES - 1));
        assert_eq!(at_limit.len(), MAX_LOCATION_BYTES);
        assert!(check_location_length(&at_limit, "f.bin").is_ok());

        let over_limit = format!("/{}", "a".repeat(MAX_LOCATION_BYTES));
        assert_eq!(over_limit.len(), MAX_LOCATION_BYTES + 1);
        let err = check_location_length(&over_limit, "f.bin").unwrap_err();
        assert!(
            matches!(err, OronoError::Download(_)),
            "expected Download error, got {err:?}"
        );
        assert!(err.to_string().contains(&MAX_LOCATION_BYTES.to_string()));
    }

    #[test]
    fn pinned_hf_url_uses_immutable_commit_hash_not_main() {
        assert_eq!(OFFICIAL_HF_REVISION.len(), 40);
        assert!(OFFICIAL_HF_REVISION
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_ne!(OFFICIAL_HF_REVISION, "main");

        let base = hf_resolve_base_url(OFFICIAL_HF_REPO, OFFICIAL_HF_REVISION);
        let url = asset_url(&base, "koume_int8_light.onnx");
        assert_eq!(
            url,
            format!(
                "https://huggingface.co/Mori-kamiyama/orono-tiny/resolve/{OFFICIAL_HF_REVISION}/koume_int8_light.onnx"
            )
        );
        // Trailing slash normalization
        assert_eq!(
            asset_url("http://127.0.0.1:8080/rev/", "vocab.json"),
            "http://127.0.0.1:8080/rev/vocab.json"
        );
    }

    #[test]
    fn temp_part_path_stays_in_same_cache_dir_and_is_unique() {
        let dir = Path::new("/tmp/cache-dir");
        let p1 = temp_part_path(dir, "vocab.json");
        let p2 = temp_part_path(dir, "vocab.json");
        assert_eq!(p1.parent(), Some(dir));
        assert_eq!(p2.parent(), Some(dir));
        assert_ne!(p1, p2);
        assert!(p1.to_string_lossy().ends_with(".part"));
    }

    #[test]
    fn asset_filename_validation_rejects_traversal_and_separators() {
        for ok in ["vocab.json", "koume_int8_light.onnx"] {
            assert!(validate_asset_filename(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", ".", "..", "../x", "a/b", "/abs", "a\\b", "C:evil", "..\\x", "a\0b",
        ] {
            assert!(validate_asset_filename(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn redirect_policy_allows_origin_and_cdn_hosts_only() {
        let origin = "https://huggingface.co/r/resolve/rev/f";
        assert!(resolve_redirect(origin, origin, "https://us.aws.cdn.hf.co/x?y=1").is_ok());
        assert!(resolve_redirect(origin, origin, "https://cdn.hf.co/x").is_ok());
        assert!(resolve_redirect(origin, origin, "https://us.aws.cdn.hf.co:443/x").is_ok());
        assert_eq!(
            resolve_redirect(origin, origin, "/api/resolve-cache/f").unwrap(),
            "https://huggingface.co/api/resolve-cache/f"
        );
        for denied in [
            "https://evil.example/x",
            "https://hf.co.evil.example/x",
            "https://evilhf.co/x",
            "https://huggingface.co@evil.example/x",
            "//evil.example/x",
            "http://huggingface.co/x",
            "https://hf.co/x",
            "https://us.aws.cdn.hf.co:8443/x",
            "https://huggingface.co:8443/x",
        ] {
            assert!(
                resolve_redirect(origin, origin, denied).is_err(),
                "{denied}"
            );
        }
    }

    #[test]
    fn redirect_policy_keeps_the_origin_authority_only() {
        let origin = "http://127.0.0.1:9999/resolve/pinned-rev/f";
        assert!(resolve_redirect(origin, origin, "/resolve/pinned-rev/real").is_ok());
        assert!(resolve_redirect(origin, origin, "http://127.0.0.1:9999/x").is_ok());
        assert!(resolve_redirect(origin, origin, "http://127.0.0.1:80/x").is_ok());
        assert!(resolve_redirect(origin, origin, "https://127.0.0.1:443/x").is_ok());
        assert!(resolve_redirect(origin, origin, "http://127.0.0.1:9998/x").is_err());
        // Same host and port but another scheme is not the origin authority.
        assert!(resolve_redirect(origin, origin, "https://127.0.0.1:9999/x").is_err());
    }

    #[test]
    fn redirect_policy_rejects_authorities_that_parsers_may_split_differently() {
        let origin = "https://huggingface.co/r/resolve/rev/f";
        // Parsed with the same WHATWG parser as the HTTP client: `\` is a path
        // separator (host `evil.example`), tabs/spaces are stripped into
        // userinfo, and any userinfo is rejected outright.
        for location in [
            "https://evil.example\\@us.cdn.hf.co/x",
            "https://evil.example\t@us.cdn.hf.co/x",
            "https://evil.example @us.cdn.hf.co/x",
            "https://user@us.cdn.hf.co/x",
        ] {
            assert!(
                resolve_redirect(origin, origin, location).is_err(),
                "{location:?} must be rejected"
            );
        }
    }

    #[test]
    fn install_part_reports_second_rename_error_and_keeps_valid_dest() {
        use std::cell::Cell;
        let dir = env::temp_dir().join(format!("orono_tiny_install_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let part = dir.join("p.part");
        let dest = dir.join("d.bin");
        fs::write(&part, b"new").unwrap();
        fs::write(&dest, b"stale").unwrap();

        let calls = Cell::new(0);
        let err = install_part(&part, &dest, &sha256_hex(b"new"), 3, |_, _| {
            calls.set(calls.get() + 1);
            Err(io::Error::other(format!("fail-{}", calls.get())))
        })
        .unwrap_err();
        assert!(err.to_string().contains("fail-2"), "{err}");

        // A valid dest placed by another process must survive when it fits the cap.
        fs::write(&dest, b"new").unwrap();
        let ok = install_part(&part, &dest, &sha256_hex(b"new"), 3, |_, _| {
            Err(io::Error::other("busy"))
        });
        assert!(ok.is_ok());
        assert_eq!(fs::read(&dest).unwrap(), b"new");

        // A matching digest does not make an oversized dest acceptable.
        let err = install_part(&part, &dest, &sha256_hex(b"new"), 2, |_, _| {
            Err(io::Error::other("busy"))
        })
        .unwrap_err();
        assert!(err.to_string().contains("busy"), "{err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_sha256_file_matches_in_memory_sha256() {
        let dir = env::temp_dir().join(format!("orono_tiny_sha_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.bin");
        let payload: Vec<u8> = (0u8..=255).cycle().take(150_000).collect();
        fs::write(&file, &payload).unwrap();

        let streamed = sha256_file_hex(&file).unwrap();
        assert_eq!(streamed, sha256_hex(&payload));

        let _ = fs::remove_dir_all(&dir);
    }
}
