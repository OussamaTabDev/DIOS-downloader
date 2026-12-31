//! Torrents: the "Add torrent" window (a .torrent file or a magnet link, with the list
//! of files to choose from) and the torrent's own live window.
use super::actions::{closing, done, flag, get, is_info_hash, modal, reveal_in_folder, Params};
use super::page::state_of;
use super::ui::*;
use super::Shared;
use crate::i18n::{t, tf};
use crate::state::App;
use axum::body::Bytes;
use axum::extract::{Form, Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get as route_get, post};
use axum::Router;
use batiie_engine::model::TorrentRequest;
use batiie_engine::torrent::{TorrentLimits, TorrentMeta};
use batiie_engine::{fmt_duration, fmt_size, DownloadId, DownloadView, Status, TorrentSource};
use maud::{html, Markup};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub fn routes(r: Router<Shared>) -> Router<Shared> {
    r.route("/dlg/torrent", route_get(add_dialog))
        .route("/dlg/torrent/resolve", post(resolve))
        .route("/dlg/torrent/info", post(info_poll))
        .route("/dlg/torrent/summary", post(summary))
        .route("/dlg/torrent/paste", post(paste_magnet))
        .route("/dlg/torrent/ok", post(confirm))
        .route("/dlg/torrent/cancel", post(cancel))
        .route("/dlg/torrent/{id}/{op}", post(float_op))
        .route("/upload/torrent", post(upload))
}

/// A torrent whose contents were read and that waits in the window for Start / Later.
#[derive(Clone)]
pub struct PendingTorrent {
    pub source: TorrentSource,
    pub meta: TorrentMeta,
}

type Answer = Option<(u64, TorrentSource, Result<TorrentMeta, String>)>;

#[derive(Default)]
pub struct TorrentHub {
    preset: Option<TorrentSource>,
    pending: Option<PendingTorrent>,
    seq: u64,
    source_revision: u64,
    resolving: bool,
    error: Option<String>,
    answer: Arc<Mutex<Answer>>,
}

fn hub() -> std::sync::MutexGuard<'static, TorrentHub> {
    static HUB: std::sync::OnceLock<std::sync::Mutex<TorrentHub>> = std::sync::OnceLock::new();
    HUB.get_or_init(|| std::sync::Mutex::new(TorrentHub::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Open "Add torrent". `preset` comes from a .torrent opened with the app, a magnet link
/// (menu, browser, command line) or the clipboard.
pub fn open_add(app: &App, preset: Option<TorrentSource>) {
    hub().preset = preset;
    app.open("/dlg/torrent");
}

/// A dropped .torrent file (the page sends its bytes): it is kept in the data folder.
async fn upload(State(_app): State<Shared>, headers: HeaderMap, body: Bytes) -> Response {
    if body.is_empty() || body.len() > 20_000_000 {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    }
    let name = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .map(|v| url::form_urlencoded::parse(format!("n={v}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default())
        .unwrap_or_default();
    let name = batiie_engine::filename::sanitize(&name);
    let name = if name.to_ascii_lowercase().ends_with(".torrent") { name } else { "dropped.torrent".to_string() };
    let dir = batiie_engine::default_data_dir().join("dropped");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(name);
    if std::fs::write(&path, &body).is_err() {
        return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    hub().preset = Some(TorrentSource::Torrent(path));
    axum::http::StatusCode::NO_CONTENT.into_response()
}

fn parse_source(p: &std::collections::HashMap<String, String>, require_existing_file: bool) -> Option<TorrentSource> {
    match get(p, "mode").as_str() {
        "1" => {
            let m = get(p, "magnet");
            if m.len() <= 4096
                && !m.contains(char::is_whitespace)
                && m.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("magnet:"))
                && url::Url::parse(&m).is_ok()
            {
                Some(TorrentSource::Magnet(m))
            } else if is_info_hash(&m) {
                Some(TorrentSource::Magnet(format!("magnet:?xt=urn:btih:{m}")))
            } else {
                None
            }
        }
        _ => {
            let path = PathBuf::from(get(p, "torrent_path"));
            if path.as_os_str().is_empty() {
                return None;
            }
            if require_existing_file && !path.is_file() {
                return None;
            }
            Some(TorrentSource::Torrent(path))
        }
    }
}

fn source_of(p: &std::collections::HashMap<String, String>) -> Option<TorrentSource> {
    parse_source(p, true)
}

fn source_identity(p: &std::collections::HashMap<String, String>) -> Option<TorrentSource> {
    parse_source(p, false)
}

/// Invalidate an in-flight lookup. Preview only reads metadata; it never manages a
/// torrent or writes payload files before the person chooses Start / Later.
fn drop_pending() {
    let mut h = hub();
    h.seq = h.seq.wrapping_add(1);
    h.resolving = false;
    h.error = None;
    h.pending = None;
    h.answer.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// Read torrent metadata in the background without creating payload files.
fn start_resolve(app: &App, source: TorrentSource) {
    drop_pending();
    let (seq, answer) = {
        let mut h = hub();
        h.seq = h.seq.wrapping_add(1);
        h.resolving = true;
        (h.seq, h.answer.clone())
    };
    let engine = app.mgr.torrent_engine();
    let settings = app.mgr.settings();
    let limits = TorrentLimits { download_kb: settings.torrent_dl_limit_kb, upload_kb: settings.torrent_ul_limit_kb };
    app.rt.spawn(async move {
        let result = engine.resolve_metadata(&source, limits).await.map_err(|e| format!("{e:#}"));
        let mut answer = answer.lock().unwrap_or_else(|e| e.into_inner());
        if answer.as_ref().map_or(true, |(current, _, _)| *current < seq) {
            *answer = Some((seq, source, result));
        }
    });
}

/// Take the answer of the check, if it is the newest one.
fn take_answer() {
    let mut h = hub();
    let taken = h.answer.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some((seq, source, result)) = taken else { return };
    if seq != h.seq {
        return;
    }
    h.resolving = false;
    match result {
        Ok(meta) => {
            h.error = None;
            h.pending = Some(PendingTorrent { source, meta });
        }
        Err(e) => {
            h.error = Some(e);
            h.pending = None;
        }
    }
}

fn files_markup(meta: &TorrentMeta) -> Markup {
    html! {
        div id="tor-files" {
            div class="row-flex" style="margin-bottom:6px" {
                button type="button" class="btn sm" data-checkall="#tor-files input[name=file]" data-state="1" { (icon("check")) (t("Select all")) }
                span id="tor-sum" class="muted" { (tf("{} of {} files  ·  {} of {}", &[&meta.files.len(), &meta.files.len(), &fmt_size(meta.total_size), &fmt_size(meta.total_size)])) }
            }
            div class="tbl tor-file-list" style="--tcols:30px minmax(140px,1fr) 92px;max-height:clamp(150px,30vh,270px)" hx-post="/dlg/torrent/summary" hx-trigger="change" hx-include="#tor-files input[name=file]" hx-target="#tor-sum" hx-swap="innerHTML" {
                @for f in &meta.files {
                    label class="tr pick" {
                        input type="checkbox" name="file" value=(f.index) checked;
                        span class="ell" title=(f.path) { (f.path) }
                        span class="td-r" { (fmt_size(f.size)) }
                    }
                }
            }
        }
    }
}

fn info_panel(oob: bool) -> Markup {
    let h = hub();
    let (resolving, error, pending) = (h.resolving, h.error.clone(), h.pending.clone());
    let state = if resolving { "loading" } else if pending.is_some() { "ready" } else if error.is_some() { "error" } else { "empty" };
    drop(h);
    html! {
        div id="tor-info" data-state=(state) aria-busy=[resolving.then_some("true")] class={"addinfo tor-info" @if pending.is_some() { " ready" } @if error.is_some() { " failed" }} hx-swap-oob=[oob.then_some("true")]
            hx-post=[resolving.then_some("/dlg/torrent/info")] hx-trigger=[resolving.then_some("every 500ms")] hx-swap="none" {
            @if resolving { div class="ai-top" { span class="spin" {} span { (t("Fetching the torrent info…")) } } }
            @else if let Some(e) = error { div class="err-t sel-text" { (e) } }
            @else if let Some(p) = &pending {
                div class="ai-top" {
                    span class="ai-icon k-torrent" { (icon("torrent")) }
                    div class="ai-txt sel-text" { b { (p.meta.name) } }
                    div class="ai-size" { (fmt_size(p.meta.total_size)) }
                }
                div class="muted" { (tf("{} files  \u{b7}  {}", &[&p.meta.files.len(), &fmt_size(p.meta.total_size)])) }
            } @else { span class="muted" { (t("Choose a torrent file, or paste a magnet link.")) } }
        }
    }
}

async fn add_dialog(State(app): State<Shared>) -> Response {
    let s = app.mgr.settings();
    hub().source_revision = 0;
    let preset = hub().preset.take();
    let (mode, magnet, tpath, initial_source) = match &preset {
        Some(TorrentSource::Magnet(m)) => ("1", m.clone(), String::new(), preset.clone()),
        Some(TorrentSource::Torrent(p)) => ("0", String::new(), p.display().to_string(), preset.clone()),
        None => {
            let clipboard = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).unwrap_or_default();
            let clipboard = clipboard.trim().to_string();
            if clipboard.starts_with("magnet:") {
                ("1", clipboard.clone(), String::new(), Some(TorrentSource::Magnet(clipboard)))
            } else {
                ("0", String::new(), String::new(), None)
            }
        }
    };
    drop_pending();
    if let Some(source) = initial_source {
        start_resolve(&app, source);
    }
    let queues: Vec<(String, String)> = s.queues.iter().map(|q| (q.id.to_string(), q.name.clone())).collect();
    let panel = info_panel(false);
    modal(dialog(
        "d-torrent",
        &t("Add torrent"),
        "wide",
        Some("/dlg/torrent/cancel"),
        html! {
                    form id="tor-form" hx-post="/dlg/torrent/ok" hx-swap="none" {
                input type="hidden" id="tor-source-rev" name="source_rev" value="0";
                div class="dlg-body modes tor-body" {
                    section class="grp tor-source" {
                        
                        div class="tor-source-tabs seg" {
                            label class="chk tor-choice" { input type="radio" name="mode" value="0" checked[mode == "0"] hx-post="/dlg/torrent/resolve" hx-trigger="change" hx-include="#tor-form" hx-target="#tor-info" hx-swap="outerHTML"; span class="box" { (icon("check")) } span class="chk-l" { (t("Torrent file")) } }
                            label class="chk tor-choice" { input type="radio" name="mode" value="1" checked[mode == "1"] hx-post="/dlg/torrent/resolve" hx-trigger="change" hx-include="#tor-form" hx-target="#tor-info" hx-swap="outerHTML"; span class="box" { (icon("check")) } span class="chk-l" { (t("Magnet link")) } }
                        }
                    }
                    div data-mode="0" class="col" {
                        div class="pathbox" id="p-torrent_path" {
                            input class="in" type="text" name="torrent_path" value=(tpath) placeholder=(t("Choose a torrent file")) title=(tpath) autocomplete="off" spellcheck="false"
                                hx-post="/dlg/torrent/resolve" hx-trigger="change" hx-include="#tor-form" hx-target="#tor-info" hx-swap="outerHTML";
                            button type="button" class="btn" hx-post="/pick/torrent" hx-include="#p-torrent_path input" hx-target="#p-torrent_path input" hx-swap="outerHTML" hx-vals=r#"{"name":"torrent_path"}"# { (icon("folder")) (t("Browse…")) }
                        }
                    }
                    div data-mode="1" class="col" {
                        div class="pathbox" {
                            input class="in" id="tor-magnet" type="text" name="magnet" value=(magnet) placeholder="magnet:?xt=urn:btih:…" autocomplete="off" spellcheck="false"
                                hx-post="/dlg/torrent/resolve" hx-trigger="input changed delay:450ms, change" hx-include="#tor-form" hx-target="#tor-info" hx-swap="outerHTML";
                            button type="button" class="btn" hx-post="/dlg/torrent/paste" hx-target="#tor-magnet" hx-swap="outerHTML" { (icon("copy")) (t("Paste")) }
                        }
                    }
                    (panel)
                    div id="tor-list" class="tor-files" {}
                    section class="grp tor-destination" {
                        legend { (t("Save To")) }
                        div class="pathbox" id="tor-save-path" {
                            input class="in" type="text" name="folder" value=(s.download_dir.display().to_string()) title=(s.download_dir.display().to_string()) autocomplete="off" spellcheck="false";
                            button type="button" class="btn" hx-post="/pick/folder" hx-include="#tor-save-path input" hx-target="#tor-save-path input" hx-swap="outerHTML" hx-vals=r#"{"name":"folder","__title":"__value__"}"# { (icon("folder")) (t("Browse…")) }
                        }
                    }
                    section class="grp tor-optional" {
                        
                        div class="row-flex" {
                            (field(&t("Queue"), select("queue", &queues, &queues.first().map(|q| q.0.clone()).unwrap_or_default())))
                            (field(&t("Description"), html! { input class="in" type="text" name="description" placeholder=(t("optional note")) autocomplete="off"; }))
                        }
                    }
                    div id="tor-msg" class="tor-msg" {}
                }
                (footer(html! {
                    span class="sp" {}
                    button type="submit" name="act" value="later" class="btn" disabled { (t("Download Later")) }
                    button type="submit" name="act" value="start" class="btn primary" disabled { (t("Start Download")) }
                    (btn_close(&t("Cancel")))
                }))
            }
        },
    ))
}

async fn paste_magnet() -> Markup {
    let mut value = String::new();
    if let Some(text) = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()) {
        let text = text.trim().to_string();
        if text.starts_with("magnet:") || is_info_hash(&text) {
            value = text;
        }
    }
    html! { input class="in" id="tor-magnet" type="text" name="magnet" value=(value) placeholder="magnet:?xt=urn:btih:…" autocomplete="off" spellcheck="false"
        hx-post="/dlg/torrent/resolve" hx-trigger="load, input changed delay:450ms, change" hx-include="#tor-form" hx-target="#tor-info" hx-swap="outerHTML"; }
}

async fn resolve(State(app): State<Shared>, Form(p): Params) -> Response {
    let revision = get(&p, "source_rev").parse::<u64>().unwrap_or(0);
    {
        let mut h = hub();
        if revision < h.source_revision {
            return done(&app);
        }
        h.source_revision = revision;
    }
    match source_of(&p) {
        Some(source) => start_resolve(&app, source),
        None => {
            let mode = get(&p, "mode");
            let supplied = if mode == "1" { !get(&p, "magnet").is_empty() } else { !get(&p, "torrent_path").is_empty() };
            drop_pending();
            if supplied {
                let message = if mode == "1" {
                    t("Enter a valid magnet link or info hash.")
                } else {
                    t("Choose a valid .torrent file.")
                };
                hub().error = Some(message);
            }
        }
    }
    // the panel is an out-of-band swap, so the visible one is replaced by id
    let body = html! { (info_panel(true)) div id="tor-list" hx-swap-oob="true" {} };
    let mut r = body.into_response();
    r.headers_mut().insert("hx-reswap", "none".parse().unwrap());
    r
}

/// Polled while the check runs.
async fn info_poll(State(app): State<Shared>) -> Response {
    let before = hub().resolving;
    take_answer();
    let (now, meta) = {
        let h = hub();
        (h.resolving, h.pending.as_ref().map(|p| p.meta.clone()))
    };
    if before && now {
        return done(&app);
    }
    let list = match &meta {
        Some(m) => html! { div id="tor-list" hx-swap-oob="true" { (files_markup(m)) } },
        None => html! { div id="tor-list" hx-swap-oob="true" {} },
    };
    html! { (info_panel(true)) (list) }.into_response()
}

/// Return the selected-file count and size while the source is being previewed.
async fn summary(State(_app): State<Shared>, body: Bytes) -> Response {
    let mut ticked: Vec<usize> = url::form_urlencoded::parse(&body).filter(|(k, _)| k == "file").filter_map(|(_, v)| v.parse().ok()).collect();
    let Some(p) = hub().pending.clone() else {
        return maud::PreEscaped(html! { (t("No torrent selected")) }.into_string()).into_response();
    };
    ticked.sort_unstable();
    ticked.dedup();
    let selected = p.meta.size_of(&ticked);
    let text = tf("{} of {} files  ·  {} of {}", &[&ticked.len(), &p.meta.files.len(), &fmt_size(selected), &fmt_size(p.meta.total_size)]);
    maud::PreEscaped(html! { (text) }.into_string()).into_response()
}

async fn cancel(State(app): State<Shared>) -> Response {
    drop_pending();
    done(&app)
}

/// "Start Download" / "Download Later": the torrent becomes a list entry.
async fn confirm(State(app): State<Shared>, body: Bytes) -> Response {
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(&body).into_owned().collect();
    let p: std::collections::HashMap<String, String> = pairs.iter().cloned().collect();
    let start = get(&p, "act") != "later";
    let msg = |m: String| html! { div id="tor-msg" hx-swap-oob="true" { (msg_err(&m)) } }.into_response();
    take_answer();
    let Some(pend) = hub().pending.clone() else {
        return msg(t("Choose a torrent file, or paste a magnet link."));
    };
    if source_identity(&p).as_ref() != Some(&pend.source) {
        drop_pending();
        return msg(t("Choose a torrent file, or paste a magnet link."));
    }
    let folder = PathBuf::from(get(&p, "folder"));
    if folder.as_os_str().is_empty() {
        return msg(t("Choose a folder to save the torrent into."));
    }
    let mut files: Vec<usize> = pairs.iter().filter(|(k, _)| k == "file").filter_map(|(_, v)| v.parse().ok()).collect();
    files.sort_unstable();
    files.dedup();
    if files.is_empty() {
        return msg(t("Tick at least one file."));
    }
    if files.iter().any(|index| *index >= pend.meta.files.len()) {
        return msg(t("The torrent file selection is invalid."));
    }
    // An empty selection means every file to the engine.
    if files.len() == pend.meta.files.len() {
        files = (0..pend.meta.files.len()).collect();
    }
    let s = app.mgr.settings();
    let description = get(&p, "description");
    let queue = get(&p, "queue").parse::<u64>().ok().filter(|q| s.queue(*q).is_some());
    let req = TorrentRequest {
        source: pend.source.clone(),
        meta: pend.meta.clone(),
        files,
        save_dir: folder,
        queue: if start { None } else { queue },
        description: (!description.is_empty()).then_some(description),
        start,
    };
    match app.mgr.add_torrent(req) {
        Ok(id) => {
            // the torrent stays in the session; only the window's copy goes
            hub().pending = None;
            if start {
                app.mgr.start(id);
                super::progress::open(&app, id);
            }
            closing(&app, "d-torrent")
        }
        Err(e) => msg(format!("{e:#}")),
    }
}

// ---------------------------------------------------------------- the torrent's own window

/// The live part of a torrent's window: numbers, bar and the file list.
pub fn float_inner(app: &App, v: &DownloadView) -> Markup {
    let pct = v.progress();
    let st = state_of(v.status);
    let status = if v.checking {
        t("Checking existing files…")
    } else {
        match v.status {
            Status::Downloading => t("Downloading from peers…"),
            Status::Assembling => t("Joining the parts…"),
            Status::Failed => t("Error"),
            other => t(other.label()),
        }
    };
    let rate = |s: f64| if s > 0.0 { format!("{}/s", fmt_size(s as u64)) } else { "—".to_string() };
    let average = {
        let history = app.speed_hist.lock().unwrap_or_else(|e| e.into_inner());
        history.get(&v.id).and_then(|hist| super::progress::average_speed(hist.iter().copied()))
    }
    .map(rate)
    .unwrap_or_else(|| "—".to_string());
    let have = app.mgr.torrent_have(v.id);
    let id = v.id;
    let running = v.status.is_running() || v.status == Status::Queued;
    html! {
        div class="pw-hero" {
            (super::progress::ring(pct as f64, st))
            div class="pg-name" {
                div class="big-name" title=(v.file_name) { (v.file_name) }
                div class="muted ell sel-text" title=(v.url) { (v.url) }
                div class="pw-line" {
                    span class={"pw-pill s" (st)} { (status) }
                    span class="pw-done" { (fmt_size(v.downloaded)) " / " (fmt_size(v.torrent.as_ref().map(|t| t.total_size).unwrap_or(0))) }
                }
            }
            button type="button" class="btn icon" title=(t("Copy address")) aria-label=(t("Copy address")) data-copy=(v.url) { (icon("copy")) }
        }
        div class={"bar bigbar s" (st)} { i style=(format!("width:{:.2}%", pct * 100.0)) {} }
        dl class="pw-metrics four" {
            div { dt { (t("Transfer rate")) } dd { (rate(v.speed)) } }
            div { dt { (t("Upload rate")) } dd { (rate(v.up_speed)) } }
            div { dt { (t("Time left")) } dd { (v.eta_secs.map(fmt_duration).unwrap_or_else(|| "—".into())) } }
            div { dt { (t("Uploaded")) } dd { (fmt_size(v.uploaded)) } }
        }
        dl class="stats tight" {
            dt { (t("Average speed")) } dd { (average) }
            dt { (t("Peers")) } dd { (tf("{} connected  ·  {} seen", &[&v.peers, &v.seen])) }
            dt { (t("Saved as")) } dd class="sel-text" title=(v.save_path.display()) { (v.save_path.display()) }
        }
        @if let Some(e) = &v.error { @if v.status == Status::Failed { (msg_err(e)) } }
        @if let Some(tor) = &v.torrent {
            @let count = if tor.files.is_empty() { tor.file_list.len() } else { tor.files.len() };
            @let got: u64 = if tor.files.is_empty() { v.downloaded.min(tor.total_size) } else { tor.files.iter().filter_map(|&fi| have.get(fi).copied()).sum::<u64>().min(tor.total_size) };
            @let total_size: u64 = tor.file_list.iter().map(|file| file.size).sum();
            div class="row-flex tor-file-actions" {
                button type="button" class="btn sm" hx-post=(format!("/dlg/torrent/{id}/all")) hx-vals=r#"{"on":1}"# hx-swap="none" { (icon("check")) (t("Select all")) }
                span class="muted" { (tf("{} of {} files  ·  {} downloaded of {}", &[&count, &tor.file_list.len(), &fmt_size(got), &fmt_size(total_size)])) }
            }
            div class="tbl tfiles" {
                @for (i, f) in tor.file_list.iter().enumerate() {
                    @let on = tor.files.is_empty() || tor.files.contains(&i);
                    @let fp = if f.size > 0 { have.get(i).copied().unwrap_or(0) as f64 / f.size as f64 } else { 1.0 };
                    div class="tr" {
                        label class="chk" { input type="checkbox" checked[on] hx-post=(format!("/dlg/torrent/{id}/file")) hx-vals=(format!(r#"{{"index":{i}}}"#)) hx-swap="none" hx-trigger="change"; span class="box" { (icon("check")) } }
                        span class="ell" title=(f.path) { (f.path) }
                        span class="td-r" { (fmt_size(f.size)) }
                        div class="bar sm s1" { i style=(format!("width:{:.1}%", fp.clamp(0.0, 1.0) * 100.0)) {} }
                    }
                }
            }
        }
        div class="pg-btns" {
            @if running {
                button type="button" class="btn" hx-post=(format!("/dlg/torrent/{id}/pause")) hx-swap="none" { (icon("pause")) (t("Pause")) }
            } @else if v.status != Status::Completed {
                button type="button" class="btn primary" hx-post=(format!("/dlg/torrent/{id}/resume")) hx-swap="none" { (icon("play")) (t("Resume")) }
            }
            button type="button" class="btn" hx-post=(format!("/dlg/torrent/{id}/folder")) hx-swap="none" { (icon("folder")) (t("Open folder")) }
            span class="sp" {}
            @if v.status != Status::Completed {
                button type="button" class="btn danger" hx-post=(format!("/w/progress/{id}/cancel")) hx-swap="none" title=(t("Stop")) { (icon("stop")) (t("Stop")) }
            } @else {
                button type="button" class="btn" hx-post=(format!("/w/progress/{id}/cancel")) hx-swap="none" title=(t("Close")) { (t("Close")) }
            }
        }
    }
}

async fn float_op(State(app): State<Shared>, Path((id, op)): Path<(DownloadId, String)>, Form(p): Params) -> Response {
    match op.as_str() {
        "pause" => app.mgr.pause(id),
        "resume" => app.mgr.start(id),
        "hide" => super::progress::close_window(&app, id),
        "folder" => {
            if let Some(v) = app.mgr.get(id) {
                reveal_in_folder(&v);
            }
        }
        // Preserve at least one selected file. The manager validates every update too.
        "file" => {
            let Some(tor) = app.mgr.get(id).and_then(|view| view.torrent) else {
                app.alert(t("This download is no longer available."));
                return done(&app);
            };
            let index = get(&p, "index").parse::<usize>().unwrap_or(usize::MAX);
            let mut files = if tor.files.is_empty() { (0..tor.file_list.len()).collect() } else { tor.files.clone() };
            if index >= tor.file_list.len() {
                app.alert(t("The torrent file selection is invalid."));
                return done(&app);
            }
            if files.contains(&index) {
                if files.len() == 1 {
                    app.alert(t("Tick at least one file."));
                    return done(&app);
                }
                files.retain(|&file| file != index);
            } else {
                files.push(index);
            }
            if let Err(error) = app.mgr.set_torrent_files(id, files).await {
                app.alert(error.to_string());
            }
        }
        "all" => {
            if !flag(&p, "on") {
                app.alert(t("Tick at least one file."));
                return done(&app);
            }
            let count = app.mgr.get(id).and_then(|view| view.torrent).map(|torrent| torrent.file_list.len()).unwrap_or(0);
            let files: Vec<usize> = (0..count).collect();
            if let Err(error) = app.mgr.set_torrent_files(id, files).await {
                app.alert(error.to_string());
            }
        }
        _ => return axum::http::StatusCode::NOT_FOUND.into_response(),
    }
    done(&app)
}
