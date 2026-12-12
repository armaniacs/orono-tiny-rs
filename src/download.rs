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

static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard that removes a `.part` temporary file unless explicitly disarmed.
struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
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

    fs::create_dir_all(cache_dir)?;

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .redirects(MAX_REDIRECTS)
        .user_agent(concat!("orono-tiny/", env!("CARGO_PKG_VERSION")))
        .build();

    for &(filename, expected_sha256) in assets {
        let dest = cache_dir.join(filename);
        if cached_file_valid(&dest, expected_sha256) {
            continue;
        }
        let url = asset_url(base_url, filename);
        download_and_verify_one(&agent, &url, cache_dir, &dest, filename, expected_sha256)?;
    }

    Ok(())
}

fn download_and_verify_one(
    agent: &ureq::Agent,
    url: &str,
    cache_dir: &Path,
    dest: &Path,
    filename: &str,
    expected_sha256: &str,
) -> Result<(), OronoError> {
    let response = match agent.get(url).call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, resp)) => {
            return Err(OronoError::Download(format!(
                "HTTP {code} ({}) while fetching `{filename}` from `{url}`",
                resp.status_text()
            )));
        }
        Err(ureq::Error::Transport(transport)) => {
            return Err(OronoError::Download(format!(
                "transport error while fetching `{filename}` from `{url}`: {transport}"
            )));
        }
    };

    let expected_len = response
        .header("Content-Length")
        .and_then(|v| v.trim().parse::<u64>().ok());

    let part_path = temp_part_path(cache_dir, filename);
    let mut guard = TempFileGuard::new(part_path.clone());

    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;

    {
        let mut out = File::create(&part_path)?;
        let mut reader = response.into_reader();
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
            out.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            total_bytes += n as u64;
        }
        out.flush()?;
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

    match fs::rename(&part_path, dest) {
        Ok(()) => {
            guard.disarm();
            Ok(())
        }
        Err(first_err) => {
            // On Windows, `rename` fails if `dest` already exists. If another process
            // raced and placed a valid file, accept it; otherwise replace stale file.
            if cached_file_valid(dest, expected_sha256) {
                return Ok(());
            }
            if dest.exists() {
                let _ = fs::remove_file(dest);
                fs::rename(&part_path, dest).map_err(|_| first_err)?;
                guard.disarm();
                Ok(())
            } else {
                Err(OronoError::Io(first_err))
            }
        }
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
