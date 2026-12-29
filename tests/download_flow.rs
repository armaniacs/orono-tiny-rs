//! BDD & integration tests for the optional `download` feature (PBI-007).
//!
//! Uses a local loopback `TcpListener` mock HTTP server so every scenario runs
//! deterministically with zero external internet access.
#![cfg(feature = "download")]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orono_tiny::__download_test_support::{
    ensure_asset_with_initial_part_path, ensure_assets_from_base_url, ensure_assets_with_max_bytes,
    resolve_cache_dir_with, sha256_hex,
};
use orono_tiny::{OronoConfig, OronoError, OronoOcr};

#[derive(Clone)]
enum MockResponse {
    Ok(Vec<u8>),
    Redirect(String),
    Status(u16, &'static str),
    Truncated { declared_len: usize, body: Vec<u8> },
}

struct MockServer {
    base_url: String,
    request_count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(routes: HashMap<String, MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking on loopback listener");
        let addr = listener.local_addr().expect("local_addr");
        let base_url = format!("http://{addr}/resolve/pinned-rev");
        let request_count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let req_counter = Arc::clone(&request_count);
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let path = {
                            let mut reader = BufReader::new(&stream);
                            let mut line = String::new();
                            if reader.read_line(&mut line).is_err() {
                                continue;
                            }
                            // Drain headers
                            loop {
                                let mut hdr = String::new();
                                match reader.read_line(&mut hdr) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) if hdr == "\r\n" || hdr == "\n" => break,
                                    Ok(_) => {}
                                }
                            }
                            line.split_whitespace().nth(1).unwrap_or("/").to_string()
                        };

                        req_counter.fetch_add(1, Ordering::SeqCst);

                        match routes.get(&path) {
                            Some(MockResponse::Ok(body)) => {
                                let header = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.write_all(body);
                                let _ = stream.flush();
                            }
                            Some(MockResponse::Redirect(location)) => {
                                let header = format!(
                                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.flush();
                            }
                            Some(MockResponse::Status(code, reason)) => {
                                let header = format!(
                                    "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.flush();
                            }
                            Some(MockResponse::Truncated { declared_len, body }) => {
                                let header = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {declared_len}\r\nConnection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.write_all(body);
                                let _ = stream.flush();
                                // Drop stream immediately before sending remaining bytes
                            }
                            None => {
                                let header =
                                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.flush();
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url,
            request_count,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> usize {
        self.request_count.load(Ordering::SeqCst)
    }

    fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn temp_cache_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "orono_tiny_dl_{label}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp cache dir");
    dir
}

#[test]
fn bdd_initial_download_follows_302_verifies_sha256_and_reuses_cache_offline() {
    let dir = temp_cache_dir("happy_cache_hit");
    let b1 = b"mock-detector-onnx-bytes".to_vec();
    let b2 = b"mock-rec-vertical-bytes".to_vec();
    let b3 = b"mock-rec-horizontal-bytes".to_vec();
    let b4 = b"[\"\",\"a\"]".to_vec();

    let h1 = sha256_hex(&b1);
    let h2 = sha256_hex(&b2);
    let h3 = sha256_hex(&b3);
    let h4 = sha256_hex(&b4);

    let mut routes = HashMap::new();
    // Simulate HF LFS 302 redirect on detector model
    routes.insert(
        "/resolve/pinned-rev/koume_int8_light.onnx".to_string(),
        MockResponse::Redirect("/cdn/koume_blob".to_string()),
    );
    routes.insert("/cdn/koume_blob".to_string(), MockResponse::Ok(b1.clone()));
    routes.insert(
        "/resolve/pinned-rev/kibinago_v_int8.onnx".to_string(),
        MockResponse::Ok(b2.clone()),
    );
    routes.insert(
        "/resolve/pinned-rev/kibinago_h_int8.onnx".to_string(),
        MockResponse::Ok(b3.clone()),
    );
    routes.insert(
        "/resolve/pinned-rev/vocab.json".to_string(),
        MockResponse::Ok(b4.clone()),
    );

    let server = MockServer::start(routes);
    let base_url = server.base_url.clone();

    let assets = [
        ("koume_int8_light.onnx", h1.as_str()),
        ("kibinago_v_int8.onnx", h2.as_str()),
        ("kibinago_h_int8.onnx", h3.as_str()),
        ("vocab.json", h4.as_str()),
    ];

    // 1st call: downloads all 4 assets (including 1 redirect = 5 HTTP requests)
    ensure_assets_from_base_url(&dir, &base_url, &assets).expect("initial download must succeed");
    assert_eq!(server.requests(), 5);
    assert_eq!(fs::read(dir.join("koume_int8_light.onnx")).unwrap(), b1);
    assert_eq!(fs::read(dir.join("vocab.json")).unwrap(), b4);

    // Ensure no .part temp files remain
    let entries: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        entries.iter().all(|name| !name.ends_with(".part")),
        "leftover .part files found: {entries:?}"
    );

    // Stop server completely to prove 2nd call performs ZERO network I/O
    server.shutdown();

    // 2nd call: cache hit succeeds offline even with dead server
    ensure_assets_from_base_url(&dir, &base_url, &assets)
        .expect("cached assets must succeed offline without network access");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bdd_tampered_download_returns_checksum_mismatch_and_leaves_no_corrupt_files() {
    let dir = temp_cache_dir("tampered");
    let expected_bytes = b"clean-model-bytes";
    let expected_hash = sha256_hex(expected_bytes);
    let mut tampered = expected_bytes.to_vec();
    tampered[0] ^= 0xFF;

    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/koume_int8_light.onnx".to_string(),
        MockResponse::Ok(tampered),
    );
    let server = MockServer::start(routes);

    let assets = [("koume_int8_light.onnx", expected_hash.as_str())];
    let err = ensure_assets_from_base_url(&dir, &server.base_url, &assets).unwrap_err();
    assert!(
        matches!(
            err,
            OronoError::ChecksumMismatch { ref file, .. } if file == "koume_int8_light.onnx"
        ),
        "expected ChecksumMismatch, got {err:?}"
    );

    // Neither the final target file nor any .part file may remain
    let remaining: Vec<_> = fs::read_dir(&dir).unwrap().collect();
    assert!(
        remaining.is_empty(),
        "corrupt or temporary files must not remain in cache dir, found: {remaining:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn integration_http_500_404_and_truncated_stream_fail_cleanly_without_leftovers() {
    let dir = temp_cache_dir("http_errors");
    let dummy_hash = sha256_hex(b"expected-content");

    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/server_error.onnx".to_string(),
        MockResponse::Status(500, "Internal Server Error"),
    );
    routes.insert(
        "/resolve/pinned-rev/truncated.onnx".to_string(),
        MockResponse::Truncated {
            declared_len: 10_000,
            body: b"partial".to_vec(),
        },
    );
    let server = MockServer::start(routes);

    // HTTP 500
    let err_500 = ensure_assets_from_base_url(
        &dir,
        &server.base_url,
        &[("server_error.onnx", &dummy_hash)],
    )
    .unwrap_err();
    assert!(
        matches!(err_500, OronoError::Download(_)),
        "expected Download error for HTTP 500, got {err_500:?}"
    );

    // HTTP 404
    let err_404 =
        ensure_assets_from_base_url(&dir, &server.base_url, &[("missing.onnx", &dummy_hash)])
            .unwrap_err();
    assert!(
        matches!(err_404, OronoError::Download(_)),
        "expected Download error for HTTP 404, got {err_404:?}"
    );

    // Truncated stream (disconnect before Content-Length)
    let err_trunc =
        ensure_assets_from_base_url(&dir, &server.base_url, &[("truncated.onnx", &dummy_hash)])
            .unwrap_err();
    assert!(
        matches!(
            err_trunc,
            OronoError::Download(_) | OronoError::ChecksumMismatch { .. }
        ),
        "expected Download or ChecksumMismatch for truncated stream, got {err_trunc:?}"
    );

    let remaining: Vec<_> = fs::read_dir(&dir).unwrap().collect();
    assert!(
        remaining.is_empty(),
        "failed downloads must not leave any files behind: {remaining:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn from_pretrained_validates_config_before_touching_network() {
    let bad = OronoConfig::default().with_max_batch_size(0);
    let err = OronoOcr::from_pretrained(None, bad).unwrap_err();
    assert!(matches!(err, OronoError::InvalidConfig(_)));
}

fn part_files(dir: &std::path::Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn oversized_body_is_aborted_and_part_removed() {
    let dir = temp_cache_dir("oversize");
    let body = vec![7u8; 10_000];
    let hash = sha256_hex(&body);
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/big.bin".to_string(),
        MockResponse::Ok(body),
    );
    let server = MockServer::start(routes);
    let err = ensure_assets_with_max_bytes(&dir, &server.base_url, &[("big.bin", &hash)], 1_000)
        .unwrap_err();
    assert!(matches!(err, OronoError::Download(_)), "{err:?}");
    assert!(part_files(&dir).is_empty(), "{:?}", part_files(&dir));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn official_asset_download_uses_its_own_limit_not_the_largest_limit() {
    let dir = temp_cache_dir("vocab_limit");
    // The official vocab cap is 8 MiB even though the largest official asset
    // (the ONNX models) allows 64 MiB.
    let declared_len = 8 * 1024 * 1024 + 1;
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/vocab.json".to_string(),
        MockResponse::Truncated {
            declared_len,
            body: vec![b'['; 16],
        },
    );
    let server = MockServer::start(routes);
    let err =
        ensure_assets_from_base_url(&dir, &server.base_url, &[("vocab.json", &"0".repeat(64))])
            .unwrap_err();
    match &err {
        OronoError::Download(message) => {
            assert!(
                message.contains("8388608 byte limit"),
                "vocab.json must be capped at 8 MiB: {message}"
            );
        }
        other => panic!("expected Download error, got {other:?}"),
    }
    assert!(part_files(&dir).is_empty(), "{:?}", part_files(&dir));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn redirect_to_disallowed_host_is_rejected_and_nothing_saved() {
    let dir = temp_cache_dir("badredirect");
    let hash = sha256_hex(b"x");
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Redirect("http://localhost:1/evil".to_string()),
    );
    let server = MockServer::start(routes);
    let err = ensure_assets_from_base_url(&dir, &server.base_url, &[("f.bin", &hash)]).unwrap_err();
    assert!(matches!(err, OronoError::Download(_)), "{err:?}");
    assert!(part_files(&dir).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn same_origin_relative_redirect_is_followed() {
    // Matches the observed Hugging Face pattern (307 with a relative Location).
    let dir = temp_cache_dir("relative_redirect");
    let body = b"payload".to_vec();
    let hash = sha256_hex(&body);
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Redirect("/resolve/pinned-rev/real.bin".to_string()),
    );
    routes.insert(
        "/resolve/pinned-rev/real.bin".to_string(),
        MockResponse::Ok(body.clone()),
    );
    let server = MockServer::start(routes);
    ensure_assets_from_base_url(&dir, &server.base_url, &[("f.bin", &hash)]).unwrap();
    assert_eq!(fs::read(dir.join("f.bin")).unwrap(), body);
    assert_eq!(server.requests(), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn filename_escaping_cache_dir_is_rejected() {
    let parent = temp_cache_dir("traversal");
    let dir = parent.join("cache");
    let hash = sha256_hex(b"x");
    let server = MockServer::start(HashMap::new());
    let err = ensure_assets_from_base_url(&dir, &server.base_url, &[("../escape.bin", &hash)])
        .unwrap_err();
    assert!(matches!(err, OronoError::Download(_)), "{err:?}");
    assert!(!parent.join("escape.bin").exists());
    assert_eq!(server.requests(), 0);
    let _ = fs::remove_dir_all(&parent);
}

#[test]
fn existing_part_path_collision_is_retried_without_overwriting_existing_file() {
    let dir = temp_cache_dir("collision_existing");
    let body = b"fresh-download-body".to_vec();
    let hash = sha256_hex(&body);
    let colliding = dir.join(".f.bin.collision.part");
    fs::write(&colliding, b"other-owner-data").unwrap();

    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Ok(body.clone()),
    );
    let server = MockServer::start(routes);

    ensure_asset_with_initial_part_path(&dir, &server.base_url, "f.bin", &hash, colliding.clone())
        .expect("collision must retry and finish download");
    assert_eq!(fs::read(dir.join("f.bin")).unwrap(), body);
    assert_eq!(
        fs::read(&colliding).unwrap(),
        b"other-owner-data",
        "pre-existing colliding path must not be overwritten or removed"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn existing_part_symlink_collision_is_not_followed_and_link_target_is_preserved() {
    use std::os::unix::fs::symlink;

    let dir = temp_cache_dir("collision_symlink");
    let body = b"fresh-download-body".to_vec();
    let hash = sha256_hex(&body);
    let target = dir.join("precious.bin");
    fs::write(&target, b"precious-target").unwrap();
    let colliding = dir.join(".f.bin.link.part");
    symlink(&target, &colliding).unwrap();

    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Ok(body.clone()),
    );
    let server = MockServer::start(routes);

    ensure_asset_with_initial_part_path(&dir, &server.base_url, "f.bin", &hash, colliding.clone())
        .expect("symlink collision must retry and finish download");
    assert_eq!(fs::read(dir.join("f.bin")).unwrap(), body);
    assert!(
        fs::symlink_metadata(&colliding)
            .unwrap()
            .file_type()
            .is_symlink(),
        "colliding symlink must be left untouched"
    );
    assert_eq!(fs::read(&target).unwrap(), b"precious-target");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn resolve_cache_dir_precedence_and_missing_base_error() {
    let platform = Some(PathBuf::from("/os/cache"));
    assert_eq!(
        resolve_cache_dir_with(
            Some(PathBuf::from("/explicit")),
            Some("/env"),
            platform.clone(),
            "rev"
        )
        .unwrap(),
        PathBuf::from("/explicit")
    );
    assert_eq!(
        resolve_cache_dir_with(None, Some("/env"), platform.clone(), "rev").unwrap(),
        PathBuf::from("/env")
    );
    assert_eq!(
        resolve_cache_dir_with(None, Some("  "), platform, "rev").unwrap(),
        PathBuf::from("/os/cache/orono-tiny/rev")
    );
    let err = resolve_cache_dir_with(None, None, None, "rev").unwrap_err();
    assert!(matches!(err, OronoError::Download(_)), "{err:?}");
    assert!(err.to_string().contains("ORONO_CACHE_DIR"), "{err}");
}

#[test]
fn oversized_redirect_location_is_rejected() {
    let dir = temp_cache_dir("long_location");
    let hash = sha256_hex(b"x");
    let location = format!("/{}", "a".repeat(8 * 1024));
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Redirect(location),
    );
    let server = MockServer::start(routes);
    let err = ensure_assets_from_base_url(&dir, &server.base_url, &[("f.bin", &hash)]).unwrap_err();
    assert!(matches!(err, OronoError::Download(_)), "{err:?}");
    assert!(part_files(&dir).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn redirect_location_at_limit_is_accepted() {
    let dir = temp_cache_dir("limit_location");
    let body = b"ok".to_vec();
    let hash = sha256_hex(&body);
    let location = format!("/{}", "a".repeat(8 * 1024 - 1));
    assert_eq!(location.len(), 8 * 1024);
    let mut routes = HashMap::new();
    routes.insert(
        "/resolve/pinned-rev/f.bin".to_string(),
        MockResponse::Redirect(location.clone()),
    );
    routes.insert(location, MockResponse::Ok(body.clone()));
    let server = MockServer::start(routes);
    ensure_assets_from_base_url(&dir, &server.base_url, &[("f.bin", &hash)]).unwrap();
    assert_eq!(fs::read(dir.join("f.bin")).unwrap(), body);
    let _ = fs::remove_dir_all(&dir);
}
