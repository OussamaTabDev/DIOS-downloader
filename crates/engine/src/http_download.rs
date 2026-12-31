//! Multi-connection download of a normal HTTP file.
//!
//! Every connection ("worker") asks the segment table for work, downloads its
//! byte range with an HTTP Range request and writes straight into the right
//! offset of the `.sgpart` file. When a worker finishes it steals half of the
//! biggest remaining segment, so all connections stay busy until the end.

use crate::fileio::{make_sparse, write_at};
use crate::http::{request, ConnGuard, Progress, Shared};
use crate::model::RequestHeaders;
use crate::segments::{self, Segment};
use anyhow::{anyhow, bail};
use reqwest::header::RANGE;
use reqwest::StatusCode;
use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// How long we wait for the next chunk before treating the connection as dead.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct HttpJob {
    pub url: String,
    pub headers: RequestHeaders,
    pub user_agent: String,
    pub total_size: Option<u64>,
    pub resumable: bool,
    pub part_path: PathBuf,
    pub connections: u32,
    pub min_split: u64,
    pub retries: u32,
    /// Bytes from earlier stages of the same download (Dash: the video part
    /// when this job is the audio part), added to the progress counter.
    pub progress_base: u64,
    /// Ask for at most this many bytes per HTTP request. YouTube slows a
    /// connection down to playback speed when one request asks for too much,
    /// so for its servers we fetch each part in 10 MB requests.
    pub max_request: Option<u64>,
    /// this download's own speed limit (shared with its other parts)
    pub limiter: Arc<crate::limiter::SpeedLimiter>,
}

impl HttpJob {
    /// A plain, segmented, unlimited HTTP job for `url` into `part_path`.
    pub fn new(url: impl Into<String>, part_path: PathBuf, total_size: Option<u64>, resumable: bool) -> Self {
        HttpJob {
            url: url.into(),
            headers: RequestHeaders::default(),
            user_agent: String::new(),
            total_size,
            resumable,
            part_path,
            connections: 8,
            min_split: 256 * 1024,
            retries: 3,
            progress_base: 0,
            max_request: None,
            limiter: Arc::new(crate::limiter::SpeedLimiter::new(0)),
        }
    }
}

/// Request size limit for servers known to throttle big range requests.
pub fn max_request_for(url: &str) -> Option<u64> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    if host.ends_with("googlevideo.com") {
        Some(10 * 1024 * 1024)
    } else {
        None
    }
}

fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let value = value.trim();
    let value = value.strip_prefix("bytes ")?;
    let (range, total) = value.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = end.trim().parse::<u64>().ok()?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };
    Some((start, end, total))
}

pub type SegTable = Arc<Mutex<Vec<Segment>>>;

pub use crate::cancel::Cancelled;

pub async fn run(
    shared: Arc<Shared>,
    job: HttpJob,
    segs: SegTable,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> anyhow::Result<()> {
    if let Some(dir) = job.part_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let segmented = job.resumable && job.total_size.is_some();
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&job.part_path)?;

    {
        let mut table = segs.lock().unwrap();
        if segmented {
            let total = job.total_size.unwrap_or(0);
            let file_len = file.metadata()?.len();
            let inconsistent = !segments::valid_for_total(&table, total)
                || table.iter().any(|s| s.pos > file_len);
            let fresh = table.is_empty() || (file_len == 0 && segments::downloaded(&table) > 0) || inconsistent;
            if fresh {
                *table = segments::plan(total, job.connections, job.min_split);
                file.set_len(0)?;
            }
            let file_len = file.metadata()?.len();
            if file_len != total {
                make_sparse(&file);
                file.set_len(total)?;
            }
        } else {
            // no ranges: always start over with one connection
            file.set_len(0)?;
            *table = vec![Segment::new(0, job.total_size.unwrap_or(u64::MAX))];
        }
        for s in table.iter_mut() {
            s.active = false;
        }
        progress
            .bytes
            .store(job.progress_base + segments::downloaded(&table), Ordering::Relaxed);
    }

    let file = Arc::new(file);
    let child = cancel.child_token();
    let workers = if segmented { job.connections.max(1) } else { 1 };
    let mut set = JoinSet::new();
    for _ in 0..workers {
        let ctx = Worker {
            shared: shared.clone(),
            job: job.clone(),
            segs: segs.clone(),
            progress: progress.clone(),
            file: file.clone(),
            cancel: child.clone(),
            segmented,
        };
        set.spawn(ctx.run());
    }

    let mut first_error: Option<anyhow::Error> = None;
    while let Some(res) = set.join_next().await {
        let res = res.map_err(|e| anyhow!("worker crashed: {e}")).and_then(|r| r);
        if let Err(e) = res {
            if first_error.is_none() && !cancel.is_cancelled() {
                first_error = Some(e);
            }
            child.cancel();
        }
    }
    file.sync_all().ok();

    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    if let Some(e) = first_error {
        return Err(e);
    }
    let table = segs.lock().unwrap();
    if segmented && !segments::all_finished(&table) {
        bail!("download ended before all parts were received");
    }
    Ok(())
}

struct Worker {
    shared: Arc<Shared>,
    job: HttpJob,
    segs: SegTable,
    progress: Arc<Progress>,
    file: Arc<File>,
    cancel: CancellationToken,
    segmented: bool,
}

impl Worker {
    async fn run(self) -> anyhow::Result<()> {
        loop {
            let idx = {
                let mut table = self.segs.lock().unwrap();
                if self.segmented {
                    segments::claim_work(&mut table, self.job.min_split)
                } else {
                    let s = &mut table[0];
                    if s.active || s.is_finished() {
                        None
                    } else {
                        s.active = true;
                        Some(0)
                    }
                }
            };
            let Some(idx) = idx else { return Ok(()) };
            let result = self.download_segment(idx).await;
            {
                let mut table = self.segs.lock().unwrap();
                if let Some(s) = table.get_mut(idx) {
                    s.active = false;
                }
            }
            result?;
        }
    }

    /// Download one segment, retrying with back-off and continuing from where
    /// the previous attempt stopped.
    async fn download_segment(&self, idx: usize) -> anyhow::Result<()> {
        let mut attempt = 0u32;
        let mut total_failures = 0u32;
        let mut progress_resets = 0u32;
        let max_total_failures = self.job.retries.saturating_mul(40).max(60);
        let max_progress_resets = self.job.retries.saturating_mul(10).max(20);
        loop {
            if self.cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let before = self.segs.lock().unwrap()[idx].pos;
            let outcome = tokio::select! {
                r = self.fetch_once(idx) => r,
                _ = self.cancel.cancelled() => return Err(Cancelled.into()),
            };
            match outcome {
                Ok(()) => {
                    if self.segs.lock().unwrap()[idx].is_finished() {
                        return Ok(());
                    }
                    attempt = 0; // one request done, ask for the next piece
                }
                Err(e) => {
                    let after = self.segs.lock().unwrap()[idx].pos;
                    let made_progress = after > before;
                    if made_progress {
                        attempt = 0; // it was making progress, don't give up yet
                    }
                    attempt += 1;
                    total_failures += 1;
                    if attempt > self.job.retries || total_failures > max_total_failures {
                        return Err(e);
                    }
                    if !self.segmented {
                        // can't resume without ranges: restart from zero
                        if made_progress {
                            progress_resets += 1;
                            if progress_resets > max_progress_resets {
                                return Err(anyhow!("too many retries after partial progress: {e:#}"));
                            }
                        }
                        let mut table = self.segs.lock().unwrap();
                        let s = &mut table[idx];
                        self.progress.bytes.fetch_sub(s.done(), Ordering::Relaxed);
                        s.pos = s.start;
                        let _ = self.file.set_len(0);
                    }
                    let backoff = Duration::from_secs((1u64 << attempt.min(5)).min(30));
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {},
                        _ = self.cancel.cancelled() => return Err(Cancelled.into()),
                    }
                }
            }
        }
    }

    async fn fetch_once(&self, idx: usize) -> anyhow::Result<()> {
        let (pos, end) = {
            let table = self.segs.lock().unwrap();
            (table[idx].pos, table[idx].end)
        };
        if pos >= end {
            return Ok(());
        }
        // where this single request stops (the segment may need several)
        let req_end = match self.job.max_request {
            Some(limit) if self.segmented => end.min(pos + limit.max(1)),
            _ => end,
        };
        let mut rb = request(&self.shared.client(), &self.job.url, &self.job.headers, &self.job.user_agent);
        if self.segmented {
            rb = rb.header(RANGE, format!("bytes={}-{}", pos, req_end - 1));
        }
        let mut resp = rb.send().await?;
        let status = resp.status();
        if self.segmented {
            if status != StatusCode::PARTIAL_CONTENT {
                bail!("server did not accept the byte range (HTTP {})", status.as_u16());
            }
            let cr = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);
            match cr {
                Some((start, end_incl, total)) => {
                    if start != pos {
                        bail!("server returned wrong range start (expected {pos}, got {start})");
                    }
                    if end_incl < start || end_incl.saturating_add(1) > req_end {
                        bail!("server returned range outside request");
                    }
                    if let Some(expected_total) = self.job.total_size {
                        if let Some(actual) = total {
                            if actual != expected_total {
                                bail!("server reported different file size ({actual}, expected {expected_total})");
                            }
                        }
                    }
                }
                None => bail!("server returned partial content without a valid Content-Range"),
            }
        } else if !status.is_success() {
            bail!("server answered HTTP {}", status.as_u16());
        }
        let _guard = ConnGuard::new(&self.progress);

        loop {
            let chunk = match tokio::time::timeout(STALL_TIMEOUT, resp.chunk()).await {
                Ok(r) => r?,
                Err(_) => bail!("connection timed out"),
            };
            let Some(chunk) = chunk else { break };
            self.shared.limiter.acquire(chunk.len()).await;
            self.job.limiter.acquire(chunk.len()).await;
            let finished = {
                let mut table = self.segs.lock().unwrap();
                let s = &mut table[idx];
                // `end` may have moved down because another worker split us
                let stop = s.end.min(req_end);
                let room = stop.saturating_sub(s.pos);
                let take = (chunk.len() as u64).min(room) as usize;
                if take > 0 {
                    write_at(&self.file, &chunk[..take], s.pos)?;
                    s.pos += take as u64;
                    self.progress.bytes.fetch_add(take as u64, Ordering::Relaxed);
                }
                s.pos >= stop
            };
            if finished {
                return Ok(()); // dropping `resp` closes the connection
            }
        }

        // the server closed the stream
        let mut table = self.segs.lock().unwrap();
        let s = &mut table[idx];
        if !self.segmented && (self.job.total_size.is_none() || s.end == u64::MAX) {
            s.end = s.pos; // unknown size: end of stream means done
            return Ok(());
        }
        if s.pos >= s.end.min(req_end) {
            Ok(())
        } else {
            bail!("connection closed early")
        }
    }
}
