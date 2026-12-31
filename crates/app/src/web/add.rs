//! "Download File Info": the window that opens for a new address. It checks the
//! address in the background, fills in the name and folder, and (like the original)
//! can already start downloading while the window is open.
use super::actions::{closing, flag, get, modal, Params};
use super::ui::*;
use super::Shared;
use crate::i18n::{t, tf};
use crate::state::App;
use axum::extract::{Form, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get as route_get, post};
use axum::Router;
use batiie_engine::filename;
use batiie_engine::{fmt_size, DownloadId, DownloadKind, NewDownload, ProbeResult, RequestHeaders, Status};
use maud::{html, Markup};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub fn routes(r: Router<Shared>) -> Router<Shared> {
    r.route("/dlg/add", route_get(open_dialog))
        .route("/dlg/add/check", post(check_url))
        .route("/dlg/add/info", post(info_poll))
        .route("/dlg/add/category", post(category))
        .route("/dlg/add/yt", post(yt_pick))
        .route("/dlg/add/ok", post(ok))
        .route("/dlg/add/browser", post(use_browser))
        .route("/dlg/add/cancel", post(cancel))
        .route("/dlg/dup", route_get(dup_dialog))
        .route("/dlg/dup/ok", post(dup_ok))
        .route("/dlg/dup/cancel", post(dup_cancel))
}

/// What the window is asked to show.
#[derive(Clone, Default)]
pub struct AddOpen {
    pub url: String,
    pub headers: RequestHeaders,
    pub file_name: Option<String>,
    pub audio_url: Option<String>,
    pub source_page: Option<String>,
    pub source_key: Option<String>,
}

impl AddOpen {
    pub fn url(u: String) -> Self {
        AddOpen { url: u, ..Default::default() }
    }
}

/// The answer of the background check.
#[derive(Default)]
struct ProbeSlot {
    seq: u64,
    /// None = still checking
    result: Option<Result<ProbeResult, String>>,
}

#[derive(Default)]
struct YtSlot {
    seq: u64,
    result: Option<Result<batiie_engine::ytdlp::YtInfo, String>>,
}

fn is_youtube_url(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url.trim()) else {
        return false;
    };
    let lower_host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = lower_host.strip_prefix("www.").unwrap_or(lower_host.as_str());
    let host = host.strip_prefix("m.").unwrap_or(host);
    if host == "youtu.be" {
        return u.path_segments().and_then(|mut s| s.next()).is_some_and(|s| !s.is_empty());
    }
    if host == "youtube.com" || host == "music.youtube.com" {
        let path = u.path().to_ascii_lowercase();
        if path == "/watch" {
            return u.query_pairs().any(|(k, _)| k == "v");
        }
        return ["/shorts/", "/embed/", "/live/", "/v/"]
            .iter()
            .any(|p| path.starts_with(p));
    }
    false
}

fn is_video_page_url(url: &str) -> bool {
    if is_youtube_url(url) {
        return true;
    }
    let Ok(u) = url::Url::parse(url.trim()) else {
        return false;
    };
    let lower_host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = lower_host.strip_prefix("www.").unwrap_or(lower_host.as_str());
    let host = host.strip_prefix("m.").unwrap_or(host);
    let host = host.strip_prefix("vm.").unwrap_or(host);

    matches!(
        host,
        "vimeo.com"
            | "dailymotion.com"
            | "tiktok.com"
            | "facebook.com"
            | "fb.watch"
            | "instagram.com"
            | "x.com"
            | "twitter.com"
            | "twitch.tv"
            | "soundcloud.com"
            | "bilibili.com"
            | "b23.tv"
            | "rumble.com"
            | "odysee.com"
    )
}

struct Session {
    open: AddOpen,
    path: String,
    auto_path: String,
    categories: Vec<String>,
    cat: String,
    early_id: Option<DownloadId>,
    probe_url: String,
    probe: Option<ProbeResult>,
    slot: Arc<Mutex<ProbeSlot>>,
    /// the probe result was already shown
    shown: bool,
    can_browser: bool,
    warning: String,
    yt_slot: Arc<Mutex<YtSlot>>,
    yt_url: String,
    yt_info: Option<batiie_engine::ytdlp::YtInfo>,
    yt_selected: String,
    yt_shown: bool,
}

/// A download waiting for the answer of the "Duplicate download link" window.
struct PendingAdd {
    req: NewDownload,
    existing: DownloadId,
}

#[derive(Default)]
pub struct AddHub {
    cur: Option<Session>,
    waiting: VecDeque<AddOpen>,
    dup: Option<PendingAdd>,
}

impl AddHub {
    /// The download started in the background for the open window, if any.
    pub fn early_id(&self) -> Option<DownloadId> {
        self.cur.as_ref().and_then(|s| s.early_id)
    }
}

fn hub(app: &App) -> std::sync::MutexGuard<'_, AddHub> {
    app.add.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn is_busy(app: &App) -> bool {
    hub(app).cur.is_some()
}

/// "Cancel": the download that started meanwhile goes away completely, with its
/// temporary files and the file itself.
pub fn cancel_early(app: &App) {
    let id = hub(app).cur.as_mut().and_then(|s| s.early_id.take());
    if let Some(id) = id {
        app.mgr.discard(id);
    }
}

/// A new address for the window. While it is busy with another one, it waits.
pub fn request(app: &App, o: AddOpen) {
    {
        let mut h = hub(app);
        if h.cur.is_some() {
            // the same link again (a page can send it twice): nothing new to show;
            // another link waits until this one is started or cancelled
            let same = h.cur.as_ref().map(|c| c.open.url == o.url).unwrap_or(false);
            if !o.url.is_empty() && !same && !h.waiting.iter().any(|p| p.url == o.url) {
                h.waiting.push_back(o);
            }
            drop(h);
            app.open("/dlg/add");
            return;
        }
    }
    start_session(app, o);
    app.open("/dlg/add");
}

fn open_next(app: &App) {
    let next = hub(app).waiting.pop_front();
    if let Some(o) = next {
        // the window closes and opens again with the next link
        start_session(app, o);
        app.open("/dlg/add");
    }
}

fn start_session(app: &App, o: AddOpen) {
    let s = app.mgr.settings();
    // nothing may be left over from an earlier window
    cancel_early(app);
    // General first, like the classic list
    let mut cats = vec!["General".to_string()];
    cats.extend(s.categories.iter().map(|c| c.name.clone()));
    let name = o
        .file_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .map(|n| filename::sanitize(&n))
        .or_else(|| filename::from_url(&o.url).map(|n| filename::sanitize(&n)))
        .unwrap_or_else(|| "download".into());
    let cat = s.category_of(&name, &o.url);
    let path = s.dir_for(&cat).join(&name).display().to_string();
    let warning = if !o.url.is_empty() && app.mgr.find_url(&o.url).is_some() {
        t("This address is already in the download list.")
    } else {
        String::new()
    };
    let is_video_page = !o.url.is_empty()
        && is_video_page_url(&o.url)
        && o.source_page.is_none()
        && o.source_key.is_none()
        && o.audio_url.is_none();
    let mut sess = Session {
        auto_path: if o.file_name.as_deref().map(|n| !n.trim().is_empty()).unwrap_or(false) { String::new() } else { path.clone() },
        path,
        categories: cats,
        cat,
        early_id: None,
        probe_url: String::new(),
        probe: None,
        slot: Arc::new(Mutex::new(ProbeSlot::default())),
        shown: false,
        can_browser: false,
        warning,
        open: o.clone(),
        yt_slot: Arc::new(Mutex::new(YtSlot::default())),
        yt_url: String::new(),
        yt_info: None,
        yt_selected: String::new(),
        yt_shown: false,
    };
    // it already downloads while the window is open (not for video pages we still need to resolve)
    if !o.url.is_empty() && s.start_while_info && app.mgr.find_url(&o.url).is_none() && !is_video_page {
        let p = PathBuf::from(&sess.path);
        let id = app.mgr.add(NewDownload {
            url: o.url.clone(),
            file_name: p.file_name().map(|n| n.to_string_lossy().into_owned()),
            save_dir: p.parent().map(Path::to_path_buf),
            headers: o.headers.clone(),
            audio_url: o.audio_url.clone(),
            source_page: o.source_page.clone(),
            source_key: o.source_key.clone(),
            early: true,
            start: true,
            ..Default::default()
        });
        sess.early_id = Some(id);
    }
    if !o.url.is_empty() {
        if is_video_page {
            sess.yt_url = o.url.clone();
            spawn_yt_resolve(app, &sess.yt_slot, o.url.clone());
        } else {
            spawn_probe(app, &sess.slot, o.url.clone(), sess.open.headers.clone(), None);
        }
    }
    hub(app).cur = Some(sess);
}

/// Ask the server about the file in the background.
fn spawn_probe(app: &App, slot: &Arc<Mutex<ProbeSlot>>, url: String, mut headers: RequestHeaders, auth: Option<(String, String)>) {
    if auth.is_some() {
        headers.auth = auth;
    }
    let seq = {
        let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
        s.seq += 1;
        s.result = None;
        s.seq
    };
    let (mgr, slot) = (app.mgr.clone(), slot.clone());
    app.rt.spawn(async move {
        let r = mgr.probe(&url, &headers).await.map_err(|e| format!("{e:#}"));
        let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
        if s.seq == seq {
            s.result = Some(r);
        }
    });
}

fn spawn_yt_resolve(app: &App, slot: &Arc<Mutex<YtSlot>>, url: String) {
    let seq = {
        let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
        s.seq += 1;
        s.result = None;
        s.seq
    };
    let slot = slot.clone();
    app.rt.spawn(async move {
        let page = url.clone();
        let r = tokio::task::spawn_blocking(move || batiie_engine::ytdlp::resolve(&page, None))
            .await
            .map_err(|e| format!("{e:#}"))
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
        if s.seq == seq {
            s.result = Some(r);
        }
    });
}

// ---------------------------------------------------------------- the window

fn category_select(sess: &Session) -> Markup {
    let opts: Vec<(String, String)> = sess.categories.iter().map(|c| (c.clone(), t(c))).collect();
    html! {
        select class="in sel" id="add-cat" name="category" hx-post="/dlg/add/category" hx-include="#d-add form" hx-swap="none" {
            @for (v, l) in &opts { option value=(v) selected[*v == sess.cat] { (l) } }
        }
    }
}

fn saveas_box(path: &str, oob: bool) -> Markup {
    html! {
        div class="pathbox" id="p-saveas" hx-swap-oob=[oob.then_some("true")] {
            input class="in" type="text" name="saveas" value=(path) autocomplete="off" spellcheck="false";
            button type="button" class="btn" title=(t("Browse…")) hx-post="/pick/save" hx-include="#p-saveas input" hx-target="#p-saveas input" hx-swap="outerHTML" hx-vals=r#"{"name":"saveas"}"# { (icon("folder")) }
        }
    }
}

fn apply_yt_option(sess: &mut Session, opt: &batiie_engine::ytdlp::YtOption, settings: &batiie_engine::config::Settings) {
    let base = sess
        .yt_info
        .as_ref()
        .map(|i| i.title.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("video");
    let name = filename::sanitize(&format!("{}.{}", base, opt.ext));
    let cat = settings.category_of(&name, &sess.open.url);
    let path = settings.dir_for(&cat).join(&name).display().to_string();
    sess.cat = cat;
    sess.path = path.clone();
    sess.auto_path = path;
    sess.yt_selected = opt.key.clone();
}

fn selected_yt_option<'a>(sess: &'a Session) -> Option<&'a batiie_engine::ytdlp::YtOption> {
    let info = sess.yt_info.as_ref()?;
    if let Some(opt) = info.options.iter().find(|o| o.key == sess.yt_selected) {
        return Some(opt);
    }
    info.options.first()
}

fn remember_label(cat: &str, oob: bool) -> Markup {
    html! { span class="chk-l" id="add-rem-l" hx-swap-oob=[oob.then_some("true")] { (tf("Remember this path for \"{}\" category", &[&t(cat)])) } }
}

/// The part under the address: kind icon, size, what the check found.
fn info_panel(app: &App, sess: &mut Session, oob: bool) -> Markup {
    let mut probing = false;
    let mut error: Option<String> = None;
    let mut size_text = String::new();
    let mut info = String::new();
    let url = sess.open.url.clone();
    let has_check = !sess.open.url.is_empty();
    let video_mode = !sess.yt_url.is_empty() && sess.yt_url == url;

    if video_mode {
        let res = {
            let slot = sess.yt_slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.result.clone()
        };
        match res {
            None => probing = true,
            Some(Ok(yt)) => {
                if !sess.yt_shown {
                    sess.yt_shown = true;
                    sess.can_browser = false;
                    sess.warning.clear();
                    sess.yt_info = Some(yt);
                    if sess.yt_selected.is_empty() {
                        let s = app.mgr.settings();
                        if let Some(opt) = selected_yt_option(sess).cloned() {
                            let current = sess.path.clone();
                            if sess.auto_path.is_empty() || current == sess.auto_path {
                                apply_yt_option(sess, &opt, &s);
                            } else {
                                sess.yt_selected = opt.key.clone();
                            }
                        }
                    }
                }
                if let Some(opt) = selected_yt_option(sess).cloned() {
                    size_text = if opt.size > 0 { fmt_size(opt.size) } else { t("Unknown size") };
                    let site = sess
                        .yt_info
                        .as_ref()
                        .map(|i| i.site.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Video");
                    info = if opt.audio_url.is_some() {
                        format!("{}  ·  {}  ·  {}", site, opt.label, t("Video + audio"))
                    } else {
                        format!("{}  ·  {}", site, opt.label)
                    };
                } else {
                    info = t("No downloadable video was found on this page");
                }
            }
            Some(Err(e)) => {
                if !sess.yt_shown {
                    sess.yt_shown = true;
                    sess.can_browser = is_youtube_url(&url);
                }
                error = Some(e);
            }
        }
    } else if has_check {
        let res = {
            let slot = sess.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.result.clone()
        };
        match res {
            None => probing = true,
            Some(Ok(p)) => {
                let has_audio = sess.open.audio_url.is_some();
                let size = p.total_size.map(fmt_size).unwrap_or_else(|| t("Unknown size"));
                size_text = if has_audio { format!("{size}\n{}", t("+ audio")) } else { size };
                let kind = match (p.kind, p.resumable) {
                    _ if has_audio => "Video + audio, joined after download",
                    (DownloadKind::Hls, _) => "Video stream (HLS)",
                    (_, true) => "Resume supported",
                    (_, false) => "No resume support",
                };
                info = format!("{}  ·  {}", t(kind), p.content_type.clone().unwrap_or_default());
                if !sess.shown {
                    sess.shown = true;
                    sess.can_browser = false;
                    // Don't show "web page" warning for YouTube URLs
                    let is_youtube = is_youtube_url(&url);
                    if p.is_web_page() && !is_youtube {
                        sess.warning = t("This address opens a web page, not a file. The link may have expired or need a login.");
                    }
                    sess.probe_url = url.clone();
                    sess.probe = Some(p);
                }
            }
            Some(Err(e)) => {
                if !sess.shown {
                    sess.shown = true;
                    // refused (often a site that only serves its own browser session):
                    // the browser can still take it
                    sess.can_browser = ["HTTP 403", "HTTP 406", "HTTP 429"].iter().any(|c| e.contains(c));
                }
                error = Some(e);
            }
        }
    } else {
        info = t("Paste a link and press Check");
    }
    let ext = filename::extension(
        Path::new(&sess.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .as_str(),
    )
    .to_uppercase();
    let kind = super::page::kind_for(&sess.path);
    let early = sess.early_id.and_then(|id| app.mgr.get(id));
    let early_running = early
        .as_ref()
        .is_some_and(|download| download.status.is_running() || download.status == Status::Queued);
    let polling = probing || early_running;
    let yt_options = sess.yt_info.as_ref().map(|i| i.options.clone()).unwrap_or_default();
    let yt_selected = sess.yt_selected.clone();
    let yt_title = sess.yt_info.as_ref().map(|i| i.title.clone()).unwrap_or_default();

    html! {
        div id="add-info" class="addinfo" hx-swap-oob=[oob.then_some("true")]
            hx-post=[polling.then_some("/dlg/add/info")] hx-trigger=[polling.then_some("every 600ms")] hx-include=[polling.then_some("#d-add form")] hx-swap=[polling.then_some("none")] {
            div class="ai-top" {
                span class={"ai-icon k-" (kind)} { (icon(super::page::file_icon(kind))) @if !ext.is_empty() { b { (ext) } } }
                div class="ai-txt" {
                    b class="big-name" title=(sess.path) { (Path::new(&sess.path).file_name().unwrap_or_default().to_string_lossy()) }
                    @if probing && video_mode { span class="spin" {} " " (t("Finding video qualities…")) }
                    @else if probing { span class="spin" {} " " (t("Checking the address…")) }
                    @else if let Some(e) = &error { span class="err-t sel-text" { (e) } }
                    @else {
                        @if !yt_title.is_empty() {
                            div class="sel-text" style="font-weight:600" { (yt_title) }
                        }
                        span class="sel-text" { (info) }
                    }
                }
                div class="ai-size" { @for l in size_text.lines() { div { (l) } } }
            }
            @if !yt_options.is_empty() {
                div class="fld" style="margin-top:10px" {
                    label class="lbl" for="add-ytq" { (t("Quality")) }
                    select class="in sel" id="add-ytq" name="yt_key"
                        hx-post="/dlg/add/yt" hx-include="#d-add form" hx-swap="none" {
                        @for opt in &yt_options {
                            option value=(&opt.key) selected[opt.key == yt_selected] {
                                (opt.label)
                                @if !opt.sub.is_empty() { " (" (opt.sub) ")" }
                            }
                        }
                    }
                }
            }
            @if let Some(download) = &early {
                div class="early-transfer" role="status" {
                    div class="row-flex" {
                        b { (t("Already downloading")) }
                        span class="sp" {}
                        span class="muted" { (t(download.status.label())) }
                    }
                    div class="row-flex muted" {
                        span { (format!("{} / {}", fmt_size(download.downloaded), download.total_size.map(fmt_size).unwrap_or_else(|| t("Unknown size")))) }
                        span class="sp" {}
                        span { @if download.speed > 0.0 { (format!("{}/s", fmt_size(download.speed as u64))) } @else { "—" } }
                    }
                    div class="bar sm" role="progressbar" aria-label=(t("Downloaded")) aria-valuemin="0" aria-valuemax="100" aria-valuenow=[download.total_size.map(|_| format!("{:.1}", download.progress() * 100.0))] {
                        i class=[download.total_size.is_none().then_some("indet")] style=[download.total_size.map(|_| format!("width:{:.2}%", download.progress() * 100.0))] {}
                    }
                }
            }
            @if !sess.warning.is_empty() { (msg_err(&sess.warning)) }
            @if sess.can_browser && error.is_some() {
                div { button type="button" class="btn" hx-post="/dlg/add/browser" hx-swap="none" { (icon("globe")) (t("Download with the browser")) } }
            }
        }
    }
}

async fn open_dialog(State(app): State<Shared>) -> Response {
    // opened from the toolbar with nothing in it
    if !is_busy(&app) {
        start_session(&app, AddOpen::url(String::new()));
    }
    let body = {
        let s = app.mgr.settings();
        let queues: Vec<(String, String)> = s.queues.iter().map(|q| (q.id.to_string(), q.name.clone())).collect();
        let cur_queue = {
            let view = app.ui().view.clone();
            let q = view
                .strip_prefix("queue:")
                .and_then(|q| q.parse::<u64>().ok())
                .filter(|q| s.queue(*q).is_some())
                .unwrap_or(batiie_engine::config::MAIN_QUEUE);
            q.to_string()
        };
        let conns = s.connections();
        let mut h = hub(&app);
        let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
        let panel = info_panel(&app, sess, false);
        let sess = &*sess;
        html! {
            form hx-post="/dlg/add/ok" hx-swap="none" autocomplete="off" aria-label=(t("Add a download")) {
                div class="dlg-body" {
                    div class="fld urlrow" role="group" aria-labelledby="add-url-label" {
                        span class="fld-l" id="add-url-label" { (t("URL")) }
                        div class="pathbox" {
                            input class="in" id="add-url" type="text" name="url" value=(sess.open.url) placeholder=(t("https://example.com/file")) autocomplete="off" spellcheck="false" data-noselect;
                            button type="button" class="btn" data-enter hx-post="/dlg/add/check" hx-include="#d-add form" hx-target="#add-info" hx-swap="outerHTML" { (icon("refresh"))}
                        }
                    }
                    (panel)
                    (field(&t("Save As"), saveas_box(&sess.path, false)))
                }
                (footer(html! {
                    span class="sp" {}
                    button type="submit" name="act" value="later" class="btn" { (icon("clock")) (t("Download Later")) }
                    button type="submit" name="act" value="start" class="btn primary" { (icon("download")) (t("Start Download")) }
                    button type="button" class="btn" data-close { (icon("close")) (t("Cancel")) }
                }))
            }
        }
    };
    modal(dialog("d-add", &t("Download File Info"), "", Some("/dlg/add/cancel"), body))
}

/// Check the address in the box (again).
async fn check_url(State(app): State<Shared>, Form(p): Params) -> Response {
    let url = get(&p, "url");
    let (slot, yt_slot, headers, was, is_video_page) = {
        let mut h = hub(&app);
        let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
        let was = sess.open.url.clone();
        // another address: the download started for the old one stops
        if url != sess.open.url {
            sess.probe = None;
            sess.probe_url.clear();
            sess.shown = false;
            sess.can_browser = false;
            sess.warning = if !url.is_empty() && app.mgr.find_url(&url).is_some() {
                t("This address is already in the download list.")
            } else {
                String::new()
            };
            sess.open.url = url.clone();
            // the extras (audio, source page) belong to the original address only
            sess.open.audio_url = None;
            sess.open.source_page = None;
            sess.open.source_key = None;
            sess.yt_url.clear();
            sess.yt_info = None;
            sess.yt_selected.clear();
            sess.yt_shown = false;
        }
        sess.shown = false;
        sess.yt_shown = false;
        let is_video_page = !url.is_empty()
            && is_video_page_url(&url)
            && sess.open.source_page.is_none()
            && sess.open.source_key.is_none()
            && sess.open.audio_url.is_none();
        (sess.slot.clone(), sess.yt_slot.clone(), sess.open.headers.clone(), was, is_video_page)
    };
    if url != was {
        cancel_early(&app);
    }
    if url.is_empty() {
        let mut h = hub(&app);
        let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
        return info_panel(&app, sess, false).into_response();
    }
    if is_video_page {
        {
            let mut h = hub(&app);
            if let Some(sess) = h.cur.as_mut() {
                sess.yt_url = url.clone();
            }
        }
        spawn_yt_resolve(&app, &yt_slot, url);
    } else {
        let auth = (flag(&p, "uselogin") && !get(&p, "user").is_empty())
            .then(|| (get(&p, "user"), p.get("password").cloned().unwrap_or_default()));
        spawn_probe(&app, &slot, url, headers, auth);
    }
    let mut h = hub(&app);
    let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
    info_panel(&app, sess, false).into_response()
}

/// Polled while the check runs: the result, and the name / folder it found.
async fn info_poll(State(app): State<Shared>, Form(p): Params) -> Response {
    let mut h = hub(&app);
    let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
    // the answer arrived since the last look: name and folder follow it
    let mut extra = String::new();
    let url = sess.open.url.clone();
    let video_mode = !sess.yt_url.is_empty() && sess.yt_url == url;

    if video_mode {
        let had = sess.yt_shown;
        let arrived = sess
            .yt_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .result
            .is_some();
        if arrived && !had {
            let current = p.get("saveas").cloned().unwrap_or_default();
            let auto_before = sess.auto_path.clone();
            // let info_panel take the result into the session first (applies default option/path)
            let _ = info_panel(&app, sess, true);
            let should_update = (!auto_before.is_empty() && current == auto_before) || (auto_before.is_empty() && !current.trim().is_empty());
            // if info_panel auto-applied a new path and the user hadn't customized it, push OOB updates
            if should_update && sess.path != current {
                let path = sess.path.clone();
                let cat = sess.cat.clone();
                extra.push_str(&saveas_box(&path, true).into_string());
                extra.push_str(&category_select(sess).into_string().replacen("<select ", r#"<select hx-swap-oob="true" "#, 1));
                extra.push_str(&remember_label(&cat, true).into_string());
            }
        }
    } else {
        let had = sess.shown;
        let arrived = sess.slot.lock().unwrap_or_else(|e| e.into_inner()).result.is_some();
        if arrived && !had {
            // let info_panel take the result into the session first
            let _ = info_panel(&app, sess, true);
            if let Some(probe) = sess.probe.clone() {
                let current = p.get("saveas").cloned().unwrap_or_default();
                if !sess.auto_path.is_empty() && current == sess.auto_path {
                    let s = app.mgr.settings();
                    let cat = s.category_of(&probe.file_name, &sess.open.url);
                    let path = s.dir_for(&cat).join(&probe.file_name).display().to_string();
                    sess.cat = cat.clone();
                    sess.auto_path = path.clone();
                    sess.path = path.clone();
                    extra.push_str(&saveas_box(&path, true).into_string());
                    extra.push_str(&category_select(sess).into_string().replacen("<select ", r#"<select hx-swap-oob="true" "#, 1));
                    extra.push_str(&remember_label(&cat, true).into_string());
                }
            }
        }
    }
    let panel = info_panel(&app, sess, true).into_string();
    maud::PreEscaped(format!("{panel}{extra}")).into_response()
}

/// Another category: the file goes to that category's folder.
async fn category(State(app): State<Shared>, Form(p): Params) -> Response {
    let cat = get(&p, "category");
    let s = app.mgr.settings();
    let current = PathBuf::from(get(&p, "saveas"));
    let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
    let path = s.dir_for(&cat).join(&name).display().to_string();
    if let Some(sess) = hub(&app).cur.as_mut() {
        sess.cat = cat.clone();
        sess.auto_path = path.clone();
        sess.path = path.clone();
    }
    let mut r = html! { (saveas_box(&path, true)) (remember_label(&cat, true)) }.into_response();
    r.headers_mut().insert("hx-reswap", "none".parse().unwrap());
    r
}

async fn yt_pick(State(app): State<Shared>, Form(p): Params) -> Response {
    let key = get(&p, "yt_key");
    let mut extra = String::new();
    let mut h = hub(&app);
    let Some(sess) = h.cur.as_mut() else { return super::actions::done(&app) };
    let Some(opt) = sess
        .yt_info
        .as_ref()
        .and_then(|i| i.options.iter().find(|o| o.key == key).cloned())
        .or_else(|| selected_yt_option(sess).cloned())
    else {
        return info_panel(&app, sess, true).into_response();
    };

    let current = p.get("saveas").cloned().unwrap_or_default();
    let should_update_path = sess.auto_path.is_empty() || current == sess.auto_path;
    sess.yt_selected = opt.key.clone();
    if should_update_path {
        let s = app.mgr.settings();
        apply_yt_option(sess, &opt, &s);
        extra.push_str(&saveas_box(&sess.path, true).into_string());
        extra.push_str(&category_select(sess).into_string().replacen("<select ", r#"<select hx-swap-oob="true" "#, 1));
        extra.push_str(&remember_label(&sess.cat, true).into_string());
    } else {
        sess.yt_selected = opt.key.clone();
    }

    let panel = info_panel(&app, sess, true).into_string();
    maud::PreEscaped(format!("{panel}{extra}")).into_response()
}

/// Add the download from the window.
async fn ok(State(app): State<Shared>, Form(p): Params) -> Response {
    let start = get(&p, "act") != "later";
    let url = get(&p, "url");
    let err = |msg: String| -> Response {
        html! { div id="add-info" hx-swap-oob="true" class="addinfo" { (msg_err(&msg)) } }.into_response()
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) || url::Url::parse(&url).is_err() {
        return err(t("Please enter a valid http:// or https:// address"));
    }
    let save_as = PathBuf::from(get(&p, "saveas"));
    let name = save_as.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.trim().is_empty());
    let dir = save_as.parent().map(Path::to_path_buf).filter(|p| !p.as_os_str().is_empty());
    let settings = app.mgr.settings();
    let cats = hub(&app).cur.as_ref().map(|s| s.categories.clone()).unwrap_or_default();
    if flag(&p, "remember") {
        if let Some(dir) = &dir {
            let mut s = settings.clone();
            let key = cats.iter().find(|c| **c == get(&p, "category")).cloned().unwrap_or_else(|| "General".into());
            s.category_dirs.insert(key, dir.clone());
            let _ = app.mgr.set_settings(s);
        }
    }
    let req = {
        let mut h = hub(&app);
        let Some(sess) = h.cur.as_mut() else { return closing(&app, "d-add") };
        let probe = if sess.probe_url == url { sess.probe.clone() } else { None };
        // the video extras belong to the original link only
        let same = sess.open.url == url;
        let extra_ok = same;
        // "Download Later" puts it in the chosen queue
        let queue = if start { None } else { get(&p, "queue").parse::<u64>().ok().filter(|q| settings.queue(*q).is_some()) };
        let description = get(&p, "description");
        let mut headers = sess.open.headers.clone();
        headers.auth = (flag(&p, "uselogin") && !get(&p, "user").is_empty()).then(|| (get(&p, "user"), p.get("password").cloned().unwrap_or_default()));

        let looks_like_video_page = is_video_page_url(&url)
            && sess.open.source_page.is_none()
            && sess.open.source_key.is_none()
            && sess.open.audio_url.is_none();

        let yt_opt = if !sess.yt_url.is_empty() && sess.yt_url == url {
            let wanted = p.get("yt_key").cloned().unwrap_or_default();
            if !wanted.is_empty() {
                sess.yt_selected = wanted;
            }
            selected_yt_option(sess).cloned()
        } else {
            None
        };

        if looks_like_video_page && yt_opt.is_none() {
            let has_error = sess.yt_url == url
                && sess
                    .yt_slot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .result
                    .as_ref()
                    .is_some_and(|r| r.is_err());
            let msg = if has_error {
                t("Could not get video qualities. Check the link and try again.")
            } else if sess.yt_url == url {
                t("Please wait, video qualities are still loading.")
            } else {
                t("Press Check to load video qualities, then choose a format.")
            };
            return err(msg);
        }

        if let Some(opt) = yt_opt {
            // Use the selected yt-dlp option (actual media URL + optional audio URL).
            let mut headers = headers;
            batiie_engine::ytdlp::apply_headers(&mut headers, &opt.headers);
            let page = url.clone();
            // ensure filename has the selected extension when user kept auto name
            let mut final_name = name.clone();
            if let Some(n) = final_name.as_mut() {
                let cur_ext = filename::extension(n).to_ascii_lowercase();
                if cur_ext != opt.ext.to_ascii_lowercase() {
                    let stem = std::path::Path::new(n)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| n.clone());
                    *n = filename::sanitize(&format!("{}.{}", stem, opt.ext));
                }
            }
            NewDownload {
                url: opt.video_url.clone(),
                file_name: final_name,
                save_dir: dir,
                headers,
                connections: Some(get(&p, "connections").parse::<u32>().unwrap_or(1).clamp(1, 64)),
                probe: None,
                audio_url: opt.audio_url.clone(),
                source_page: Some(page),
                source_key: Some(opt.key.clone()),
                queue,
                description: (!description.is_empty()).then_some(description),
                pick_quality: None,
                early: false,
                start,
            }
        } else {
            NewDownload {
                url: url.clone(),
                file_name: name,
                save_dir: dir,
                headers,
                connections: Some(get(&p, "connections").parse::<u32>().unwrap_or(1).clamp(1, 64)),
                probe,
                audio_url: if extra_ok { sess.open.audio_url.clone() } else { None },
                source_page: if extra_ok { sess.open.source_page.clone() } else { None },
                source_key: if extra_ok { sess.open.source_key.clone() } else { None },
                queue,
                description: (!description.is_empty()).then_some(description),
                pick_quality: None,
                early: false,
                start,
            }
        }
    };
    // the window is done
    let early = hub(&app).cur.take().and_then(|mut s| s.early_id.take());
    let resp = closing(&app, "d-add");
    // the next waiting link (later, the window has to close first)
    {
        let a = app_arc(&app);
        a.rt.spawn({
            let a = a.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                open_next(&a);
            }
        });
    }
    if let Some(id) = early {
        let same = app.mgr.get(id).map(|v| v.url == url || v.parent_page.as_deref() == Some(url.as_str())).unwrap_or(false);
        if same {
            let dir = req.save_dir.clone().unwrap_or_else(|| settings.dir_for("General"));
            let name = req.file_name.clone().unwrap_or_default();
            if let Err(e) = app.mgr.retarget(id, &dir, &name, req.description.clone(), req.headers.auth.clone()) {
                app.alert(tf("Could not change where it is saved: {}", &[&format!("{e:#}")]));
            }
            if start {
                if app.mgr.get(id).map(|v| v.status == Status::Failed || v.status == Status::Paused).unwrap_or(false) {
                    app.mgr.start(id);
                }
                // finished while the window was open: "Download complete" now;
                // still running: its progress window
                if app.mgr.get(id).map(|v| v.status == Status::Completed).unwrap_or(false) {
                    if settings.sounds_on {
                        crate::sound::play(&settings.sound_complete);
                    }
                    if settings.show_complete_dialog {
                        super::progress::show_complete(&app, id);
                    }
                } else {
                    super::actions::show_progress_for_start(&app, id);
                }
            } else {
                // Download Later: stop it and put it in the queue
                app.mgr.pause(id);
                if let Some(q) = req.queue {
                    app.mgr.set_queue(id, Some(q));
                }
            }
            return resp;
        }
        app.mgr.remove(id, false);
    }
    match app.mgr.find_url(&url) {
        Some(existing) => {
            let choice = settings.duplicate_action;
            if choice == 0 {
                ask_duplicate(&app, PendingAdd { req, existing });
            } else {
                apply_duplicate(&app, PendingAdd { req, existing }, choice);
            }
        }
        None => {
            finish_add(&app, req);
        }
    }
    resp
}

/// The shared handle to the app (the window closes first, the next link opens later).
fn app_arc(app: &App) -> Arc<App> {
    app.me.lock().unwrap_or_else(|e| e.into_inner()).upgrade().expect("app alive")
}

/// Really add it; open its progress window when it starts.
fn finish_add(app: &App, req: NewDownload) -> DownloadId {
    let start = req.start;
    let id = app.mgr.add(req);
    if start {
        super::actions::show_progress_for_start(app, id);
    }
    app.wake.notify_waiters();
    id
}

/// What to do with a link that is already in the list: 1 add numbered, 2 replace the
/// old one, 3 show / resume the old one.
fn apply_duplicate(app: &App, p: PendingAdd, choice: u32) {
    match choice {
        2 => {
            app.mgr.remove(p.existing, true);
            // the old file goes away a moment later; wait for it
            let a = app_arc(app);
            a.rt.spawn({
                let a = a.clone();
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    finish_add(&a, p.req);
                }
            });
        }
        3 => match app.mgr.get(p.existing) {
            Some(v) if v.status == Status::Completed => super::progress::show_complete(app, v.id),
            Some(v) => {
                app.mgr.start(v.id);
                super::progress::open(app, v.id);
            }
            None => {
                finish_add(app, p.req);
            }
        },
        _ => {
            finish_add(app, p.req);
        }
    }
}

fn ask_duplicate(app: &App, p: PendingAdd) {
    hub(app).dup = Some(p);
    app.open("/dlg/dup");
}

async fn dup_dialog(State(app): State<Shared>) -> Response {
    let existing = hub(&app).dup.as_ref().map(|d| d.existing);
    let Some(v) = existing.and_then(|id| app.mgr.get(id)) else { return super::actions::done(&app) };
    modal(dialog(
        "d-dup",
        &t("Duplicate download link"),
        "small",
        Some("/dlg/dup/cancel"),
        html! {
            form hx-post="/dlg/dup/ok" hx-swap="none" {
                div class="dlg-body" {
                    p class="sel-text" style="margin:0" { (t("This address is already in the download list:")) }
                    div class="note" { (icon("file")) span class="sel-text" { b { (v.file_name) } " — " (t(v.status.label())) } }
                    @for (i, label) in [(1, "Add it with a new name (numbered)"), (2, "Add it and replace the old download (overwrite the file)"), (3, "If it is finished show it, if not resume it")] {
                        label class="chk" { input type="radio" name="choice" value=(i) checked[i == 1]; span class="box" { (icon("check")) } span class="chk-l" { (t(label)) } }
                    }
                    (check("remember", &t("Remember my choice (Options > Downloads)"), false))
                }
                (footer(html! { (primary(&t("OK"))) (btn_close(&t("Cancel"))) }))
            }
        },
    ))
}

async fn dup_ok(State(app): State<Shared>, Form(p): Params) -> Response {
    let choice = get(&p, "choice").parse::<u32>().unwrap_or(1).clamp(1, 3);
    if flag(&p, "remember") {
        let mut s = app.mgr.settings();
        s.duplicate_action = choice;
        let _ = app.mgr.set_settings(s);
    }
    let pending = hub(&app).dup.take();
    let r = closing(&app, "d-dup");
    if let Some(pn) = pending {
        apply_duplicate(&app, pn, choice);
    }
    r
}

async fn dup_cancel(State(app): State<Shared>) -> Response {
    hub(&app).dup.take();
    super::actions::done(&app)
}

/// The server refused us: give the address back to the browser.
async fn use_browser(State(app): State<Shared>) -> Response {
    let url = hub(&app).cur.as_ref().map(|s| s.open.url.clone()).unwrap_or_default();
    cancel_early(&app);
    hub(&app).cur = None;
    if url.starts_with("http://") || url.starts_with("https://") {
        crate::api::leave_to_browser(&url);
        let _ = open::that(&url);
    }
    let a = app_arc(&app);
    a.rt.spawn({
        let a = a.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            open_next(&a);
        }
    });
    closing(&app, "d-add")
}

/// Cancel, the cross, Escape.
async fn cancel(State(app): State<Shared>) -> Response {
    cancel_early(&app);
    hub(&app).cur = None;
    let a = app_arc(&app);
    a.rt.spawn({
        let a = a.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            open_next(&a);
        }
    });
    super::actions::done(&app)
}
