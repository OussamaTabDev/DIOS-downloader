use super::super::Shared;
use super::{done, show_progress_for_start, Params};
use crate::clipboard;
use crate::i18n::{t, tf};
use crate::state::App;
use axum::extract::{Form, State};
use axum::response::Response;
use batiie_engine::{NewDownload, RequestHeaders, Status};

/// What the clipboard (or a drop) holds.
#[derive(Debug, PartialEq, Clone)]
pub enum Clip {
    Magnet(String),
    Torrent(std::path::PathBuf),
    Links(Vec<String>),
    Nothing,
}

pub fn classify(text: &str) -> Clip {
    let t = text.trim();
    if t.is_empty() || t.len() > 4096 {
        return Clip::Nothing;
    }
    if let Some(u) = is_link(t) {
        return Clip::Links(vec![u]);
    }
    if t.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("magnet:")) && t.len() < 4096 {
        return Clip::Magnet(t.to_string());
    }
    if is_info_hash(t) {
        return Clip::Magnet(format!("magnet:?xt=urn:btih:{t}"));
    }
    let path = t.trim_matches('"');
    if !path.contains('\n') && path.to_ascii_lowercase().ends_with(".torrent") && std::path::Path::new(path).is_file() {
        return Clip::Torrent(std::path::PathBuf::from(path));
    }
    let links = extract_links(t);
    if links.len() > 1 {
        return Clip::Links(links);
    }
    Clip::Nothing
}

pub fn is_info_hash(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_link(t: &str) -> Option<String> {
    let s = t.trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>');
    (s.starts_with("http://") || s.starts_with("https://"))
        .then(|| s.to_string())
        .filter(|s| !s.contains(char::is_whitespace) && url::Url::parse(s).is_ok())
}

/// Every http(s) link in a text (separated by spaces or lines, quotes stripped).
pub fn extract_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text
        .split_whitespace()
        .map(|l| l.trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>' || c == ','))
        .filter(|l| (l.starts_with("http://") || l.starts_with("https://")) && url::Url::parse(l).is_ok())
    {
        out.push(l.to_string());
    }
    out
}

pub fn paste_from_clipboard(app: &App) {
    let text = match arboard::Clipboard::new() {
        Ok(mut c) => c.get_text().unwrap_or_default(),
        Err(_) => {
            app.toast(t("The clipboard is not available"));
            return;
        }
    };
    dispatch(app, &text);
}

pub(super) async fn drop_text(State(app): State<Shared>, Form(p): Params) -> Response {
    let text = p.get("text").cloned().unwrap_or_default();
    dispatch(&app, &text);
    done(&app)
}

fn dispatch(app: &App, text: &str) {
    match classify(text) {
        Clip::Magnet(m) => super::super::torrent::open_add(app, Some(batiie_engine::TorrentSource::Magnet(m))),
        Clip::Torrent(p) => super::super::torrent::open_add(app, Some(batiie_engine::TorrentSource::Torrent(p))),
        Clip::Links(links) => {
            if links.len() > 1 {
                super::super::batch::open_with(app, text.to_string());
                app.toast(tf("{} links pasted — pick the folder and start them", &[&links.len()]));
                return;
            }
            one_link(app, links.into_iter().next().unwrap_or_default());
        }
        Clip::Nothing => app.toast(t("No download link found in the clipboard")),
    }
}

fn filename_from(url: &str) -> String {
    batiie_engine::filename::from_url(url)
        .map(|n| batiie_engine::filename::sanitize(&n))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| url.to_string())
}

/// One link: a direct file goes to the list at once; a page opens in the Add window;
/// an old friend is brought back instead of added twice.
fn one_link(app: &App, url: String) {
    if let Some(id) = app.mgr.find_url(&url) {
        if let Some(v) = app.mgr.get(id) {
            if v.status.is_running() || v.status == Status::Completed {
                app.toast(t("This link is already in the download list"));
            } else {
                app.mgr.start(id);
                super::super::progress::open(app, id);
                app.toast(t("This link is already in the list — it continues now"));
            }
        }
        return;
    }
    if clipboard::downloadable_url(&url).is_some() {
        let id = app.mgr.add(NewDownload { url: url.clone(), start: true, ..Default::default() });
        show_progress_for_start(app, id);
        app.toast(tf("Download added from the clipboard: {}", &[&filename_from(&url)]));
        return;
    }
    super::super::add::request(app, super::super::add::AddOpen::url(url));
    app.toast(t("Link pasted — press Start to download it"));
}

/// A request from the browser add-in.
pub fn handle_api(app: &App, event: crate::api::ApiEvent) {
    use crate::api::ApiEvent;
    match event {
        ApiEvent::Show => {
            app.show_main();
        }
        ApiEvent::Torrent(text) => {
            app.show_main();
            if let Some(source) = torrent_source_of(&text) {
                super::super::torrent::open_add(app, Some(source));
            }
        }
        ApiEvent::Links(l) => super::super::misc::open_links(app, l),
        ApiEvent::Add(req) => {
            // the same address again within a few seconds (an older add-in could send
            // a download over and over): show nothing new
            {
                let mut last = app.clip_last.lock().unwrap_or_else(|e| e.into_inner());
                let now = app.started.elapsed().as_secs();
                let key = format!("{}|{}", req.url, now / 10);
                let prev = format!("{}|{}", req.url, now.saturating_sub(1) / 10);
                if *last == key || *last == prev {
                    return;
                }
                *last = key;
            }
            if req.url.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("magnet:")) {
                super::super::torrent::open_add(app, Some(batiie_engine::TorrentSource::Magnet(req.url)));
                return;
            }
            let mut headers = RequestHeaders { referer: req.referrer, cookies: req.cookies, user_agent: req.user_agent, extra: Vec::new(), auth: None };
            if let Some(list) = &req.headers {
                batiie_engine::ytdlp::apply_headers(&mut headers, list);
            }
            // "Refresh download address": this is the new link we waited for
            if let Some(id) = super::super::info::refresh_waiting() {
                if req.audio_url.is_none() {
                    super::super::info::refresh_received(app, id, &req.url, headers);
                    return;
                }
            }
            let open = super::super::add::AddOpen {
                url: req.url.clone(),
                headers: headers.clone(),
                file_name: req.file_name.clone(),
                audio_url: req.audio_url.clone(),
                source_page: req.source_page.clone(),
                source_key: req.source_key.clone(),
            };
            let s = app.mgr.settings();
            if !s.show_start_dialog && app.mgr.find_url(&req.url).is_none() {
                let id = app.mgr.add(NewDownload {
                    url: req.url,
                    file_name: req.file_name,
                    headers,
                    audio_url: req.audio_url,
                    source_page: req.source_page,
                    source_key: req.source_key,
                    start: true,
                    ..Default::default()
                });
                show_progress_for_start(app, id);
                return;
            }
            app.show_main();
            super::super::add::request(app, open);
        }
    }
    app.wake.notify_waiters();
}

pub fn torrent_source_of(text: &str) -> Option<batiie_engine::TorrentSource> {
    let t = text.trim();
    if t.to_ascii_lowercase().starts_with("magnet:") {
        Some(batiie_engine::TorrentSource::Magnet(t.to_string()))
    } else if t.to_ascii_lowercase().ends_with(".torrent") && std::path::Path::new(t).is_file() {
        Some(batiie_engine::TorrentSource::Torrent(std::path::PathBuf::from(t)))
    } else {
        None
    }
}

/// What a link copied somewhere else does follows Options > Monitoring.
/// Magnets are ignored here: users add them manually (paste/add torrent).
pub fn clipboard_pickup(app: &App, pickup: String) {
    if pickup.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("magnet:")) {
        return;
    }
    if app.mgr.peek(|s| s.auto_start_clipboard) {
        if app.mgr.find_url(&pickup).is_none() {
            app.mgr.add(NewDownload { url: pickup, start: true, ..Default::default() });
            app.wake.notify_waiters();
        }
        return;
    }
    if !super::super::add::is_busy(app) {
        super::super::add::request(app, super::super::add::AddOpen::url(pickup));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnets_and_hashes() {
        assert_eq!(
            classify("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x"),
            Clip::Magnet("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x".into())
        );
        assert_eq!(
            classify("0123456789ABCDEF0123456789ABCDEF01234567"),
            Clip::Magnet("magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567".into())
        );
        assert_eq!(classify("0123456789abcdef0123456789abcdef0123456"), Clip::Nothing);
    }

    #[test]
    fn links() {
        assert_eq!(classify("https://example.com/setup.exe"), Clip::Links(vec!["https://example.com/setup.exe".into()]));
        assert_eq!(classify("  <https://example.com/a.mp4>  "), Clip::Links(vec!["https://example.com/a.mp4".into()]));
        assert_eq!(
            classify("https://a.com/1.zip\r\nhttps://a.com/2.zip"),
            Clip::Links(vec!["https://a.com/1.zip".into(), "https://a.com/2.zip".into()])
        );
        assert_eq!(classify("look at https://example.com/a.zip please"), Clip::Nothing);
        assert_eq!(classify("ftp://example.com/f.zip"), Clip::Nothing);
    }
}
