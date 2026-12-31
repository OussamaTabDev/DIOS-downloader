//! The download manager: owns every download, runs the queue, the scheduler,
//! speed measurement and persistence. The UI only talks to this type.

use crate::config::{parse_hhmm, AfterDone, QueueDef, Settings, MAIN_QUEUE};
use crate::filename;
use crate::hls::{self, HlsJob};
use crate::http::{self, build_client_with, Progress, ProxyConfig, Shared};
use crate::cancel::Cancelled;
use crate::http_download::{self, HttpJob, SegTable};
use crate::limiter::SpeedLimiter;
use crate::model::*;
use crate::dash;
use crate::torrent::{self, TorrentEngine, TorrentLimits};
use crate::ytdlp;
use crate::segments;
use crate::store;
use crate::system;
use anyhow::{anyhow, Context};
use chrono::{Datelike, Timelike, Utc};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

struct Entry {
    rec: DownloadRecord,
    segs: SegTable,
    /// Dash downloads only: segment table of the audio stream
    audio_segs: SegTable,
    /// this download's own speed limit (on top of the global one)
    limiter: Arc<SpeedLimiter>,
    progress: Arc<Progress>,
    /// `Some` while a task is working on this download
    task: Option<CancellationToken>,
    speed: SpeedMeter,
    /// bytes counted for the download quota so far
    quota_prev: u64,
}

/// Things that happened, for sounds and messages in the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Completed(DownloadId),
    Failed(DownloadId),
    QueueStarted(u64),
    QueueDone(u64),
    /// Options > Connection > download limit reached; downloads were stopped
    QuotaReached,
    /// the queue wants this finished file opened
    OpenFile(DownloadId),
}

#[derive(Default)]
struct SpeedMeter {
    /// (time, bytes) samples of the last ~2 seconds
    samples: std::collections::VecDeque<(Instant, u64)>,
    value: f64,
}

struct Inner {
    entries: BTreeMap<DownloadId, Entry>,
    next_id: DownloadId,
    dirty: bool,
    last_save: Instant,
    sched_minute: Option<(u32, u32, u32)>,
    completed: Vec<DownloadId>,
    exit_requested: bool,
    when_all_done: AfterDone,
    all_done_seen_active: bool,
    events: Vec<Event>,
    /// shut down / sleep / hibernate waiting for the countdown window
    power_request: Option<AfterDone>,
    /// (time, bytes) of the download quota window
    quota_log: VecDeque<(Instant, u64)>,
    /// stopped because of the quota; started again when it allows
    quota_paused: Vec<DownloadId>,
    quota_blocked: bool,
    /// queues started (by hand or by their schedule) whose "when done" is armed
    queue_armed: HashSet<u64>,
    /// throttles filesystem checks for missing/restored completed files
    last_missing_check: Instant,
}

pub struct Manager {
    inner: Mutex<Inner>,
    settings: RwLock<Settings>,
    shared: Arc<Shared>,
    proxy: Mutex<ProxyConfig>,
    rt: Handle,
    data_dir: PathBuf,
    /// BitTorrent: the shared session owner (torrent.rs)
    torrents: Arc<TorrentEngine>,
}

/// Default place for settings.json and downloads.json
/// (%APPDATA%\Batiie\Batiie\data on Windows, ~/.local/share/batiie on Linux).
///
/// `BATIIE_DATA_DIR` overrides it (tests, portable use). The old `DIOS_DATA_DIR` is still
/// honoured so existing scripts keep working.
///
/// The program used to be called "DIOS Downloader" and kept its data in another folder. On the
/// first start under the new name that folder is carried over (moved when possible, otherwise
/// copied and left in place), so settings, queues, logins and the download list survive.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BATIIE_DATA_DIR").or_else(|| std::env::var_os("DIOS_DATA_DIR")) {
        return PathBuf::from(dir);
    }
    let dir = directories::ProjectDirs::from("com", "Batiie", "Batiie")
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("batiie-data"));
    if !dir.join("settings.json").exists() && !dir.join("downloads.json").exists() {
        if let Some(old) = directories::ProjectDirs::from("com", "DIOS", "DIOSDownloader").map(|p| p.data_dir().to_path_buf()) {
            if old != dir && (old.join("settings.json").exists() || old.join("downloads.json").exists()) {
                carry_over(&old, &dir);
            }
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Old data folder -> new one: a rename when both are on one disk, else a copy.
fn carry_over(old: &std::path::Path, new: &std::path::Path) {
    if let Some(parent) = new.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // an empty folder that was made before is in the way of a rename
    let _ = std::fs::remove_dir(new);
    if std::fs::rename(old, new).is_ok() {
        return;
    }
    fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_type()?.is_dir() {
                copy_dir(&src, &dst)?;
            } else {
                std::fs::copy(&src, &dst)?;
            }
        }
        Ok(())
    }
    let _ = copy_dir(old, new);
}

impl Manager {
    pub fn new(rt: Handle, data_dir: PathBuf) -> anyhow::Result<Arc<Manager>> {
        std::fs::create_dir_all(&data_dir)?;
        let settings = Settings::load(&data_dir.join("settings.json"));
        settings.create_folders();
        let proxy = ProxyConfig::from_settings(&settings);
        // a broken manual proxy must not keep the app from starting
        let client = build_client_with(&proxy).or_else(|_| build_client_with(&ProxyConfig { mode: 1, ..Default::default() }))?;
        let shared = Arc::new(Shared::new(client, SpeedLimiter::new(settings.effective_limit())));

        let mut entries = BTreeMap::new();
        let mut next_id = 1;
        let mut dirty = false;
        for mut rec in store::load_downloads(&data_dir.join("downloads.json")) {
            if !matches!(rec.status, Status::Completed | Status::Failed | Status::Paused | Status::Missing) {
                rec.status = Status::Paused;
                dirty = true;
            }
            if reconcile_missing_status(&mut rec) {
                dirty = true;
            }
            let progress = Arc::new(Progress::default());
            let bytes = if rec.kind != DownloadKind::Hls && !rec.segments.is_empty() {
                segments::downloaded(&rec.segments) + segments::downloaded(&rec.audio_segments)
            } else {
                rec.downloaded
            };
            progress.bytes.store(bytes, Ordering::Relaxed);
            progress.parts_total.store(rec.parts_total, Ordering::Relaxed);
            progress.parts_done.store(rec.parts_done, Ordering::Relaxed);
            next_id = next_id.max(rec.id + 1);
            entries.insert(
                rec.id,
                Entry {
                    segs: Arc::new(Mutex::new(rec.segments.clone())),
                    audio_segs: Arc::new(Mutex::new(rec.audio_segments.clone())),
                    limiter: Arc::new(SpeedLimiter::new(rec.speed_limit_kb.unwrap_or(0) * 1024)),
                    rec,
                    progress,
                    task: None,
                    speed: SpeedMeter::default(),
                    quota_prev: 0,
                },
            );
        }
        let startup_queues: Vec<u64> =
            settings.queues.iter().filter(|q| q.schedule.on_startup).map(|q| q.id).collect();
        let torrents = TorrentEngine::new(data_dir.clone());

        let mgr = Arc::new(Manager {
            inner: Mutex::new(Inner {
                entries,
                next_id,
                dirty,
                last_save: Instant::now(),
                sched_minute: None,
                completed: Vec::new(),
                exit_requested: false,
                when_all_done: AfterDone::Nothing,
                all_done_seen_active: false,
                events: Vec::new(),
                power_request: None,
                quota_log: VecDeque::new(),
                quota_paused: Vec::new(),
                quota_blocked: false,
                queue_armed: HashSet::new(),
                last_missing_check: Instant::now(),
            }),
            settings: RwLock::new(settings),
            shared,
            proxy: Mutex::new(proxy),
            rt: rt.clone(),
            data_dir,
            torrents,
        });

        for q in startup_queues {
            mgr.start_queue(q);
        }
        let m = mgr.clone();
        rt.spawn(async move {
            let mut every = tokio::time::interval(Duration::from_millis(200));
            loop {
                every.tick().await;
                m.tick();
            }
        });
        Ok(mgr)
    }

    // ---------------------------------------------------------------- settings

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// Read one value of the settings without copying all of them (the timers ask
    /// 10 times a second).
    pub fn peek<R>(&self, f: impl FnOnce(&Settings) -> R) -> R {
        f(&self.settings.read().unwrap())
    }

    /// The full request headers of a download (cookies included); a download's view
    /// leaves the cookies out.
    pub fn headers_of(&self, id: DownloadId) -> Option<RequestHeaders> {
        self.inner.lock().unwrap().entries.get(&id).map(|e| e.rec.headers.clone())
    }

    pub fn set_settings(self: &Arc<Self>, s: Settings) -> anyhow::Result<()> {
        self.shared.limiter.set_rate(s.effective_limit());
        let proxy = ProxyConfig::from_settings(&s);
        if *self.proxy.lock().unwrap() != proxy {
            self.shared.set_client(build_client_with(&proxy)?);
            *self.proxy.lock().unwrap() = proxy;
        }
        s.save(&self.data_dir.join("settings.json"))?;
        s.create_folders();
        *self.settings.write().unwrap() = s;
        self.pump();
        Ok(())
    }

    pub fn runtime(&self) -> &Handle {
        &self.rt
    }

    // ---------------------------------------------------------------- actions

    /// Look at a URL without downloading it (for the "add" dialog).
    pub async fn probe(&self, url: &str, headers: &RequestHeaders) -> anyhow::Result<ProbeResult> {
        let (ua, headers) = {
            let s = self.settings.read().unwrap();
            (s.user_agent.clone(), with_login(&s, url, headers))
        };
        http::probe(&self.shared.client(), url, &headers, &ua).await
    }

    /// The HTTP client (with the proxy settings), for the site grabber.
    pub fn client(&self) -> reqwest::Client {
        self.shared.client()
    }

    pub fn add(self: &Arc<Self>, req: NewDownload) -> DownloadId {
        let settings = self.settings();
        let probe = req.probe.clone();
        let auto_name = req.file_name.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) && req.probe.is_none();
        let wanted = req
            .file_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(filename::sanitize)
            .or_else(|| probe.as_ref().map(|p| p.file_name.clone()))
            .or_else(|| filename::from_url(&req.url).map(|n| filename::sanitize(&n)))
            .unwrap_or_else(|| "download".into());
        let category = settings.category_of(&wanted, &req.url);
        let queue_folder = req
            .queue
            .and_then(|q| settings.queue(q))
            .and_then(|q| q.folder.clone())
            .filter(|d| !d.as_os_str().is_empty());
        let dir = req
            .save_dir
            .clone()
            .filter(|d| !d.as_os_str().is_empty())
            .or(queue_folder)
            .unwrap_or_else(|| settings.dir_for(&category));
        let _ = std::fs::create_dir_all(&dir);

        let audio_url = req.audio_url.clone().filter(|u| !u.trim().is_empty());
        let kind = if audio_url.is_some() {
            DownloadKind::Dash
        } else {
            probe.as_ref().map(|p| p.kind).unwrap_or_else(|| {
            if req.url.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".m3u8") {
                DownloadKind::Hls
            } else {
                DownloadKind::Http
            }
        })
        };

        let mut inner = self.inner.lock().unwrap();
        let file_name = free_name(&inner, &dir, &wanted);
        let id = inner.next_id;
        inner.next_id += 1;
        let early = req.early;
        let rec = DownloadRecord {
            id,
            url: req.url.clone(),
            final_url: probe.as_ref().map(|p| p.final_url.clone()),
            file_name,
            save_dir: dir,
            kind,
            // for Dash the real total (video + audio) is known once it starts
            total_size: if kind == DownloadKind::Dash { None } else { probe.as_ref().and_then(|p| p.total_size) },
            resumable: probe.as_ref().map(|p| p.resumable).unwrap_or(false),
            segments: Vec::new(),
            audio_url,
            audio_segments: Vec::new(),
            video_size: None,
            source_page: req.source_page.clone(),
            source_key: req.source_key.clone(),
            queue: req.queue,
            auto_name,
            description: req.description.clone().filter(|d| !d.trim().is_empty()),
            speed_limit_kb: None,
            on_complete: AfterDone::Nothing,
            downloaded: 0,
            parts_total: 0,
            parts_done: 0,
            status: if req.start { Status::Queued } else { Status::Paused },
            error: None,
            headers: req.headers,
            connections: req.connections.unwrap_or(settings.default_connections()).clamp(1, 32),
            category,
            added_at: Utc::now(),
            finished_at: None,
            temp_dir: settings
                .temp_dir
                .clone()
                .filter(|t| !t.as_os_str().is_empty() && std::fs::create_dir_all(t).is_ok()),
            queue_pos: id,
            last_try: None,
            server_time: probe.as_ref().and_then(|p| p.last_modified),
            retry_count: 0,
            pick_quality: req.pick_quality.clone(),
            work_stem: None,
            torrent: None,
        };
        let mut rec = rec;
        if early {
            // parts get a fixed name in a fixed folder: name and folder can still change
            rec.work_stem = Some(format!(".batiie-{id}"));
            if rec.temp_dir.is_none() {
                rec.temp_dir = Some(rec.save_dir.clone());
            }
            rec.auto_name = false;
        }
        inner.entries.insert(
            id,
            Entry {
                rec,
                segs: Arc::new(Mutex::new(Vec::new())),
                audio_segs: Arc::new(Mutex::new(Vec::new())),
                limiter: Arc::new(SpeedLimiter::new(0)),
                progress: Arc::new(Progress::default()),
                task: None,
                speed: SpeedMeter::default(),
                quota_prev: 0,
            },
        );
        inner.dirty = true;
        drop(inner);
        self.pump();
        id
    }

    /// The BitTorrent session owner (the "Add torrent" windows use it to
    /// read a torrent's contents before it starts).
    pub fn torrent_engine(&self) -> Arc<TorrentEngine> {
        self.torrents.clone()
    }

    /// Add a torrent (.torrent file or magnet link) from the "Add torrent"
    /// window. The torrent itself was already read (its metadata is in the
    /// request); here it becomes a list entry like every other download.
    pub fn add_torrent(self: &Arc<Self>, req: TorrentRequest) -> anyhow::Result<DownloadId> {
        if req.files.is_empty() {
            anyhow::bail!("select at least one file to download");
        }
        let settings = self.settings();
        let sizes: Vec<_> = req.meta.files.iter().map(|file| file.size).collect();
        let wanted = selected_torrent_size(&req.files, &sizes)?;

        // the name: the torrent's own, or the single file's name; a torrent
        // with many files gets a folder of its own inside the chosen one
        let wanted_name = torrent_display_name(&req.meta);
        let multi = req.meta.files.len() > 1;

        // keep our own copy of the .torrent file, so the download survives
        // the original being moved or deleted
        let source = match &req.source {
            TorrentSource::Torrent(p) => {
                let dest = self.torrents.library_dir().join(format!("{}.torrent", req.meta.info_hash));
                if p != &dest {
                    std::fs::copy(p, &dest)
                        .with_context(|| format!("could not copy {}", p.display()))?;
                }
                TorrentSource::Torrent(dest)
            }
            other => other.clone(),
        };

        let mut inner = self.inner.lock().unwrap();
        if inner.entries.values().any(|e| e.rec.torrent.as_ref().is_some_and(|t| t.info_hash == req.meta.info_hash)) {
            anyhow::bail!("this torrent is already in the download list");
        }
        let name = free_name(&inner, &req.save_dir, &wanted_name);
        let work_dir =
            if multi { req.save_dir.join(&name) } else { req.save_dir.clone() };
        // a file or folder with this name would be written over
        let target = req.save_dir.join(&name);
        if target.exists() {
            anyhow::bail!("\"{}\" already exists there - choose another folder", name);
        }
        let _ = std::fs::create_dir_all(&req.save_dir);
        if multi {
            let _ = std::fs::create_dir_all(&work_dir);
        }

        let id = inner.next_id;
        inner.next_id += 1;
        let rec = DownloadRecord {
            id,
            url: source.display(),
            final_url: None,
            file_name: name,
            save_dir: req.save_dir.clone(),
            kind: DownloadKind::Torrent,
            total_size: Some(wanted),
            resumable: true,
            segments: Vec::new(),
            audio_url: None,
            audio_segments: Vec::new(),
            video_size: None,
            source_page: None,
            source_key: None,
            queue: req.queue,
            auto_name: false,
            description: req.description.clone().filter(|d| !d.trim().is_empty()),
            speed_limit_kb: None,
            on_complete: AfterDone::Nothing,
            downloaded: 0,
            parts_total: 0,
            parts_done: 0,
            status: if req.start { Status::Queued } else { Status::Paused },
            error: None,
            headers: RequestHeaders::default(),
            connections: 0,
            category: settings.category_of(&req.meta.files.first().map(|f| f.path.clone()).unwrap_or_default(), &source.display()),
            added_at: Utc::now(),
            finished_at: None,
            temp_dir: None,
            queue_pos: id,
            last_try: None,
            server_time: None,
            retry_count: 0,
            pick_quality: None,
            work_stem: None,
            torrent: Some(TorrentEntry {
                source,
                files: req.files,
                work_dir,
                info_hash: req.meta.info_hash,
                total_size: wanted,
                file_list: Arc::new(
                    req.meta
                        .files
                        .iter()
                        .map(|f| TorrentFileSpec { path: f.path.clone(), size: f.size })
                        .collect(),
                ),
            }),
        };
        inner.entries.insert(
            id,
            Entry {
                rec,
                segs: Arc::new(Mutex::new(Vec::new())),
                audio_segs: Arc::new(Mutex::new(Vec::new())),
                limiter: Arc::new(SpeedLimiter::new(0)),
                progress: Arc::new(Progress::default()),
                task: None,
                speed: SpeedMeter::default(),
                quota_prev: 0,
            },
        );
        inner.dirty = true;
        drop(inner);
        self.pump();
        Ok(id)
    }

    /// Change the selected files of a torrent. Empty selections are invalid.
    pub async fn set_torrent_files(&self, id: DownloadId, files: Vec<usize>) -> anyhow::Result<()> {
        let (hash, size) = {
            let inner = self.inner.lock().unwrap();
            let e = inner.entries.get(&id).ok_or_else(|| anyhow!("download was removed"))?;
            if e.task.is_some() || e.rec.status.is_running() {
                anyhow::bail!("stop the torrent before changing selected files");
            }
            let t = e.rec.torrent.as_ref().ok_or_else(|| anyhow!("download is not a torrent"))?;
            let sizes: Vec<_> = t.file_list.iter().map(|f| f.size).collect();
            let size = selected_torrent_size(&files, &sizes)?;
            (t.info_hash.clone(), size)
        };
        self.torrents.update_files(&hash, files.clone()).await?;
        let have = self.torrent_have(id);
        let selected_have: u64 = files.iter().filter_map(|&i| have.get(i).copied()).sum();
        let mut inner = self.inner.lock().unwrap();
        let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download was removed"))?;
        if e.task.is_some() || e.rec.status.is_running() {
            anyhow::bail!("stop the torrent before changing selected files");
        }
        let t = e.rec.torrent.as_mut().ok_or_else(|| anyhow!("download is not a torrent"))?;
        if t.info_hash != hash { anyhow::bail!("torrent changed while updating its selection"); }
        t.files = files;
        t.total_size = size;
        e.rec.total_size = Some(size);
        e.rec.downloaded = selected_have.min(size);
        e.progress.bytes.store(e.rec.downloaded, Ordering::Relaxed);
        e.quota_prev = e.rec.downloaded;
        if e.rec.status == Status::Completed && e.rec.downloaded < size {
            e.rec.status = Status::Paused;
            e.rec.finished_at = None;
            e.rec.error = None;
        }
        inner.dirty = true;
        Ok(())
    }

    /// How much of every file of a torrent is on the disk, aligned with the
    /// record's file list (empty while the torrent is not in the session,
    /// e.g. before it was started after a restart).
    pub fn torrent_have(&self, id: DownloadId) -> Vec<u64> {
        let hash = {
            let inner = self.inner.lock().unwrap();
            let Some(e) = inner.entries.get(&id) else { return Vec::new() };
            match &e.rec.torrent {
                Some(t) => t.info_hash.clone(),
                None => return Vec::new(),
            }
        };
        let Ok(h) = torrent::parse_info_hash(&hash) else { return Vec::new() };
        let Some(session) = self.torrents.session_if_running() else { return Vec::new() };
        let Some(handle) = session.get(librqbit::api::TorrentIdOrHash::Hash(h)) else { return Vec::new() };
        torrent::file_progress(&handle.stats())
    }

    /// Stop a torrent in the session when its list entry goes away. The
    /// files stay unless `delete_files` is true - then the torrent's own
    /// folder (many files) or its file (one file) goes too.
    fn detach_torrent(&self, rec: &DownloadRecord, delete_files: bool) -> Option<tokio::task::JoinHandle<()>> {
        if rec.kind != DownloadKind::Torrent {
            return None;
        }
        let Some(t) = &rec.torrent else { return None; };
        let engine = self.torrents.clone();
        let hash = t.info_hash.clone();
        let multi = t.work_dir != rec.save_dir;
        let work_dir = t.work_dir.clone();
        let target = rec.target_path();
        Some(self.rt.spawn(async move {
            engine.remove(&hash, delete_files).await;
            if delete_files {
                for _ in 0..8 {
                    let gone = if multi {
                        !work_dir.exists() || std::fs::remove_dir_all(&work_dir).is_ok()
                    } else {
                        !target.exists() || std::fs::remove_file(&target).is_ok()
                    };
                    if gone {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }))
    }

    fn detach_torrent_blocking(&self, rec: &DownloadRecord, delete_files: bool) {
        let Some(handle) = self.detach_torrent(rec, delete_files) else { return; };
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.rt.spawn(async move {
            let _ = handle.await;
            let _ = tx.send(());
        });
        // Avoid blocking an async worker thread when possible.
        if tokio::runtime::Handle::try_current().is_ok() {
            let _ = std::thread::spawn(move || rx.recv_timeout(Duration::from_secs(30))).join();
        } else {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
    }

    /// Resume / start one download (it waits in the queue if too many run).
    pub fn start(self: &Arc<Self>, id: DownloadId) {
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(e) = inner.entries.get_mut(&id) {
                if matches!(e.rec.status, Status::Paused | Status::Failed) {
                    e.rec.status = Status::Queued;
                    e.rec.error = None;
                }
            }
            inner.dirty = true;
        }
        self.pump();
    }

    pub fn pause(&self, id: DownloadId) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(e) = inner.entries.get_mut(&id) {
            if e.rec.status.is_running() || e.rec.status == Status::Queued {
                e.rec.status = Status::Paused;
            }
            if let Some(t) = &e.task {
                t.cancel();
            }
        }
        inner.dirty = true;
    }

    pub fn start_all(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock().unwrap();
            for e in inner.entries.values_mut() {
                if matches!(e.rec.status, Status::Paused | Status::Failed) {
                    e.rec.status = Status::Queued;
                    e.rec.error = None;
                }
            }
            inner.dirty = true;
        }
        self.pump();
    }

    pub fn pause_all(&self) {
        let mut inner = self.inner.lock().unwrap();
        for e in inner.entries.values_mut() {
            if e.rec.status.is_running() || e.rec.status == Status::Queued {
                e.rec.status = Status::Paused;
            }
            if let Some(t) = &e.task {
                t.cancel();
            }
        }
        inner.dirty = true;
    }

    /// Remove from the list. Partial data is always deleted; the finished
    /// file only when `delete_file` is true.
    pub fn remove(&self, id: DownloadId, delete_file: bool) {
        let entry = {
            let mut inner = self.inner.lock().unwrap();
            inner.quota_paused.retain(|&x| x != id);
            inner.dirty = true;
            inner.entries.remove(&id)
        };
        let Some(entry) = entry else { return };
        if let Some(t) = &entry.task {
            t.cancel();
        }
        let rec = entry.rec;
        let _ = self.detach_torrent(&rec, delete_file);
        self.rt.spawn(async move {
            // give running connections a moment to close their file handles
            tokio::time::sleep(Duration::from_millis(800)).await;
            for _ in 0..5 {
                let mut ok = remove_temp_files(&rec);
                if delete_file && rec.status == Status::Completed && rec.target_path().exists() {
                    let target = rec.target_path();
                    ok &= if target.is_dir() { std::fs::remove_dir_all(&target).is_ok() } else { std::fs::remove_file(&target).is_ok() };
                }
                if ok {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    /// Remove many downloads from the list at once (files stay on the disk,
    /// unfinished parts are cleaned up): one lock, one background clean-up.
    pub fn remove_many(&self, ids: &[DownloadId]) {
        let gone: Vec<Entry> = {
            let mut inner = self.inner.lock().unwrap();
            if !ids.is_empty() {
                inner.quota_paused.retain(|id| !ids.contains(id));
            }
            inner.dirty = true;
            ids.iter().filter_map(|id| inner.entries.remove(id)).collect()
        };
        if gone.is_empty() {
            return;
        }
        let mut recs = Vec::with_capacity(gone.len());
        for e in gone {
            if let Some(t) = &e.task {
                t.cancel();
            }
            let _ = self.detach_torrent(&e.rec, false);
            if e.rec.status != Status::Completed {
                recs.push(e.rec);
            }
        }
        if recs.is_empty() {
            return;
        }
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            for _ in 0..5 {
                let mut left = Vec::new();
                for rec in recs {
                    if !remove_temp_files(&rec) {
                        left.push(rec);
                    }
                }
                if left.is_empty() {
                    break;
                }
                recs = left;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    /// Take a download back completely: stop it and delete everything it
    /// wrote (parts, temporary files and the finished file), as if it had
    /// never started. Used when "Download File Info" is cancelled.
    pub fn discard(&self, id: DownloadId) {
        let entry = {
            let mut inner = self.inner.lock().unwrap();
            inner.quota_paused.retain(|&x| x != id);
            inner.dirty = true;
            inner.entries.remove(&id)
        };
        let Some(entry) = entry else { return };
        if let Some(t) = &entry.task {
            t.cancel();
        }
        let rec = entry.rec;
        let _ = self.detach_torrent(&rec, true);
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            // the file got its name when it was added (a free one), so
            // whatever is there now was written by this download
            for _ in 0..8 {
                let mut ok = remove_temp_files(&rec);
                let target = rec.target_path();
                if target.exists() {
                    ok &= if target.is_dir() {
                        std::fs::remove_dir_all(&target).is_ok()
                    } else {
                        std::fs::remove_file(&target).is_ok()
                    };
                }
                if ok {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    /// Move / rename a finished file ("Save as" for downloads that are done).
    pub fn move_file(&self, id: DownloadId, new_path: &Path) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
        if !matches!(e.rec.status, Status::Completed | Status::Missing) {
            anyhow::bail!("only finished downloads can be moved");
        }
        if e.rec.kind == DownloadKind::Torrent {
            let rec_clone = e.rec.clone();
            // release lock while waiting for session detach
            drop(inner);
            self.detach_torrent_blocking(&rec_clone, false);
            inner = self.inner.lock().unwrap();
            let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
            if !matches!(e.rec.status, Status::Completed | Status::Missing) {
                anyhow::bail!("only finished downloads can be moved");
            }
        }
        let from = {
            let e = inner.entries.get(&id).ok_or_else(|| anyhow!("download not found"))?;
            e.rec.target_path()
        };
        if let Some(dir) = new_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if from != new_path {
            if std::fs::rename(&from, new_path).is_err() {
                // another drive: copy to temp, then rename, then remove old
                let tmp_name = format!(
                    ".{}.batiie-move-{}-{}",
                    new_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("download"),
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                );
                let tmp = new_path.with_file_name(tmp_name);
                if let Err(err) = copy_path(&from, &tmp) {
                    let _ = remove_path(&tmp);
                    return Err(err.into());
                }
                if let Err(err) = std::fs::rename(&tmp, new_path) {
                    let _ = remove_path(&tmp);
                    return Err(err.into());
                }
                if let Err(err) = remove_path(&from) {
                    // target is already in place; keep record consistent and report cleanup issue
                    let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
                    e.rec.save_dir = new_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                    e.rec.file_name = new_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| e.rec.file_name.clone());
                    e.rec.category = self.settings.read().unwrap().category_of(&e.rec.file_name, &e.rec.url);
                    inner.dirty = true;
                    return Err(err.into());
                }
            }
        }
        let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
        e.rec.save_dir = new_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        e.rec.file_name = new_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| e.rec.file_name.clone());
        e.rec.category = self.settings.read().unwrap().category_of(&e.rec.file_name, &e.rec.url);
        inner.dirty = true;
        Ok(())
    }

    /// Put every download back into the category its file type says
    /// (after categories were added, changed or deleted).
    pub fn recategorize(&self) {
        let s = self.settings();
        let names = s.category_names();
        let mut inner = self.inner.lock().unwrap();
        for e in inner.entries.values_mut() {
            let wanted = s.category_of(&e.rec.file_name, &e.rec.url);
            if !names.contains(&e.rec.category) || wanted != "General" {
                e.rec.category = wanted;
            }
        }
        inner.dirty = true;
    }

    /// "Refresh download address": continue an unfinished download from a
    /// new link (the old one expired).
    pub fn set_url(self: &Arc<Self>, id: DownloadId, url: &str, headers: Option<RequestHeaders>) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(e) = inner.entries.get_mut(&id) {
            // a torrent keeps its magnet / .torrent file: no address to refresh
            if e.rec.kind == DownloadKind::Torrent {
                return;
            }
            if let Some(t) = &e.task {
                t.cancel();
            }
            e.rec.url = url.to_string();
            e.rec.final_url = None;
            if let Some(h) = headers {
                let auth = e.rec.headers.auth.clone();
                e.rec.headers = h;
                if e.rec.headers.auth.is_none() {
                    e.rec.headers.auth = auth;
                }
            }
            if e.rec.status == Status::Failed {
                e.rec.status = Status::Paused;
                e.rec.error = None;
            }
        }
        inner.dirty = true;
    }

    /// Changes from the File Properties window.
    pub fn update_details(&self, id: DownloadId, d: DetailsEdit) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
        if let Some(u) = d.url.filter(|u| !u.trim().is_empty() && *u != e.rec.url) {
            if matches!(e.rec.status, Status::Completed | Status::Missing) {
                anyhow::bail!("the address of a finished download can't be changed");
            }
            // a torrent's magnet / .torrent file is not editable
            if e.rec.kind != DownloadKind::Torrent {
                e.rec.url = u.trim().to_string();
                e.rec.final_url = None;
            }
        }
        e.rec.headers.referer = d.referer.filter(|r| !r.trim().is_empty());
        e.rec.description = d.description.filter(|r| !r.trim().is_empty());
        e.rec.headers.auth = d.auth.filter(|(u, _)| !u.trim().is_empty());
        inner.dirty = true;
        Ok(())
    }

    /// Unfinished download: save to another folder / name (nothing written yet,
    /// or the temporary file moves along).
    pub fn change_target(&self, id: DownloadId, dir: &Path, name: &str) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
        if e.task.is_some() {
            anyhow::bail!("stop the download first");
        }
        if matches!(e.rec.status, Status::Completed | Status::Missing) {
            anyhow::bail!("use Move / Rename for finished files");
        }
        if e.rec.kind == DownloadKind::Torrent {
            anyhow::bail!("choose the folder in the torrent's Properties window instead");
        }
        let old = e.rec.clone();
        std::fs::create_dir_all(dir)?;
        let mut new = old.clone();
        new.save_dir = dir.to_path_buf();
        new.file_name = filename::sanitize(name);
        new.auto_name = false;

        let moves: Vec<(PathBuf, PathBuf)> = old
            .temp_paths()
            .into_iter()
            .zip(new.temp_paths())
            .filter(|(from, to)| from.exists() && from != to)
            .collect();
        // Preflight: avoid obvious destination conflicts.
        for (_, to) in &moves {
            if to.exists() {
                anyhow::bail!("could not move the partly downloaded data: destination already exists");
            }
        }
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (from, to) in &moves {
            let res = std::fs::rename(from, to).or_else(|_| copy_path(from, to).and_then(|_| remove_path(from)));
            if let Err(err) = res {
                // rollback
                for (src, dst) in moved.iter().rev() {
                    let _ = std::fs::rename(dst, src).or_else(|_| copy_path(dst, src).and_then(|_| remove_path(dst)));
                }
                return Err(anyhow!("could not move the partly downloaded data: {err}"));
            }
            moved.push((from.clone(), to.clone()));
        }

        e.rec.save_dir = new.save_dir;
        e.rec.file_name = new.file_name;
        e.rec.auto_name = false;
        inner.dirty = true;
        Ok(())
    }

    /// The "Download File Info" window was confirmed for a download that
    /// already started in the background: give it the final folder, name,
    /// note and login. Works while it downloads.
    pub fn retarget(
        &self,
        id: DownloadId,
        dir: &Path,
        name: &str,
        description: Option<String>,
        auth: Option<(String, String)>,
    ) -> anyhow::Result<()> {
        let done = {
            let mut inner = self.inner.lock().unwrap();
            let e = inner.entries.get_mut(&id).ok_or_else(|| anyhow!("download not found"))?;
            e.rec.description = description.filter(|d| !d.trim().is_empty());
            if auth.is_some() || e.rec.headers.auth.is_some() {
                e.rec.headers.auth = auth.filter(|(u, _)| !u.trim().is_empty());
            }
            let done = matches!(e.rec.status, Status::Completed | Status::Missing);
            if !done {
                let name = filename::sanitize(name);
                if dir != e.rec.save_dir || name != e.rec.file_name {
                    let stable = e.rec.work_stem.is_some();
                    let has_partial = e.task.is_some()
                        || e.rec.downloaded > 0
                        || !e.rec.segments.is_empty()
                        || !e.rec.audio_segments.is_empty()
                        || e.rec.temp_paths().iter().any(|p| p.exists());
                    if !stable && has_partial {
                        anyhow::bail!("stop the download before changing its folder or name");
                    }
                    std::fs::create_dir_all(dir)?;
                    e.rec.save_dir = dir.to_path_buf();
                    e.rec.file_name = name;
                    e.rec.category = self.settings.read().unwrap().category_of(&e.rec.file_name, &e.rec.url);
                }
            }
            inner.dirty = true;
            done
        };
        // finished already (small file): move the file itself
        if done {
            let target = dir.join(filename::sanitize(name));
            let current = self.get(id).map(|v| v.save_path).unwrap_or_default();
            if target != current {
                self.move_file(id, &target)?;
            }
        }
        Ok(())
    }

    /// Files of a queue in their download order.
    pub fn queue_files(&self, queue: u64) -> Vec<DownloadView> {
        let inner = self.inner.lock().unwrap();
        let mut v: Vec<DownloadView> =
            inner.entries.values().filter(|e| e.rec.queue == Some(queue)).map(make_view).collect();
        v.sort_by_key(|x| (x.queue_pos, x.id));
        v
    }

    /// Move a file up (-1) or down (+1) inside its queue.
    pub fn move_in_queue(&self, id: DownloadId, delta: i32) {
        let mut inner = self.inner.lock().unwrap();
        let Some(q) = inner.entries.get(&id).and_then(|e| e.rec.queue) else { return };
        let mut order: Vec<(u64, DownloadId)> = inner
            .entries
            .values()
            .filter(|e| e.rec.queue == Some(q))
            .map(|e| (e.rec.queue_pos, e.rec.id))
            .collect();
        order.sort();
        let Some(i) = order.iter().position(|(_, x)| *x == id) else { return };
        let j = i as i64 + delta as i64;
        if j < 0 || j >= order.len() as i64 {
            return;
        }
        order.swap(i, j as usize);
        // renumber so positions are unique
        for (n, (_, x)) in order.iter().enumerate() {
            if let Some(e) = inner.entries.get_mut(x) {
                e.rec.queue_pos = n as u64 + 1;
            }
        }
        inner.dirty = true;
    }

    /// Sounds, messages: what happened since the last call.
    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.inner.lock().unwrap().events)
    }

    /// Shut down / sleep / hibernate asked for (the app shows a countdown first).
    pub fn take_power_request(&self) -> Option<AfterDone> {
        self.inner.lock().unwrap().power_request.take()
    }

    /// Speed limit for one download (None = no limit). Takes effect at once.
    pub fn set_download_limit(&self, id: DownloadId, kb: Option<u64>) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(e) = inner.entries.get_mut(&id) {
            e.rec.speed_limit_kb = kb.filter(|k| *k > 0);
            e.limiter.set_rate(e.rec.speed_limit_kb.unwrap_or(0) * 1024);
        }
        inner.dirty = true;
    }

    /// What to do when this download finishes (shut down, sleep...).
    pub fn set_on_complete(&self, id: DownloadId, action: AfterDone) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(e) = inner.entries.get_mut(&id) {
            e.rec.on_complete = action;
        }
        inner.dirty = true;
    }

    /// What to do once every running and waiting download has finished.
    pub fn set_when_all_done(&self, action: AfterDone) {
        let mut inner = self.inner.lock().unwrap();
        inner.when_all_done = action;
        inner.all_done_seen_active = false;
    }

    pub fn when_all_done(&self) -> AfterDone {
        self.inner.lock().unwrap().when_all_done
    }

    /// Every address in the list (for "Export").
    pub fn all_urls(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .entries
            .values()
            .map(|e| e.rec.source_page.clone().unwrap_or_else(|| e.rec.url.clone()))
            .collect()
    }

    /// Is this address already in the list? Returns its id.
    pub fn find_url(&self, url: &str) -> Option<DownloadId> {
        let inner = self.inner.lock().unwrap();
        inner
            .entries
            .values()
            .find(|e| e.rec.url == url || e.rec.source_page.as_deref() == Some(url))
            .map(|e| e.rec.id)
    }

    pub fn remove_completed(&self) {
        let gone: Vec<DownloadRecord> = {
            let mut inner = self.inner.lock().unwrap();
            let gone: Vec<DownloadRecord> = inner
                .entries
                .values()
                .filter(|e| matches!(e.rec.status, Status::Completed | Status::Missing))
                .map(|e| e.rec.clone())
                .collect();
            inner.entries.retain(|_, e| !matches!(e.rec.status, Status::Completed | Status::Missing));
            inner.dirty = true;
            gone
        };
        // finished torrents stop seeding when they leave the list
        for rec in gone {
            self.detach_torrent(&rec, false);
        }
    }

    /// Start a failed/finished download again from zero.
    pub fn restart(self: &Arc<Self>, id: DownloadId) {
        let mut inner = self.inner.lock().unwrap();
        if inner.entries.get(&id).map(|e| e.task.is_some()).unwrap_or(true) {
            return;
        }
        inner.quota_paused.retain(|&x| x != id);
        let Some(e) = inner.entries.get_mut(&id) else { return };
        // reset common runtime state
        e.rec.downloaded = 0;
        e.rec.parts_done = 0;
        e.rec.parts_total = 0;
        e.rec.finished_at = None;
        e.rec.error = None;
        e.rec.retry_count = 0;
        e.rec.segments.clear();
        e.rec.audio_segments.clear();
        e.progress.bytes.store(0, Ordering::Relaxed);
        e.progress.parts_done.store(0, Ordering::Relaxed);
        e.progress.parts_total.store(0, Ordering::Relaxed);
        e.progress.connections.store(0, Ordering::Relaxed);
        e.progress.uploaded.store(0, Ordering::Relaxed);
        e.progress.up_bps.store(0, Ordering::Relaxed);
        e.progress.peers.store(0, Ordering::Relaxed);
        e.progress.seen.store(0, Ordering::Relaxed);
        e.progress.checking.store(false, Ordering::Relaxed);
        e.progress.assembling.store(false, Ordering::Relaxed);
        e.segs.lock().unwrap().clear();
        e.audio_segs.lock().unwrap().clear();
        e.speed.samples.clear();
        e.speed.value = 0.0;
        e.quota_prev = 0;

        if e.rec.kind == DownloadKind::Torrent {
            let info = e.rec.torrent.clone();
            let save_dir = e.rec.save_dir.clone();
            let target = e.rec.target_path();
            // Hold in Paused until the old session/files are detached.
            e.rec.status = Status::Paused;
            inner.dirty = true;
            let mgr = self.clone();
            drop(inner);
            self.rt.spawn(async move {
                if let Some(t) = info {
                    let multi = t.work_dir != save_dir;
                    let work_dir = t.work_dir.clone();
                    mgr.torrents.remove(&t.info_hash, true).await;
                    for _ in 0..8 {
                        let gone = if multi {
                            !work_dir.exists() || std::fs::remove_dir_all(&work_dir).is_ok()
                        } else {
                            !target.exists() || std::fs::remove_file(&target).is_ok()
                        };
                        if gone {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(700)).await;
                    }
                }
                {
                    let mut inner = mgr.inner.lock().unwrap();
                    if let Some(e) = inner.entries.get_mut(&id) {
                        if e.task.is_none() && e.rec.kind == DownloadKind::Torrent {
                            e.rec.status = Status::Queued;
                            e.rec.error = None;
                            e.rec.downloaded = 0;
                            e.progress.bytes.store(0, Ordering::Relaxed);
                            e.quota_prev = 0;
                        }
                    }
                    inner.dirty = true;
                }
                mgr.pump();
            });
            return;
        }

        remove_temp_files(&e.rec);
        e.rec.status = Status::Queued;
        inner.dirty = true;
        drop(inner);
        self.pump();
    }

    // ---------------------------------------------------------------- queries

    pub fn snapshot(&self) -> Vec<DownloadView> {
        let inner = self.inner.lock().unwrap();
        inner.entries.values().map(make_view).collect()
    }

    /// One download (cheap: used many times a second by progress windows).
    pub fn get(&self, id: DownloadId) -> Option<DownloadView> {
        self.inner.lock().unwrap().entries.get(&id).map(make_view)
    }

    /// Downloads that finished since the last call (for the "complete" popup).
    pub fn take_completed(&self) -> Vec<DownloadId> {
        std::mem::take(&mut self.inner.lock().unwrap().completed)
    }

    /// The scheduler asked the app to close.
    pub fn take_exit_request(&self) -> bool {
        std::mem::take(&mut self.inner.lock().unwrap().exit_requested)
    }

    /// Stop everything and write the state to disk (call before exiting).
    pub fn shutdown(&self) {
        let records = {
            let mut inner = self.inner.lock().unwrap();
            for e in inner.entries.values_mut() {
                if let Some(t) = &e.task {
                    t.cancel();
                }
                if e.rec.status.is_running() || e.rec.status == Status::Queued {
                    e.rec.status = Status::Paused;
                }
            }
            collect_records(&inner)
        };
        let _ = store::save_downloads(&self.data_dir.join("downloads.json"), &records);
    }

    // ---------------------------------------------------------------- internals

    /// Launch waiting downloads while there are free slots: no global limit
    /// unless set in options, and each queue runs its own number of files at
    /// a time (1 = one after another).
    fn pump(self: &Arc<Self>) {
        let settings = self.settings.read().unwrap().clone();
        let mut launch = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.quota_blocked {
                return;
            }
            let mut running = inner.entries.values().filter(|e| e.task.is_some()).count();
            let mut per_queue: HashMap<u64, usize> = HashMap::new();
            for e in inner.entries.values().filter(|e| e.task.is_some()) {
                if let Some(q) = e.rec.queue {
                    *per_queue.entry(q).or_default() += 1;
                }
            }
            // queue files go in their queue order
            let mut order: Vec<(u64, DownloadId)> = inner
                .entries
                .values()
                .filter(|e| e.rec.status == Status::Queued && e.task.is_none())
                .map(|e| (if e.rec.queue.is_some() { e.rec.queue_pos } else { e.rec.id }, e.rec.id))
                .collect();
            order.sort();
            for (_, id) in order {
                let Some(e) = inner.entries.get_mut(&id) else { continue };
                if settings.max_active > 0 && running >= settings.max_active as usize {
                    break;
                }
                if e.rec.status != Status::Queued || e.task.is_some() {
                    continue;
                }
                if let Some(q) = e.rec.queue {
                    let limit = settings.queue(q).map(|d| d.max_parallel).unwrap_or(1);
                    let now = per_queue.get(&q).copied().unwrap_or(0);
                    if limit > 0 && now >= limit as usize {
                        continue;
                    }
                    *per_queue.entry(q).or_default() += 1;
                }
                let token = CancellationToken::new();
                e.task = Some(token.clone());
                e.rec.status = Status::Connecting;
                e.rec.last_try = Some(Utc::now());
                e.progress.assembling.store(false, Ordering::Relaxed);
                launch.push((id, token));
                running += 1;
            }
        }
        for (id, token) in launch {
            let m = self.clone();
            self.rt.spawn(async move { m.run_entry(id, token).await });
        }
    }

    // ---------------------------------------------------------------- queues

    /// Start every unfinished download in a queue (they run one after another,
    /// or as many at a time as the queue allows).
    pub fn start_queue(self: &Arc<Self>, queue: u64) {
        {
            let mut inner = self.inner.lock().unwrap();
            let mut any = false;
            for e in inner.entries.values_mut() {
                if e.rec.queue == Some(queue) && matches!(e.rec.status, Status::Paused | Status::Failed) {
                    e.rec.status = Status::Queued;
                    e.rec.error = None;
                    e.rec.retry_count = 0;
                }
                any |= e.rec.queue == Some(queue) && (e.rec.status == Status::Queued || e.task.is_some());
            }
            if any {
                inner.queue_armed.insert(queue);
                inner.events.push(Event::QueueStarted(queue));
            }
            inner.dirty = true;
        }
        self.pump();
    }

    /// Is any file of this queue running or waiting?
    pub fn queue_running(&self, queue: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .entries
            .values()
            .any(|e| e.rec.queue == Some(queue) && (e.task.is_some() || e.rec.status == Status::Queued))
    }

    pub fn stop_queue(&self, queue: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.queue_armed.remove(&queue);
        for e in inner.entries.values_mut() {
            if e.rec.queue != Some(queue) {
                continue;
            }
            if e.rec.status.is_running() || e.rec.status == Status::Queued {
                e.rec.status = Status::Paused;
            }
            if let Some(t) = &e.task {
                t.cancel();
            }
        }
        inner.dirty = true;
    }

    /// Put a download into a queue (None = take it out of any queue).
    pub fn set_queue(self: &Arc<Self>, id: DownloadId, queue: Option<u64>) {
        {
            let mut inner = self.inner.lock().unwrap();
            let last = inner
                .entries
                .values()
                .filter(|e| queue.is_some() && e.rec.queue == queue)
                .map(|e| e.rec.queue_pos)
                .max()
                .unwrap_or(0);
            if let Some(e) = inner.entries.get_mut(&id) {
                if e.rec.queue != queue {
                    e.rec.queue = queue;
                    // goes to the end of its new queue
                    e.rec.queue_pos = last.max(e.rec.id) + 1;
                }
            }
            inner.dirty = true;
        }
        self.pump();
    }

    /// Create a queue and return its id.
    pub fn add_queue(self: &Arc<Self>, name: &str, max_parallel: u32, folder: Option<PathBuf>) -> anyhow::Result<u64> {
        let mut s = self.settings();
        let id = s.queues.iter().map(|q| q.id).max().unwrap_or(MAIN_QUEUE) + 1;
        s.queues.push(QueueDef::new(id, name.trim(), max_parallel, folder));
        self.set_settings(s)?;
        Ok(id)
    }

    pub fn update_queue(self: &Arc<Self>, def: QueueDef) -> anyhow::Result<()> {
        let mut s = self.settings();
        if let Some(q) = s.queues.iter_mut().find(|q| q.id == def.id) {
            *q = def;
        }
        self.set_settings(s)
    }

    /// Delete a queue; its downloads move to the main queue.
    pub fn delete_queue(self: &Arc<Self>, id: u64) -> anyhow::Result<()> {
        if id == MAIN_QUEUE {
            anyhow::bail!("the main queue can't be deleted");
        }
        {
            let mut inner = self.inner.lock().unwrap();
            for e in inner.entries.values_mut() {
                if e.rec.queue == Some(id) {
                    e.rec.queue = Some(MAIN_QUEUE);
                }
            }
            inner.dirty = true;
        }
        let mut s = self.settings();
        s.queues.retain(|q| q.id != id);
        self.set_settings(s)
    }

    async fn run_entry(self: Arc<Self>, id: DownloadId, cancel: CancellationToken) {
        let is_torrent = {
            let inner = self.inner.lock().unwrap();
            inner.entries.get(&id).map(|e| e.rec.kind == DownloadKind::Torrent).unwrap_or(false)
        };
        let result = if is_torrent {
            self.run_torrent(id, cancel.clone()).await
        } else {
            self.run_download(id, cancel.clone()).await
        };
        {
            let mut inner = self.inner.lock().unwrap();
            let mut finished = false;
            let mut failed = false;
            let mut open_file = false;
            let mut mark: Option<(PathBuf, String, Option<String>)> = None;
            let mut action = AfterDone::Nothing;
            let settings = self.settings();
            if let Some(e) = inner.entries.get_mut(&id) {
                e.task = None;
                e.rec.segments = e.segs.lock().unwrap().clone();
                e.rec.audio_segments = e.audio_segs.lock().unwrap().clone();
                e.rec.downloaded = e.progress.bytes.load(Ordering::Relaxed);
                e.rec.parts_total = e.progress.parts_total.load(Ordering::Relaxed);
                e.rec.parts_done = e.progress.parts_done.load(Ordering::Relaxed);
                e.progress.assembling.store(false, Ordering::Relaxed);
                match result {
                    Ok(()) if cancel.is_cancelled() => {
                        if e.rec.status.is_running() {
                            e.rec.status = Status::Paused;
                        }
                    }
                    Ok(()) => {
                        e.rec.status = Status::Completed;
                        e.rec.error = None;
                        e.rec.finished_at = Some(Utc::now());
                        e.rec.segments.clear();
                        e.rec.audio_segments.clear();
                        if e.rec.total_size.is_none() {
                            e.rec.total_size = Some(e.rec.downloaded);
                        }
                        e.segs.lock().unwrap().clear();
                        e.audio_segs.lock().unwrap().clear();
                        finished = true;
                        mark = Some((
                            e.rec.target_path(),
                            e.rec.final_url.clone().unwrap_or_else(|| e.rec.url.clone()),
                            e.rec.headers.referer.clone(),
                        ));
                        action = std::mem::take(&mut e.rec.on_complete);
                        open_file = e.rec.queue.and_then(|q| settings.queue(q)).map(|q| q.open_when_done).unwrap_or(false);
                    }
                    Err(err) if cancel.is_cancelled() || err.is::<Cancelled>() => {
                        if e.rec.status.is_running() {
                            e.rec.status = Status::Paused;
                        }
                    }
                    Err(err) => {
                        // the queue tries a failed file again a few times
                        let retries = e.rec.queue.and_then(|q| settings.queue(q)).map(|q| q.retries).unwrap_or(0);
                        if e.rec.retry_count < retries {
                            e.rec.retry_count += 1;
                            e.rec.status = Status::Queued;
                            e.rec.error = Some(format!("{err:#} (trying again)"));
                        } else {
                            e.rec.status = Status::Failed;
                            e.rec.error = Some(format!("{err:#}"));
                            failed = true;
                        }
                    }
                }
            }
            if finished {
                // before anything can open it: the file comes from the internet
                if let Some((path, host, referrer)) = &mark {
                    system::mark_from_internet(path, host, referrer.as_deref());
                }
                inner.completed.push(id);
                inner.events.push(Event::Completed(id));
                if open_file {
                    inner.events.push(Event::OpenFile(id));
                }
            }
            if failed {
                inner.events.push(Event::Failed(id));
            }
            inner.dirty = true;
            drop(inner);
            if action != AfterDone::Nothing {
                self.after_done(action);
            }
        }
        self.pump();
    }

    fn update(&self, id: DownloadId, f: impl FnOnce(&mut DownloadRecord)) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(e) = inner.entries.get_mut(&id) {
            f(&mut e.rec);
        }
        inner.dirty = true;
    }

    async fn run_download(self: &Arc<Self>, id: DownloadId, cancel: CancellationToken) -> anyhow::Result<()> {
        let settings = self.settings();
        let (mut rec, segs, audio_segs, progress, limiter) = {
            let inner = self.inner.lock().unwrap();
            let e = inner.entries.get(&id).ok_or_else(|| anyhow!("download was removed"))?;
            (e.rec.clone(), e.segs.clone(), e.audio_segs.clone(), e.progress.clone(), e.limiter.clone())
        };
        if let Some(q) = rec.pick_quality.clone() {
            self.resolve_pick(id, &mut rec, &q, &cancel).await?;
        }
        rec.headers = with_login(&settings, &rec.url, &rec.headers);
        rec.connections = settings.connections_for(&rec.url, rec.connections);
        if rec.kind == DownloadKind::Dash {
            return self.run_dash(id, rec, segs, audio_segs, progress, limiter, cancel, &settings).await;
        }
        self.refresh_source(id, &mut rec, &cancel).await?;

        // Fresh look at the server every time: links behind redirects often
        // expire, and the file may have changed since we paused.
        let client = self.shared.client();
        let p = tokio::select! {
            r = http::probe(&client, &rec.url, &rec.headers, &settings.user_agent) => r?,
            _ = cancel.cancelled() => return Err(Cancelled.into()),
        };
        if p.is_web_page() && rec.downloaded == 0 && segs.lock().unwrap().is_empty() {
            anyhow::bail!(
                "the address opens a web page, not a file (the link may have expired - use \"Refresh download address\")"
            );
        }
        {
            let mut table = segs.lock().unwrap();
            let changed = rec.total_size.is_some() && p.total_size != rec.total_size;
            if changed || !p.resumable {
                table.clear();
            }
        }
        // the server only took the request without the browser's cookies /
        // referrer: the download asks the same way
        if let Some(h) = &p.headers_used {
            let auth = rec.headers.auth.clone();
            rec.headers = h.clone();
            rec.headers.auth = auth;
        }
        rec.final_url = Some(p.final_url.clone());
        rec.total_size = p.total_size;
        rec.resumable = p.resumable;
        rec.kind = p.kind;
        rec.server_time = p.last_modified.or(rec.server_time);
        rec.connections = settings.connections_for(&p.final_url, rec.connections);
        // added without a name (batch, clipboard): use the server's real name
        // and the matching category folder before the first byte is written
        if rec.auto_name && segs.lock().unwrap().is_empty() && rec.downloaded == 0 && p.file_name != rec.file_name {
            let new_cat = settings.category_of(&p.file_name, &rec.url);
            let dir = if rec.save_dir == settings.dir_for(&rec.category) {
                settings.dir_for(&new_cat)
            } else {
                rec.save_dir.clone()
            };
            let _ = std::fs::create_dir_all(&dir);
            let name = free_name(&self.inner.lock().unwrap(), &dir, &p.file_name);
            rec.file_name = name;
            rec.save_dir = dir;
            rec.category = new_cat;
        }
        rec.auto_name = false;
        {
            let r = rec.clone();
            self.update(id, move |x| {
                x.final_url = r.final_url;
                x.total_size = r.total_size;
                x.resumable = r.resumable;
                x.kind = r.kind;
                x.file_name = r.file_name;
                x.save_dir = r.save_dir;
                x.category = r.category;
                x.auto_name = false;
                x.server_time = r.server_time;
                if x.status == Status::Connecting {
                    x.status = Status::Downloading;
                }
            });
        }
        if let Some(total) = rec.total_size {
            let have = segments::downloaded(&segs.lock().unwrap());
            system::check_room(&rec.work_dir(), total.saturating_sub(have), Some(total)).map_err(|m| anyhow!(m))?;
            if rec.work_dir() != rec.save_dir {
                // the finished file is copied over to the other disk
                system::check_room(&rec.save_dir, total, Some(total)).map_err(|m| anyhow!(m))?;
            }
        }

        let part = rec.part_path();
        match rec.kind {
            DownloadKind::Http => {
                let job = HttpJob {
                    url: rec.request_url().to_string(),
                    headers: rec.headers.clone(),
                    user_agent: settings.user_agent.clone(),
                    total_size: rec.total_size,
                    resumable: rec.resumable,
                    part_path: part.clone(),
                    connections: rec.connections,
                    min_split: settings.min_split(),
                    retries: settings.transport_retries(),
                    progress_base: 0,
                    max_request: http_download::max_request_for(rec.request_url()),
                    limiter: limiter.clone(),
                };
                http_download::run(self.shared.clone(), job, segs, progress, cancel.clone()).await?;
            }
            DownloadKind::Hls => {
                let assembled = part.exists()
                    && std::fs::metadata(&part).map(|m| m.len() > 0).unwrap_or(false)
                    && !rec.hls_temp_dir().exists();
                if !assembled {
                    let job = HlsJob {
                        url: rec.request_url().to_string(),
                        headers: rec.headers.clone(),
                        user_agent: settings.user_agent.clone(),
                        output: part.clone(),
                        temp_dir: rec.hls_temp_dir(),
                        connections: rec.connections,
                        retries: settings.transport_retries(),
                        limiter: limiter.clone(),
                    };
                    hls::run(self.shared.clone(), job, progress, cancel.clone()).await?;
                }
            }
            DownloadKind::Dash => unreachable!("handled by run_dash"),
            DownloadKind::Torrent => unreachable!("handled by run_torrent"),
        }
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        self.finish_file(id, &rec)?;
        if rec.kind == DownloadKind::Hls {
            let _ = std::fs::remove_dir_all(rec.hls_temp_dir());
        }
        Ok(())
    }

    /// A torrent download: the queue starts it like every other download;
    /// the work itself is done by the BitTorrent session (torrent.rs). This
    /// function keeps the torrent running, reads its stats and maps them to
    /// the usual progress / speed display until everything is downloaded.
    async fn run_torrent(self: &Arc<Self>, id: DownloadId, cancel: CancellationToken) -> anyhow::Result<()> {
        let (rec, progress) = {
            let inner = self.inner.lock().unwrap();
            let e = inner.entries.get(&id).ok_or_else(|| anyhow!("download was removed"))?;
            (e.rec.clone(), e.progress.clone())
        };
        let entry = rec.torrent.clone().ok_or_else(|| anyhow!("this download has no torrent data"))?;
        let settings = self.settings();
        let engine = self.torrents.clone();
        let limits = TorrentLimits { download_kb: settings.torrent_dl_limit_kb, upload_kb: settings.torrent_ul_limit_kb };
        let wanted = entry.total_size;
        system::check_room(&entry.work_dir, wanted.saturating_sub(rec.downloaded), Some(wanted))
            .map_err(|m| anyhow!(m))?;

        let handle = engine.add_paused(&entry.source, &entry.work_dir, entry.files.clone(), limits).await?;
        if handle.output_folder() != entry.work_dir {
            anyhow::bail!("torrent is already managed in a different output folder");
        }
        let session = engine.session(limits).await?;
        // the torrent may already be in the session (the "Add torrent"
        // window put it there to read its contents): its file selection is
        // whatever it had, so the record's own selection is applied for sure
        engine.update_files(&entry.info_hash, entry.files.clone()).await?;
        if handle.is_paused() {
            session.unpause(&handle).await.context("could not start the torrent")?;
        }
        self.update(id, |x| {
            if x.status == Status::Connecting {
                x.status = Status::Downloading;
            }
        });

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = session.pause(&handle).await;
                    progress.checking.store(false, Ordering::Relaxed);
                    return Err(Cancelled.into());
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
            let stats = handle.stats();
            if let Some(msg) = torrent::error_of(&stats) {
                anyhow::bail!("{msg}");
            }
            let checking = torrent::is_checking(&stats);
            progress.checking.store(checking, Ordering::Relaxed);
            let (selection, wanted) = {
                let inner = self.inner.lock().unwrap();
                let Some(t) = inner.entries.get(&id).and_then(|e| e.rec.torrent.as_ref()) else {
                    anyhow::bail!("download was removed");
                };
                (t.files.clone(), t.total_size)
            };
            let have = torrent::selected_have(&stats, &selection, wanted).min(wanted);
            progress.bytes.store(have, Ordering::Relaxed);
            if let Some(live) = &stats.live {
                progress.connections.store(live.snapshot.peer_stats.live, Ordering::Relaxed);
                progress.seen.store(live.snapshot.peer_stats.seen, Ordering::Relaxed);
                progress.up_bps.store(live.upload_speed.as_bytes(), Ordering::Relaxed);
            } else {
                progress.connections.store(0, Ordering::Relaxed);
                progress.up_bps.store(0, Ordering::Relaxed);
            }
            progress.uploaded.store(stats.uploaded_bytes, Ordering::Relaxed);
            if !checking && have >= wanted {
                break;
            }
        }
        // done: every chosen file is complete
        progress.checking.store(false, Ordering::Relaxed);
        progress.bytes.store(wanted, Ordering::Relaxed);
        if !settings.torrent_seed {
            // the user asked not to share: stop the torrent in the session
            let _ = session.pause(&handle).await;
        }
        let target = rec.target_path();
        if target.is_file() {
            system::mark_from_internet(&target, "", None);
            if settings.virus_scan {
                system::virus_scan(&settings.virus_program, &settings.virus_args, &target);
            }
        }
        Ok(())
    }

    /// A playlist video added as its page: ask yt-dlp for its links now and
    /// take the wanted quality.
    async fn resolve_pick(
        &self,
        id: DownloadId,
        rec: &mut DownloadRecord,
        quality: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<()> {
        let page = rec.source_page.clone().unwrap_or_else(|| rec.url.clone());
        let p2 = page.clone();
        let job = tokio::task::spawn_blocking(move || ytdlp::resolve(&p2, None));
        let info = tokio::select! {
            r = job => r??,
            _ = cancel.cancelled() => return Err(Cancelled.into()),
        };
        let opt = ytdlp::pick_option(&info.options, quality)
            .ok_or_else(|| anyhow!("no downloadable video was found on this page"))?;
        rec.url = opt.video_url.clone();
        rec.final_url = None;
        rec.audio_url = opt.audio_url.clone();
        rec.kind = if opt.audio_url.is_some() { DownloadKind::Dash } else { DownloadKind::Http };
        rec.source_page = Some(page.clone());
        rec.source_key = Some(opt.key.clone());
        ytdlp::apply_headers(&mut rec.headers, &opt.headers);
        // The video's own title (yt-dlp gives the title in the video's own
        // language here; the playlist page often shows translated ones),
        // keeping the "07 - " number of the playlist; the real container
        // decides the extension.
        let (stem, ext) = filename::split_ext(&rec.file_name);
        let stem = playlist_stem(stem, &info.title);
        if !ext.eq_ignore_ascii_case(&opt.ext) || stem != filename::split_ext(&rec.file_name).0 {
            let wanted = filename::sanitize(&format!("{stem}.{}", opt.ext));
            rec.file_name = free_name(&self.inner.lock().unwrap(), &rec.save_dir, &wanted);
        }
        rec.pick_quality = None;
        rec.category = self.settings.read().unwrap().category_of(&rec.file_name, &page);
        let r = rec.clone();
        self.update(id, move |x| {
            x.url = r.url;
            x.final_url = None;
            x.audio_url = r.audio_url;
            x.kind = r.kind;
            x.source_page = r.source_page;
            x.source_key = r.source_key;
            x.headers = r.headers;
            x.file_name = r.file_name;
            x.category = r.category;
            x.pick_quality = None;
        });
        Ok(())
    }

    /// YouTube links expire after a few hours. When this download came from a
    /// YouTube page and is being resumed (or waited a while), ask yt-dlp for
    /// fresh links of the same quality. Failure is not fatal: we try the old ones.
    async fn refresh_source(
        &self,
        id: DownloadId,
        rec: &mut DownloadRecord,
        cancel: &CancellationToken,
    ) -> anyhow::Result<()> {
        let (Some(page), Some(key)) = (rec.source_page.clone(), rec.source_key.clone()) else {
            return Ok(());
        };
        let started = !rec.segments.is_empty() || rec.downloaded > 0;
        let old = Utc::now().signed_duration_since(rec.added_at) > chrono::Duration::minutes(30);
        if !started && !old {
            return Ok(());
        }
        let job = tokio::task::spawn_blocking(move || ytdlp::resolve_key(&page, &key));
        let fresh = tokio::select! {
            r = job => r,
            _ = cancel.cancelled() => return Err(Cancelled.into()),
        };
        if let Ok(Ok(opt)) = fresh {
            rec.url = opt.video_url.clone();
            rec.final_url = None;
            rec.audio_url = opt.audio_url.clone();
            ytdlp::apply_headers(&mut rec.headers, &opt.headers);
            let r = rec.clone();
            self.update(id, move |x| {
                x.url = r.url;
                x.final_url = None;
                x.audio_url = r.audio_url;
                x.headers = r.headers;
            });
        }
        Ok(())
    }

    /// `.sgpart` -> real name (pick a new name if that one got taken meanwhile)
    fn finish_file(&self, id: DownloadId, rec: &DownloadRecord) -> anyhow::Result<()> {
        // name and folder may have changed while it was downloading
        let (save_dir, file_name) = {
            let inner = self.inner.lock().unwrap();
            inner
                .entries
                .get(&id)
                .map(|e| (e.rec.save_dir.clone(), e.rec.file_name.clone()))
                .unwrap_or_else(|| (rec.save_dir.clone(), rec.file_name.clone()))
        };
        let source = rec.part_path();
        let mut target = save_dir.join(&file_name);
        if !source.exists() {
            // already moved/finalized in a previous attempt
            if target.exists() {
                return Ok(());
            }
            anyhow::bail!("downloaded part is missing");
        }
        if target.exists() {
            let name = filename::unique_name(&save_dir, &file_name);
            target = save_dir.join(&name);
            self.update(id, move |x| x.file_name = name);
        }
        let _ = std::fs::create_dir_all(&save_dir);
        if std::fs::rename(&source, &target).is_err() {
            // temporary folder on another disk: copy to temp name, then atomically rename
            let tmp_name = format!(
                ".{}.batiie-move-{}-{}",
                target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("download"),
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            let tmp = target.with_file_name(tmp_name);
            if let Err(e) = std::fs::copy(&source, &tmp) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            if let Err(e) = std::fs::rename(&tmp, &target) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            let _ = std::fs::remove_file(&source);
        }
        let settings = self.settings();
        if settings.set_file_date {
            if let Some(t) = rec.server_time {
                system::set_file_time(&target, t);
            }
        }
        if settings.virus_scan {
            system::virus_scan(&settings.virus_program, &settings.virus_args, &target);
        }
        Ok(())
    }

    /// YouTube style download: video-only + audio-only streams, each with
    /// many connections, then merged by ffmpeg into one file.
    #[allow(clippy::too_many_arguments)]
    async fn run_dash(
        self: &Arc<Self>,
        id: DownloadId,
        mut rec: DownloadRecord,
        segs: SegTable,
        audio_segs: SegTable,
        progress: Arc<Progress>,
        limiter: Arc<SpeedLimiter>,
        cancel: CancellationToken,
        settings: &Settings,
    ) -> anyhow::Result<()> {
        let video_part = rec.video_part_path();
        let audio_part = rec.audio_part_path();
        let output = rec.part_path();
        let merged_done = output.exists()
            && std::fs::metadata(&output).map(|m| m.len() > 0).unwrap_or(false)
            && !video_part.exists()
            && !audio_part.exists();
        if merged_done {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            self.finish_file(id, &rec)?;
            return Ok(());
        }
        let audio_url = rec
            .audio_url
            .clone()
            .ok_or_else(|| anyhow!("this download has no audio stream"))?;
        let both_done = dash::parts_complete(&segs, &audio_segs, &video_part, &audio_part);

        if !both_done {
            // refresh before probing: YouTube links expire
            self.refresh_source(id, &mut rec, &cancel).await?;
        } else {
            self.update(id, |x| {
                if x.status == Status::Connecting {
                    x.status = Status::Downloading;
                }
            });
        }

        let audio_url = rec.audio_url.clone().unwrap_or(audio_url);
        let job = dash::DashJob {
            video_url: rec.url.clone(),
            audio_url,
            headers: rec.headers.clone(),
            user_agent: settings.user_agent.clone(),
            video_part,
            audio_part,
            output_part: rec.part_path(),
            final_name: rec.file_name.clone(),
            connections: rec.connections,
            min_split: settings.min_split(),
            retries: settings.transport_retries(),
            limiter,
            known_video_size: rec.video_size,
            known_total_size: rec.total_size,
            video_segs: segs,
            audio_segs,
        };

        let work_dir = rec.work_dir();
        dash::run(
            self.shared.clone(),
            job,
            progress,
            cancel.clone(),
            |probed| {
                if let Some(total) = probed.total_size {
                    let have = probed.already_downloaded;
                    // video + audio parts, then the merged file next to them
                    system::check_room(&work_dir, (total * 2).saturating_sub(have), Some(total))
                        .map_err(|m| anyhow!(m))?;
                }
                let p = probed.clone();
                self.update(id, move |x| {
                    x.final_url = Some(p.video_final_url);
                    x.total_size = p.total_size;
                    x.video_size = p.video_size;
                    x.resumable = p.resumable;
                    if x.status == Status::Connecting {
                        x.status = Status::Downloading;
                    }
                });
                Ok(())
            },
        )
        .await?;

        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        self.finish_file(id, &rec)?;
        let _ = std::fs::remove_file(rec.video_part_path());
        let _ = std::fs::remove_file(rec.audio_part_path());
        Ok(())
    }

    fn tick(self: &Arc<Self>) {
        let to_save = {
            let mut inner = self.inner.lock().unwrap();
            let now = Instant::now();
            let mut any_running = false;
            let mut fresh_bytes = 0u64;
            for e in inner.entries.values_mut() {
                let bytes = e.progress.bytes.load(Ordering::Relaxed);
                if e.task.is_some() && bytes > e.quota_prev {
                    fresh_bytes += bytes - e.quota_prev;
                }
                e.quota_prev = bytes;
                let m = &mut e.speed;
                if e.task.is_none() {
                    m.samples.clear();
                    m.value = 0.0;
                    continue;
                }
                any_running = true;
                // a restart/resume can make the counter jump back: start over
                if m.samples.back().map(|(_, b)| bytes < *b).unwrap_or(false) {
                    m.samples.clear();
                }
                m.samples.push_back((now, bytes));
                while m.samples.len() > 2 && now.duration_since(m.samples[0].0) > Duration::from_millis(2000) {
                    m.samples.pop_front();
                }
                if let (Some(first), Some(last)) = (m.samples.front(), m.samples.back()) {
                    let dt = last.0.duration_since(first.0).as_secs_f64();
                    if dt > 0.15 {
                        let rate = (last.1 - first.1) as f64 / dt;
                        // light smoothing on top of the 2 s window
                        m.value = if m.value == 0.0 { rate } else { m.value * 0.5 + rate * 0.5 };
                    }
                }
            }
            if now.duration_since(inner.last_missing_check) >= MISSING_CHECK_EVERY {
                inner.last_missing_check = now;
                if reconcile_missing_entries(&mut inner) {
                    inner.dirty = true;
                }
            }
            self.track_quota(&mut inner, now, fresh_bytes);
            let due = now.duration_since(inner.last_save) > Duration::from_secs(3);
            if due && (inner.dirty || any_running) {
                inner.dirty = false;
                inner.last_save = now;
                Some(collect_records(&inner))
            } else {
                None
            }
        };
        if let Some(records) = to_save {
            let _ = store::save_downloads(&self.data_dir.join("downloads.json"), &records);
        }
        self.pump();
        self.check_schedule();
        self.check_all_done();
    }

    /// Options > Connection > "Download no more than X MB every Y hours".
    fn track_quota(&self, inner: &mut Inner, now: Instant, fresh: u64) {
        let s = self.settings.read().unwrap();
        if !s.quota_on || s.quota_mb == 0 {
            inner.quota_log.clear();
            if inner.quota_blocked || !inner.quota_paused.is_empty() {
                // the limit was turned off: give back what it stopped
                inner.quota_blocked = false;
                release_quota_paused(inner);
                inner.dirty = true;
            }
            return;
        }
        let window = Duration::from_secs(s.quota_hours.max(1) as u64 * 3600);
        let limit = s.quota_mb * 1024 * 1024;
        drop(s);
        if fresh > 0 {
            match inner.quota_log.back_mut() {
                // one entry per minute is enough
                Some((t, b)) if now.duration_since(*t) < Duration::from_secs(60) => *b += fresh,
                _ => inner.quota_log.push_back((now, fresh)),
            }
        }
        while inner.quota_log.front().map(|(t, _)| now.duration_since(*t) > window).unwrap_or(false) {
            inner.quota_log.pop_front();
        }
        let used: u64 = inner.quota_log.iter().map(|(_, b)| *b).sum();
        if used >= limit && !inner.quota_blocked {
            inner.quota_blocked = true;
            let mut stopped = Vec::new();
            for e in inner.entries.values_mut() {
                if e.task.is_some() || e.rec.status == Status::Queued {
                    if let Some(t) = &e.task {
                        t.cancel();
                    }
                    e.rec.status = Status::Paused;
                    e.rec.error = Some("download limit reached (Options > Connection)".into());
                    stopped.push(e.rec.id);
                }
            }
            inner.quota_paused.extend(stopped);
            inner.events.push(Event::QuotaReached);
            inner.dirty = true;
        } else if used < limit && inner.quota_blocked {
            inner.quota_blocked = false;
            release_quota_paused(inner);
            inner.dirty = true;
        }
    }

    /// Bytes downloaded inside the current quota window (for Options).
    pub fn quota_used(&self) -> u64 {
        self.inner.lock().unwrap().quota_log.iter().map(|(_, b)| *b).sum()
    }

    /// Downloads > "When all downloads finish": fire once everything that was
    /// running or waiting is done (and there are no paused/quota-blocked/failed items).
    fn check_all_done(self: &Arc<Self>) {
        let action = {
            let mut inner = self.inner.lock().unwrap();
            if inner.when_all_done == AfterDone::Nothing {
                return;
            }
            let busy = inner.entries.values().any(|e| {
                e.task.is_some()
                    || matches!(
                        e.rec.status,
                        Status::Queued | Status::Connecting | Status::Downloading | Status::Assembling
                    )
            });
            if busy {
                inner.all_done_seen_active = true;
                return;
            }
            if !inner.all_done_seen_active {
                return;
            }
            let has_pending = inner.quota_blocked
                || !inner.quota_paused.is_empty()
                || inner.entries.values().any(|e| {
                    e.task.is_some() || !matches!(e.rec.status, Status::Completed)
                });
            if has_pending {
                return;
            }
            // Conservative: only act when there is at least one completed download.
            if inner.entries.is_empty() {
                return;
            }
            inner.all_done_seen_active = false;
            std::mem::take(&mut inner.when_all_done)
        };
        self.after_done(action);
    }

    /// Every queue's own schedule (start / stop times, days, once on a date),
    /// and its "when done" action once all its files are finished.
    fn check_schedule(self: &Arc<Self>) {
        let queues = self.settings.read().unwrap().queues.clone();
        let now = chrono::Local::now();
        let key = (now.ordinal(), now.hour(), now.minute());
        let day = now.weekday().num_days_from_monday() as usize;
        let today = now.format("%Y-%m-%d").to_string();
        let new_minute = {
            let mut inner = self.inner.lock().unwrap();
            if inner.sched_minute == Some(key) {
                false
            } else {
                inner.sched_minute = Some(key);
                true
            }
        };
        if new_minute {
            let hm = Some((now.hour(), now.minute()));
            for q in &queues {
                let sc = &q.schedule;
                let day_ok = if sc.once { sc.once_date.trim() == today } else { sc.days[day] };
                if sc.start_enabled && day_ok && parse_hhmm(&sc.start_time) == hm {
                    self.start_queue(q.id);
                }
                if sc.stop_enabled && parse_hhmm(&sc.stop_time) == hm {
                    self.stop_queue(q.id);
                }
            }
        }
        // queues that finished all their files
        let mut done = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            let armed: Vec<u64> = inner.queue_armed.iter().copied().collect();
            for q in armed {
                let has_pending = inner.quota_blocked
                    || inner.quota_paused.iter().any(|id| {
                        inner.entries.get(id).map(|e| e.rec.queue == Some(q)).unwrap_or(false)
                    })
                    || inner.entries.values().any(|e| {
                        e.rec.queue == Some(q)
                            && (e.task.is_some() || !matches!(e.rec.status, Status::Completed))
                    });
                let has_completed = inner
                    .entries
                    .values()
                    .any(|e| e.rec.queue == Some(q) && matches!(e.rec.status, Status::Completed));
                if !has_pending && has_completed {
                    inner.queue_armed.remove(&q);
                    inner.events.push(Event::QueueDone(q));
                    done.push(q);
                }
            }
        }
        for q in done {
            if let Some(def) = queues.iter().find(|d| d.id == q) {
                self.after_done(def.after_done);
            }
        }
    }

    /// Exit at once; shut down / sleep / hibernate go through the app's
    /// countdown window (it calls `system::power` when the time is up).
    fn after_done(&self, action: AfterDone) {
        match action {
            AfterDone::Nothing => {}
            AfterDone::Exit => self.inner.lock().unwrap().exit_requested = true,
            AfterDone::Sleep | AfterDone::Shutdown | AfterDone::Hibernate => {
                self.inner.lock().unwrap().power_request = Some(action);
            }
        }
    }
}

fn selected_torrent_size(files: &[usize], sizes: &[u64]) -> anyhow::Result<u64> {
    if files.is_empty() {
        anyhow::bail!("select at least one file to download");
    }
    if files.iter().any(|&i| i >= sizes.len()) {
        anyhow::bail!("selected torrent file is out of range");
    }
    if files.iter().enumerate().any(|(position, index)| files[..position].contains(index)) {
        anyhow::bail!("a torrent file was selected more than once");
    }
    Ok(files.iter().map(|&i| sizes[i]).sum())
}

#[cfg(test)]
mod torrent_selection_tests {
    use super::selected_torrent_size;

    #[test]
    fn selection_size_tracks_only_selected_files_and_rejects_invalid_selection() {
        let sizes = [17, 29, 43];
        assert_eq!(selected_torrent_size(&[0, 2], &sizes).unwrap(), 60);
        assert!(selected_torrent_size(&[], &sizes).is_err());
        assert!(selected_torrent_size(&[3], &sizes).is_err());
        assert!(selected_torrent_size(&[1, 1], &sizes).is_err());
    }
}

#[cfg(test)]
mod torrent_live_selection_tests {
    use super::*;

    #[tokio::test]
    async fn selection_updates_saved_totals_and_rejects_empty_out_of_range_and_duplicate() {
        let root = std::env::temp_dir().join(format!("batiie-manager-torrent-selection-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let download_dir = root.join("downloads");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(data_dir.join("settings.json"), serde_json::json!({
            "version": 2,
            "download_dir": download_dir,
        }).to_string()).unwrap();
        let source = root.join("source.torrent");
        std::fs::write(&source, b"fixture metainfo placeholder").unwrap();
        let mgr = Manager::new(Handle::current(), data_dir.clone()).unwrap();
        let request = TorrentRequest {
            source: TorrentSource::Torrent(source),
            meta: torrent::TorrentMeta {
                name: "fixture".into(),
                info_hash: "0123456789abcdef0123456789abcdef01234567".into(),
                total_size: 8,
                files: vec![
                    torrent::TorrentFileInfo { index: 0, path: "one.txt".into(), size: 5 },
                    torrent::TorrentFileInfo { index: 1, path: "two.txt".into(), size: 3 },
                ],
            },
            files: vec![0, 1],
            save_dir: download_dir,
            queue: None,
            description: None,
            start: false,
        };
        let id = mgr.add_torrent(request.clone()).unwrap();
        assert!(mgr.add_torrent(request).is_err());

        mgr.set_torrent_files(id, vec![1]).await.unwrap();
        let view = mgr.get(id).unwrap();
        assert_eq!(view.total_size, Some(3));
        assert_eq!(view.torrent.unwrap().files, vec![1]);
        assert!(mgr.set_torrent_files(id, Vec::new()).await.is_err());
        assert!(mgr.set_torrent_files(id, vec![2]).await.is_err());
        let view = mgr.get(id).unwrap();
        assert_eq!(view.total_size, Some(3));
        assert_eq!(view.torrent.unwrap().files, vec![1]);
        drop(mgr);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// The name a torrent shows in the list: the torrent's own, or the name of
/// its only file.
fn torrent_display_name(meta: &crate::torrent::TorrentMeta) -> String {
    if meta.files.len() > 1 {
        filename::sanitize(&meta.name)
    } else if let Some(f) = meta.files.first() {
        let base = f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path);
        filename::sanitize(base)
    } else {
        filename::sanitize(&meta.name)
    }
}

/// Put the downloads stopped by the quota back in the queue (those the user
/// did not pause or remove in the meantime).
fn release_quota_paused(inner: &mut Inner) {
    for id in std::mem::take(&mut inner.quota_paused) {
        if let Some(e) = inner.entries.get_mut(&id) {
            if e.rec.status == Status::Paused {
                e.rec.status = Status::Queued;
                e.rec.error = None;
            }
        }
    }
}

fn copy_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_path(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Delete every temporary file of a download. Returns false if something
/// could not be removed (still open), so the caller can retry.
fn remove_temp_files(rec: &DownloadRecord) -> bool {
    let mut ok = true;
    for p in rec.temp_paths() {
        if p.is_dir() {
            ok &= std::fs::remove_dir_all(&p).is_ok();
        } else if p.exists() {
            ok &= std::fs::remove_file(&p).is_ok();
        }
    }
    ok
}

fn make_view(e: &Entry) -> DownloadView {
    let bytes = e.progress.bytes.load(Ordering::Relaxed);
    let mut status = e.rec.status;
    if status == Status::Downloading && e.progress.assembling.load(Ordering::Relaxed) {
        status = Status::Assembling;
    }
    let downloaded = if status == Status::Completed {
        e.rec.total_size.unwrap_or(bytes.max(e.rec.downloaded))
    } else {
        bytes
    };
    let speed = if status.is_running() { e.speed.value } else { 0.0 };
    let eta_secs = match e.rec.total_size {
        Some(t) if speed > 1.0 => Some((t.saturating_sub(downloaded) as f64 / speed) as u64),
        _ => None,
    };
    let segments = if status == Status::Completed {
        Vec::new()
    } else {
        e.segs.lock().unwrap().iter().map(|s| (s.start, s.pos, s.end, s.active)).collect()
    };
    DownloadView {
        id: e.rec.id,
        url: e.rec.url.clone(),
        file_name: e.rec.file_name.clone(),
        save_path: e.rec.target_path(),
        category: e.rec.category.clone(),
        kind: e.rec.kind,
        status,
        error: e.rec.error.clone(),
        total_size: e.rec.total_size,
        downloaded,
        speed,
        eta_secs,
        active_connections: e.progress.connections.load(Ordering::Relaxed),
        resumable: e.rec.resumable,
        parts_total: e.progress.parts_total.load(Ordering::Relaxed),
        parts_done: e.progress.parts_done.load(Ordering::Relaxed),
        segments,
        queue: e.rec.queue,
        finished_at: e.rec.finished_at,
        description: e.rec.description.clone(),
        speed_limit_kb: e.rec.speed_limit_kb,
        on_complete: e.rec.on_complete,
        added_at: e.rec.added_at,
        last_try: e.rec.last_try,
        // the cookies (kilobytes, copied for every download 4 times a second) stay out of
        // the view: Manager::headers_of(id) has them for the few places that need them
        headers: RequestHeaders {
            referer: e.rec.headers.referer.clone(),
            cookies: None,
            user_agent: e.rec.headers.user_agent.clone(),
            extra: e.rec.headers.extra.clone(),
            auth: e.rec.headers.auth.clone(),
        },
        parent_page: e.rec.source_page.clone().or_else(|| e.rec.headers.referer.clone()),
        torrent: e.rec.torrent.clone(),
        uploaded: e.progress.uploaded.load(Ordering::Relaxed),
        up_speed: e.progress.up_bps.load(Ordering::Relaxed) as f64,
        peers: e.progress.peers.load(Ordering::Relaxed),
        seen: e.progress.seen.load(Ordering::Relaxed),
        checking: e.progress.checking.load(Ordering::Relaxed),
        queue_pos: e.rec.queue_pos,
    }
}

/// Editable fields of the File Properties window.
#[derive(Debug, Clone, Default)]
pub struct DetailsEdit {
    pub url: Option<String>,
    pub referer: Option<String>,
    pub description: Option<String>,
    pub auth: Option<(String, String)>,
}

/// The download's headers plus a saved site login, if it has none of its own.
fn with_login(s: &Settings, url: &str, h: &RequestHeaders) -> RequestHeaders {
    let mut h = h.clone();
    if h.auth.is_none() {
        h.auth = s.login_for(url);
    }
    h
}

const MISSING_CHECK_EVERY: Duration = Duration::from_secs(5);

fn reconcile_missing_status(rec: &mut DownloadRecord) -> bool {
    match rec.status {
        Status::Completed if !rec.target_path().exists() => {
            rec.status = Status::Missing;
            true
        }
        Status::Missing if rec.target_path().exists() => {
            rec.status = Status::Completed;
            true
        }
        _ => false,
    }
}

fn reconcile_missing_entries(inner: &mut Inner) -> bool {
    let mut changed = false;
    for e in inner.entries.values_mut() {
        if e.task.is_some() || e.rec.status.is_running() {
            continue;
        }
        if !matches!(e.rec.status, Status::Completed | Status::Missing) {
            continue;
        }
        if reconcile_missing_status(&mut e.rec) {
            changed = true;
        }
    }
    changed
}

fn collect_records(inner: &Inner) -> Vec<DownloadRecord> {
    inner
        .entries
        .values()
        .map(|e| {
            let mut r = e.rec.clone();
            if r.status != Status::Completed {
                r.segments = e.segs.lock().unwrap().clone();
                r.audio_segments = e.audio_segs.lock().unwrap().clone();
                r.downloaded = e.progress.bytes.load(Ordering::Relaxed);
                r.parts_total = e.progress.parts_total.load(Ordering::Relaxed);
                r.parts_done = e.progress.parts_done.load(Ordering::Relaxed);
            }
            r
        })
        .collect()
}

/// The file name of a playlist video: its own `title`, after the "07 - "
/// number the playlist gave it (when it has one).
fn playlist_stem(current: &str, title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return current.to_string();
    }
    let digits = current.chars().take_while(|c| c.is_ascii_digit()).count();
    let number = if digits > 0 && current[digits..].starts_with(" - ") { &current[..digits + 3] } else { "" };
    format!("{number}{title}")
}

/// A name that is free on disk and not used by another unfinished download.
fn free_name(inner: &Inner, dir: &Path, wanted: &str) -> String {
    let used = |n: &str| {
        inner
            .entries
            .values()
            .any(|e| e.rec.status != Status::Completed && e.rec.save_dir == dir && e.rec.file_name == n)
    };
    let first = filename::unique_name(dir, wanted);
    if !used(&first) {
        return first;
    }
    let (stem, ext) = filename::split_ext(wanted);
    for i in 1..10_000 {
        let candidate = if ext.is_empty() {
            format!("{stem} ({i})")
        } else {
            format!("{stem} ({i}).{ext}")
        };
        if !used(&candidate) && filename::unique_name(dir, &candidate) == candidate {
            return candidate;
        }
    }
    first
}

#[cfg(test)]
mod name_tests {
    use super::playlist_stem;

    #[test]
    fn playlist_videos_get_their_own_title() {
        // the playlist page showed a translated title; the video's own one wins
        assert_eq!(playlist_stem("07 - How to cook rice", "طريقة عمل الأرز"), "07 - طريقة عمل الأرز");
        assert_eq!(playlist_stem("How to cook rice", "طريقة عمل الأرز"), "طريقة عمل الأرز");
        assert_eq!(playlist_stem("2024 plans", "Plans"), "Plans");
        assert_eq!(playlist_stem("07 - Old", "  "), "07 - Old");
    }
}


#[cfg(test)]
mod rename_tests {
    #[test]
    fn data_folder_is_carried_over() {
        let base = std::env::temp_dir().join(format!("batiie-carry-{}", std::process::id()));
        let (old, new) = (base.join("old"), base.join("new").join("data"));
        std::fs::create_dir_all(old.join("sub")).unwrap();
        std::fs::write(old.join("settings.json"), "{}").unwrap();
        std::fs::write(old.join("sub").join("x.txt"), "x").unwrap();
        super::carry_over(&old, &new);
        assert!(new.join("settings.json").exists());
        assert!(new.join("sub").join("x.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}


