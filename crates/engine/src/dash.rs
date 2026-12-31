//! DASH (YouTube-style) download: video stream + audio stream, then merge.
//!
//! The manager owns record lifecycle (refresh, status updates, disk policy,
//! finish_file). This module owns the network/merge mechanics for the two
//! streams.

use crate::cancel::Cancelled;
use crate::http::{self, Progress, Shared};
use crate::http_download::{self, HttpJob, SegTable};
use crate::limiter::SpeedLimiter;
use crate::model::RequestHeaders;
use crate::mux;
use crate::segments;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for a DASH download+merge.
pub struct DashJob {
    pub video_url: String,
    pub audio_url: String,
    pub headers: RequestHeaders,
    pub user_agent: String,
    pub video_part: PathBuf,
    pub audio_part: PathBuf,
    pub output_part: PathBuf,
    pub final_name: String,
    pub connections: u32,
    pub min_split: u64,
    pub retries: u32,
    pub limiter: Arc<SpeedLimiter>,
    /// Current known sizes (for stale-segment detection).
    pub known_video_size: Option<u64>,
    pub known_total_size: Option<u64>,
    pub video_segs: SegTable,
    pub audio_segs: SegTable,
}

/// Result of probing the two DASH streams.
#[derive(Debug, Clone)]
pub struct DashProbed {
    pub video_final_url: String,
    pub audio_final_url: String,
    pub video_size: Option<u64>,
    pub audio_size: Option<u64>,
    pub total_size: Option<u64>,
    pub resumable: bool,
    /// Bytes already present across both segment tables (for disk-room math).
    pub already_downloaded: u64,
}

/// Outcome of a DASH run.
#[derive(Debug, Clone)]
pub struct DashResult {
    /// Probe info, present when the network phase ran.
    pub probed: Option<DashProbed>,
}

/// Both stream parts are already fully downloaded on disk.
pub fn parts_complete(
    video_segs: &SegTable,
    audio_segs: &SegTable,
    video_part: &Path,
    audio_part: &Path,
) -> bool {
    let done = |t: &SegTable, path: &Path| {
        let t = t.lock().unwrap();
        !t.is_empty() && segments::all_finished(&t) && path.exists()
    };
    done(video_segs, video_part) && done(audio_segs, audio_part)
}

/// Download (if needed) and merge a DASH video+audio pair.
///
/// When both parts are already complete on disk, the network phase is skipped
/// and only merge+cleanup runs. Otherwise this probes both streams, clears stale
/// segment tables, reports the probe via `on_probed` (for disk-room / record
/// updates owned by the caller), downloads video then audio, then merges.
///
/// `on_probed` is called after probing and before any bytes are downloaded.
pub async fn run(
    shared: Arc<Shared>,
    job: DashJob,
    progress: Arc<Progress>,
    cancel: CancellationToken,
    on_probed: impl FnOnce(&DashProbed) -> anyhow::Result<()>,
) -> anyhow::Result<DashResult> {
    let probed = if !parts_complete(&job.video_segs, &job.audio_segs, &job.video_part, &job.audio_part) {
        let client = shared.client();
        let probes = async {
            tokio::try_join!(
                http::probe(&client, &job.video_url, &job.headers, &job.user_agent),
                http::probe(&client, &job.audio_url, &job.headers, &job.user_agent),
            )
        };
        let (vp, ap) = tokio::select! {
            r = probes => r?,
            _ = cancel.cancelled() => return Err(Cancelled.into()),
        };

        let old_audio = job
            .known_total_size
            .zip(job.known_video_size)
            .map(|(t, v)| t.saturating_sub(v));
        if vp.total_size != job.known_video_size || !vp.resumable {
            job.video_segs.lock().unwrap().clear();
        }
        if ap.total_size != old_audio || !ap.resumable {
            job.audio_segs.lock().unwrap().clear();
        }

        let already_downloaded = segments::downloaded(&job.video_segs.lock().unwrap())
            + segments::downloaded(&job.audio_segs.lock().unwrap());
        let probed = DashProbed {
            video_final_url: vp.final_url.clone(),
            audio_final_url: ap.final_url.clone(),
            video_size: vp.total_size,
            audio_size: ap.total_size,
            total_size: vp.total_size.zip(ap.total_size).map(|(v, a)| v + a),
            resumable: vp.resumable && ap.resumable,
            already_downloaded,
        };
        on_probed(&probed)?;

        let video_job = HttpJob {
            url: vp.final_url.clone(),
            headers: job.headers.clone(),
            user_agent: job.user_agent.clone(),
            total_size: vp.total_size,
            resumable: vp.resumable,
            part_path: job.video_part.clone(),
            connections: job.connections,
            min_split: job.min_split,
            retries: job.retries,
            progress_base: 0,
            max_request: http_download::max_request_for(&vp.final_url),
            limiter: job.limiter.clone(),
        };
        http_download::run(
            shared.clone(),
            video_job.clone(),
            job.video_segs.clone(),
            progress.clone(),
            cancel.clone(),
        )
        .await?;

        let video_bytes = vp
            .total_size
            .unwrap_or_else(|| progress.bytes.load(Ordering::Relaxed));
        let audio_job = HttpJob {
            url: ap.final_url.clone(),
            total_size: ap.total_size,
            resumable: ap.resumable,
            part_path: job.audio_part.clone(),
            progress_base: video_bytes,
            max_request: http_download::max_request_for(&ap.final_url),
            ..video_job
        };
        http_download::run(shared, audio_job, job.audio_segs.clone(), progress.clone(), cancel.clone()).await?;
        Some(probed)
    } else {
        None
    };

    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    progress.assembling.store(true, Ordering::Relaxed);
    let (video, audio, output, name) = (
        job.video_part.clone(),
        job.audio_part.clone(),
        job.output_part.clone(),
        job.final_name.clone(),
    );
    let merge = tokio::task::spawn_blocking(move || mux::merge(&video, &audio, &output, &name));
    let merged = merge.await.map_err(|e| anyhow::anyhow!("merge task crashed: {e}"))?;
    progress.assembling.store(false, Ordering::Relaxed);
    merged?;
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    // Keep video/audio parts until the manager confirms the final output is in place.

    Ok(DashResult { probed })
}


