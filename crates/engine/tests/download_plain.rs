//! Plain (non-segmented) HTTP downloads: a server without Range support, a
//! download whose size is unknown up front, and the DASH progress offset.

use batiie_engine::http::{build_client, Progress, Shared};
use batiie_engine::http_download::{self, HttpJob};
use batiie_engine::limiter::SpeedLimiter;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn test_data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 17 % 253) as u8).collect()
}

fn shared() -> Arc<Shared> {
    Arc::new(Shared::new(build_client().unwrap(), SpeedLimiter::new(0)))
}

/// Serve `data` at every path. `ranges` = whether Range requests are honoured.
/// `declared_len` = None omits Content-Length (chunked-free close-delimited).
async fn serve(data: Vec<u8>, ranges: bool, declared_len: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let data = data.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                let mut range: Option<(usize, usize)> = None;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let l = line.to_ascii_lowercase();
                    if let Some(v) = l.strip_prefix("range: bytes=") {
                        let (a, b) = v.trim().split_once('-').unwrap();
                        let a: usize = a.parse().unwrap();
                        let b: usize = if b.is_empty() { data.len() - 1 } else { b.parse().unwrap() };
                        range = Some((a, b.min(data.len() - 1)));
                    }
                }
                let (a, b, head) = match range {
                    Some((a, b)) if ranges => (
                        a,
                        b,
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len(),
                            b - a + 1
                        ),
                    ),
                    _ => {
                        let len = if declared_len { format!("Content-Length: {}\r\n", data.len()) } else { String::new() };
                        (0, data.len() - 1, format!("HTTP/1.1 200 OK\r\n{len}Connection: close\r\n\r\n"))
                    }
                };
                if w.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                for chunk in data[a..=b].chunks(4096) {
                    if w.write_all(chunk).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            });
        }
    });
    port
}

async fn run_plain(port: u16, total: Option<u64>, resumable: bool, progress_base: u64, tag: &str) -> (Vec<u8>, u64, std::path::PathBuf) {
    let url = format!("http://127.0.0.1:{port}/f.bin");
    let dir = std::env::temp_dir().join(format!("batiie-plain-{tag}-{port}"));
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join("out.part");
    let mut job = HttpJob::new(url, part.clone(), total, resumable);
    job.connections = 6; // a plain download must still use one connection
    job.progress_base = progress_base;
    // a stale leftover from an older run must be truncated, not appended to
    std::fs::write(&part, b"stale garbage that is longer than nothing").unwrap();
    let progress = Arc::new(Progress::default());
    let segs = Arc::new(Mutex::new(Vec::new()));
    http_download::run(shared(), job, segs.clone(), progress.clone(), CancellationToken::new()).await.unwrap();
    assert_eq!(segs.lock().unwrap().len(), 1);
    let out = std::fs::read(&part).unwrap();
    let bytes = progress.bytes.load(Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&dir);
    (out, bytes, part)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_without_ranges_downloads_once_in_full() {
    let data = test_data(300 * 1024 + 11);
    let port = serve(data.clone(), false, true).await;
    let (out, bytes, _) = run_plain(port, Some(data.len() as u64), false, 0, "norange").await;
    assert!(out == data, "plain download differs from the source");
    assert_eq!(bytes, data.len() as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_size_ends_with_the_stream() {
    let data = test_data(150 * 1024 + 5);
    let port = serve(data.clone(), false, false).await;
    let (out, bytes, _) = run_plain(port, None, false, 0, "nosize").await;
    assert!(out == data, "stream-until-close download differs from the source");
    assert_eq!(bytes, data.len() as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_starts_at_the_dash_base() {
    let data = test_data(64 * 1024 + 3);
    let port = serve(data.clone(), false, true).await;
    let base = 1_000_000u64;
    let (out, bytes, _) = run_plain(port, Some(data.len() as u64), false, base, "base").await;
    assert!(out == data);
    assert_eq!(bytes, base + data.len() as u64);
}
