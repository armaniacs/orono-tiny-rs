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

use crate::error::OronoError;
use crate::manifest::{OFFICIAL_ASSETS, OFFICIAL_HF_REPO, OFFICIAL_HF_REVISION};

const ENV_CACHE_DIR: &str = "ORONO_CACHE_DIR";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_REDIRECTS: u32 = 10;
const STREAM_BUF_SIZE: usize = 64 * 1024;
/// Per-asset body cap; the largest official asset is ~9.6 MB, so this leaves wide headroom
/// while still bounding disk use before SHA-256 verification can run.
pub(crate) const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;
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

/// RAII guard that removes the `.part` temporary file on drop. After a successful rename the
/// path no longer exists, so the removal is a harmless no-op.
struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Resolves the model cache directory according to precedence:
/// explicit argument > `ORONO_CACHE_DIR` environment variable > OS standard cache
/// (`<os_cache>/orono-tiny/<revision>`).
pub(crate) fn resolve_cache_dir(explicit: Option<PathBuf>) -> PathBuf {
    let env_override = env::var(ENV_CACHE_DIR).ok();
    resolve_cache_dir_with(
        explicit,
        env_override.as_deref(),
        platform_cache_base_dir(),
        OFFICIAL_HF_REVISION,
    )
}

fn resolve_cache_dir_with(
    explicit: Option<PathBuf>,
    env_override: Option<&str>,
    platform_cache_base: Option<PathBuf>,
    revision: &str,
) -> PathBuf {
    if let Some(dir) = explicit {
        return dir;
    }
    if let Some(val) = env_override {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let base = platform_cache_base.unwrap_or_else(env::temp_dir);
    base.join("orono-tiny").join(revision)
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
fn temp_part_path(cache_dir: &Path, filename: &str) -> PathBuf {
    let seq = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    cache_dir.join(format!(".{filename}.{pid}.{seq}.{nanos}.part"))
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

fn cached_file_valid(path: &Path, expected_sha256: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    match sha256_file_hex(path) {
        Ok(actual) => actual.eq_ignore_ascii_case(expected_sha256),
        Err(_) => false,
    }
}

/// Ensures all four official Orono Tiny assets exist and match their pinned SHA-256 digests
/// in the resolved cache directory, downloading missing or invalid files from Hugging Face.
pub(crate) fn ensure_official_models(cache_dir: Option<PathBuf>) -> Result<PathBuf, OronoError> {
    let target_dir = resolve_cache_dir(cache_dir);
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
    ensure_assets_with_max_bytes(cache_dir, base_url, assets, MAX_ASSET_BYTES)
}

/// Same as [`ensure_assets_from_base_url`] with an explicit per-asset body cap.
pub(crate) fn ensure_assets_with_max_bytes(
    cache_dir: &Path,
    base_url: &str,
    assets: &[(&str, &str)],
    max_bytes: u64,
) -> Result<(), OronoError> {
    for (name, _) in assets {
        validate_asset_filename(name)?;
    }
    // Fast path: if every asset is already cached and matches SHA-256, do zero network I/O.
    // There is a TOCTOU window between this check and the per-file download below, but
    // it is benign: each file is re-verified by SHA-256 before the atomic rename, so a
    // replaced or corrupted file simply triggers a re-download rather than a silent failure.
    if assets
        .iter()
        .all(|(name, expected)| cached_file_valid(&cache_dir.join(name), expected))
    {
        return Ok(());
    }

    fs::create_dir_all(cache_dir)
        .map_err(|e| OronoError::io("creating cache directory", cache_dir, e))?;

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .redirects(0)
        .user_agent(concat!("orono-tiny/", env!("CARGO_PKG_VERSION")))
        .build();

    for &(filename, expected_sha256) in assets {
        let dest = cache_dir.join(filename);
        if cached_file_valid(&dest, expected_sha256) {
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
            max_bytes,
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

/// Splits `scheme://authority/rest` into `(scheme, authority, path_and_query)`.
fn split_url(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let idx = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some((scheme, &rest[..idx], &rest[idx..]))
}

fn host_of_authority(authority: &str) -> String {
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    host.to_ascii_lowercase()
}

fn host_allowed(host: &str, origin_host: &str) -> bool {
    let apex = ALLOWED_REDIRECT_HOST_SUFFIX.trim_start_matches('.');
    host == origin_host || host == apex || host.ends_with(ALLOWED_REDIRECT_HOST_SUFFIX)
}

/// Port written in `authority` (`host:port`, `[v6]:port`), if any.
fn port_of_authority(authority: &str) -> Option<&str> {
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let port = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split_once(']')?.1.strip_prefix(':')?
    } else {
        host_port.rsplit_once(':')?.1
    };
    (!port.is_empty()).then_some(port)
}

/// Explicit ports are allowed only for the origin's own authority (local test
/// servers) or the scheme's default port; an arbitrary port on a trusted host
/// would widen the reachable surface without need.
///
/// The origin exception requires the same scheme as well: `http://host:9999`
/// does not legitimize `https://host:9999`.
fn port_allowed(target: SchemeAuthority<'_>, origin: SchemeAuthority<'_>) -> bool {
    let Some(port) = port_of_authority(target.authority) else {
        return true;
    };
    if target.scheme == origin.scheme
        && host_of_authority(target.authority) == host_of_authority(origin.authority)
        && Some(port) == port_of_authority(origin.authority)
    {
        return true;
    }
    matches!((target.scheme, port), ("https", "443") | ("http", "80"))
}

/// Named fields keep the target and origin arguments of [`port_allowed`] from
/// being swapped silently (both are plain string slices).
#[derive(Clone, Copy)]
struct SchemeAuthority<'a> {
    scheme: &'a str,
    authority: &'a str,
}

/// Resolves a `Location` header against `current` and enforces the redirect policy.
///
/// `origin` is the initially requested URL: its host is always allowed and its
/// explicit port stays usable so local/test servers keep working.
fn resolve_redirect(current: &str, origin: &str, location: &str) -> Result<String, OronoError> {
    let deny =
        |why: &str| OronoError::Download(format!("redirect to `{location}` rejected: {why}"));
    let (cur_scheme, cur_authority, _) =
        split_url(current).ok_or_else(|| deny("unparsable current URL"))?;
    let (origin_scheme, origin_authority, _) =
        split_url(origin).ok_or_else(|| deny("unparsable origin URL"))?;
    let origin_host = host_of_authority(origin_authority);
    let target = if location.starts_with('/') && !location.starts_with("//") {
        format!("{cur_scheme}://{cur_authority}{location}")
    } else if location.starts_with("https://") || location.starts_with("http://") {
        location.to_string()
    } else {
        return Err(deny("unsupported Location form"));
    };
    let (scheme, authority, _) = split_url(&target).ok_or_else(|| deny("unparsable target"))?;
    if cur_scheme == "https" && scheme != "https" {
        return Err(deny("scheme downgrade"));
    }
    // `host_of_authority` splits on `@`, but the HTTP client's WHATWG parser also
    // treats `\` as a path separator, so such an authority could name a different
    // host than the one checked here. No legitimate redirect needs userinfo.
    if authority.contains(|c: char| c == '@' || c == '\\' || c.is_whitespace() || c.is_control()) {
        return Err(deny("authority contains userinfo or unsafe characters"));
    }
    if !host_allowed(&host_of_authority(authority), &origin_host) {
        return Err(deny("host is not allowed"));
    }
    let target_site = SchemeAuthority { scheme, authority };
    let origin_site = SchemeAuthority {
        scheme: origin_scheme,
        authority: origin_authority,
    };
    if !port_allowed(target_site, origin_site) {
        return Err(deny("port is not allowed"));
    }
    Ok(target)
}

fn fetch_following_redirects(
    agent: &ureq::Agent,
    url: &str,
    filename: &str,
) -> Result<ureq::Response, OronoError> {
    if split_url(url).is_none() {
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
            current = resolve_redirect(&current, url, location)?;
            continue;
        }
        return Ok(response);
    }
    Err(OronoError::Download(format!(
        "too many redirects while fetching `{filename}`"
    )))
}

fn download_and_verify_one(
    agent: &ureq::Agent,
    url: &str,
    cache_dir: &Path,
    dest: &Path,
    filename: &str,
    expected_sha256: &str,
    max_bytes: u64,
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

    let part_path = temp_part_path(cache_dir, filename);
    let _guard = TempFileGuard::new(part_path.clone());

    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;

    {
        let mut out = File::create(&part_path)
            .map_err(|e| OronoError::io("creating temporary download file", &part_path, e))?;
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

    install_part(&part_path, dest, expected_sha256, |from, to| {
        fs::rename(from, to)
    })
}

/// Moves a verified `.part` file into place. `rename` is injectable for fault-injection tests.
/// The `.part` file is left for the caller's guard to remove on any error or when another
/// process already installed a valid file.
fn install_part<F>(
    part_path: &Path,
    dest: &Path,
    expected_sha256: &str,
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
    // is kept untouched; only a stale or corrupt `dest` is replaced.
    if cached_file_valid(dest, expected_sha256) {
        return Ok(());
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
        return rename(part_path, dest)
            .map_err(|e| OronoError::io("renaming downloaded file", dest, e));
    }
    Err(OronoError::io("renaming downloaded file", dest, first_err))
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
            ),
            explicit
        );

        // Env wins over platform when explicit is None
        assert_eq!(
            resolve_cache_dir_with(None, Some("/from/env"), platform.clone(), "rev123"),
            PathBuf::from("/from/env")
        );

        // Blank env falls back to platform standard `<base>/orono-tiny/<revision>`
        assert_eq!(
            resolve_cache_dir_with(None, Some("   "), platform.clone(), "rev123"),
            PathBuf::from("/os/cache/orono-tiny/rev123")
        );
        assert_eq!(
            resolve_cache_dir_with(None, None, platform, "rev123"),
            PathBuf::from("/os/cache/orono-tiny/rev123")
        );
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
        // WHATWG parsers treat `\` as a path separator, so the real host here is
        // `evil.example`, while a naive `@` split sees `us.cdn.hf.co`.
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
        let err = install_part(&part, &dest, &sha256_hex(b"new"), |_, _| {
            calls.set(calls.get() + 1);
            Err(io::Error::other(format!("fail-{}", calls.get())))
        })
        .unwrap_err();
        assert!(err.to_string().contains("fail-2"), "{err}");

        // A valid dest placed by another process must survive.
        fs::write(&dest, b"new").unwrap();
        let ok = install_part(&part, &dest, &sha256_hex(b"new"), |_, _| {
            Err(io::Error::other("busy"))
        });
        assert!(ok.is_ok());
        assert_eq!(fs::read(&dest).unwrap(), b"new");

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
