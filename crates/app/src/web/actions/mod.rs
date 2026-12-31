//! What the buttons, menus and keys of the main window do.
use super::Shared;
use crate::i18n::{t, tf};
use crate::state::{App, ShellCmd};
use crate::tray::TrayAction;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use batiie_engine::config::{AfterDone, MAIN_QUEUE};
use batiie_engine::{DownloadId, DownloadKind, Status};
use maud::Markup;
use std::collections::HashMap;

pub mod bridge;
mod confirm;
mod file_ops;
mod selection;

pub use bridge::{clipboard_pickup, extract_links, handle_api, is_info_hash, paste_from_clipboard, torrent_source_of};
#[allow(unused_imports)]
pub use bridge::{classify, Clip};
pub use confirm::{confirm_check, Check};
pub use file_ops::{open_with, reveal_in_folder, set_clipboard};
pub use selection::{select_all, targets};

pub type Params = Form<HashMap<String, String>>;

pub fn routes(r: Router<Shared>) -> Router<Shared> {
    r.route("/view", post(selection::view))
        .route("/tree", post(selection::tree))
        .route("/search", post(selection::search))
        .route("/sort", post(selection::sort))
        .route("/sel/click", post(selection::sel_click))
        .route("/sel/all", post(selection::sel_all))
        .route("/sel/key", post(selection::sel_key))
        .route("/sel/drag", post(selection::sel_drag))
        .route("/ctx", post(selection::context_menu))
        .route("/act/queue/{op}", post(act_queue))
        .route("/act/to-queue", post(to_queue))
        .route("/act/alldone/{n}", post(all_done))
        .route("/act/theme/{n}", post(theme))
        .route("/act/lang/{code}", post(language))
        .route("/act/toolbar/{size}", post(toolbar_size))
        .route("/act/sortby/{key}", post(selection::sort_by))
        .route("/act/sortdir/{dir}", post(selection::sort_dir))
        .route("/act/{name}", post(act))
        .route("/do/{name}", post(confirm::do_it))
        .route("/pick/{kind}", post(file_ops::pick))
        .route("/drop", post(bridge::drop_text))
}

// ---------------------------------------------------------------- helpers

pub fn done(app: &App) -> Response {
    app.wake.notify_waiters();
    StatusCode::NO_CONTENT.into_response()
}

fn hdr(r: &mut Response, k: &'static str, v: &str) {
    if let Ok(v) = HeaderValue::from_str(v) {
        r.headers_mut().insert(HeaderName::from_static(k), v);
    }
}

/// A dialog answer: it is added to the dialog area of the page, whatever
/// element asked for it.
pub fn modal(m: Markup) -> Response {
    let mut r = m.into_response();
    // the server may turn this answer into a window of its own (see windows.rs)
    hdr(&mut r, "x-batiie-dialog", "1");
    hdr(&mut r, "hx-retarget", "#modal-host");
    hdr(&mut r, "hx-reswap", "beforeend");
    r
}

pub fn closing(app: &App, id: &str) -> Response {
    app.wake.notify_waiters();
    let mut r = StatusCode::NO_CONTENT.into_response();
    hdr(&mut r, "hx-trigger", &format!(r#"{{"dlgClose":"{id}"}}"#));
    r
}

pub fn get(p: &HashMap<String, String>, k: &str) -> String {
    p.get(k).map(|s| s.trim().to_string()).unwrap_or_default()
}

pub fn flag(p: &HashMap<String, String>, k: &str) -> bool {
    p.get(k).map(|v| !v.is_empty() && v != "0" && v != "false").unwrap_or(false)
}

pub fn id_of(p: &HashMap<String, String>) -> Option<DownloadId> {
    p.get("id").and_then(|s| s.parse().ok())
}

/// The progress window of a download that was just started (Options > Downloads).
pub fn show_progress_for_start(app: &App, id: DownloadId) {
    if app.mgr.peek(|s| s.progress_mode) <= 1 {
        super::progress::open(app, id);
    }
}

// ---------------------------------------------------------------- the actions

async fn act(State(app): State<Shared>, Path(name): Path<String>, Form(p): Params) -> Response {
    let id = id_of(&p);
    let ids = targets(&app, id);
    match name.as_str() {
        "resume" => {
            for &i in &ids {
                app.mgr.start(i);
            }
            if ids.len() <= 8 {
                for &i in &ids {
                    show_progress_for_start(&app, i);
                }
            }
        }
        "stop" => ids.iter().for_each(|&i| app.mgr.pause(i)),
        "stopall" => app.mgr.pause_all(),
        "resumeall" => app.mgr.start_all(),
        "restart" => {
            if ids.is_empty() {
                app.toast(t("Select a download first"));
                return done(&app);
            }
            let text = if ids.len() == 1 {
                let name = app.mgr.get(ids[0]).map(|v| v.file_name).unwrap_or_default();
                tf("Download “{}” again from the beginning?", &[&name])
            } else {
                tf("Download these {} files again from the beginning?", &[&ids.len()])
            };
            let csv = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
            return modal(confirm::confirm("c-restart", &t("Redownload"), &text, &t("OK"), "/do/restart", serde_json::json!({ "ids": csv })));
        }
        "delete" => return confirm::delete_dialog(&app, &ids),
        "cleanmissing" => {
            let ids = confirm::missing_completed(&app);
            if ids.is_empty() {
                app.toast(t("No missing downloads found."));
                return done(&app);
            }
            let text = tf(
                "Remove these {} finished downloads with missing files from the list?\nNo files are deleted.",
                &[&ids.len()],
            );
            let csv = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
            return modal(confirm::confirm(
                "c-cleanmissing",
                &t("Clean Missing"),
                &text,
                &t("OK"),
                "/do/cleanmissing",
                serde_json::json!({ "ids": csv }),
            ));
        }
        "deletedone" => {
            let n = app.mgr.snapshot().iter().filter(|v| v.status == Status::Completed).count();
            if n == 0 {
                return done(&app);
            }
            let check = Check {
                id: "c-del-files",
                label: &t("Also delete the file(s) from the PC"),
                on: app.mgr.settings().remove_files_on_delete,
            };
            return modal(confirm_check(
                "c-deldone",
                &t("Delete all completed"),
                &tf("Remove the {} finished downloads from the download list?", &[&n]),
                &t("OK"),
                "/do/deletedone",
                serde_json::json!({}),
                Some(check),
            ));
        }
        "copy" => {
            let text: Vec<String> = ids.iter().filter_map(|&i| app.mgr.get(i)).map(|v| v.url).collect();
            if !text.is_empty() {
                set_clipboard(text.join("\r\n"));
                app.toast(t("Address copied"));
            }
        }
        "copyname" | "copypath" => {
            let text: Vec<String> = ids
                .iter()
                .filter_map(|&i| app.mgr.get(i))
                .map(|v| if name == "copyname" { v.file_name } else { v.save_path.display().to_string() })
                .collect();
            if !text.is_empty() {
                set_clipboard(text.join("\r\n"));
                app.toast(t("Copied"));
            }
        }
        "open" | "folder" | "openwith" | "sha256" | "move" | "properties" | "refresh" | "torrent" | "progress" => {
            let Some(id) = id.or_else(|| ids.first().copied()) else {
                app.toast(t("Select a download first"));
                return done(&app);
            };
            return one(&app, id, &name);
        }
        "activate" => {
            let Some(id) = id else { return done(&app) };
            let Some(v) = app.mgr.get(id) else { return done(&app) };
            if app.mgr.peek(|s| s.double_click) == 1 {
                return one(&app, id, "properties");
            } else if matches!(v.status, Status::Completed | Status::Missing) {
                let _ = open::that(&v.save_path);
            } else {
                super::progress::open(&app, id);
            }
        }
        "paste" => paste_from_clipboard(&app),
        "limiter" => {
            let mut s = app.mgr.settings();
            s.speed_limit_on = !s.speed_limit_on;
            if s.speed_limit_kb == 0 {
                s.speed_limit_kb = 500;
            }
            let _ = app.mgr.set_settings(s);
        }
        "limiter-on" | "limiter-off" => {
            let mut s = app.mgr.settings();
            s.speed_limit_on = name == "limiter-on";
            if s.speed_limit_on && s.speed_limit_kb == 0 {
                s.speed_limit_kb = 500;
            }
            let _ = app.mgr.set_settings(s);
        }
        "hide" => {
            app.hide_main();
        }
        "exit" => {
            app.shell(ShellCmd::Quit);
        }
        "selectall" => select_all(&app),
        "hidecats" => {
            let mut s = app.mgr.settings();
            s.hide_categories = !s.hide_categories;
            let _ = app.mgr.set_settings(s);
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    }
    done(&app)
}

/// Actions on one download.
fn one(app: &App, id: DownloadId, name: &str) -> Response {
    let Some(v) = app.mgr.get(id) else {
        app.toast(t("This download is no longer in the list"));
        return done(app);
    };
    match name {
        "open" => {
            let _ = open::that(&v.save_path);
        }
        "folder" => reveal_in_folder(&v),
        "openwith" => open_with(&v.save_path),
        "refresh" => {
            // a torrent keeps its magnet / .torrent file: nothing to refresh
            if v.kind == DownloadKind::Torrent {
                app.toast(t("A torrent has no download address to refresh"));
            } else {
                return super::misc::refresh_dialog(app, id);
            }
        }
        "move" => {
            if v.status == Status::Completed {
                let dlg = rfd::AsyncFileDialog::new().set_file_name(&v.file_name);
                let dlg = match v.save_path.parent() {
                    Some(dir) => dlg.set_directory(dir),
                    None => dlg,
                };
                let app2 = app.mgr.clone();
                let toast = app.bus.clone();
                app.rt.spawn(async move {
                    if let Some(h) = dlg.save_file().await {
                        if let Err(e) = app2.move_file(id, h.path()) {
                            let _ = toast.send(crate::state::Push::Alert(tf("Could not move the file:\n\n{}", &[&format!("{e:#}")])));
                        }
                    }
                });
            } else {
                return super::misc::properties_dialog(app, id);
            }
        }
        "sha256" => {
            let (path, name, bus) = (v.save_path.clone(), v.file_name.clone(), app.bus.clone());
            std::thread::spawn(move || {
                let text = match file_ops::sha256_of(&path) {
                    Ok(hash) => {
                        set_clipboard(hash.clone());
                        tf("SHA-256 of {}:\n\n{}\n\n(copied to the clipboard)", &[&name, &hash])
                    }
                    Err(e) => tf("Could not read the file: {}", &[&e]),
                };
                let _ = bus.send(crate::state::Push::Alert(text));
            });
        }
        "properties" => return super::misc::properties_dialog(app, id),
        "torrent" | "progress" => {
            super::progress::open(app, id);
        }
        _ => {}
    }
    done(app)
}

async fn act_queue(State(app): State<Shared>, Path(op): Path<String>, Form(p): Params) -> Response {
    let view = app.ui().view.clone();
    let q = get(&p, "q").parse::<u64>().ok().or_else(|| view.strip_prefix("queue:").and_then(|q| q.parse().ok()));
    let q = q.filter(|q| app.mgr.peek(|s| s.queue(*q).is_some())).unwrap_or(MAIN_QUEUE);
    match op.as_str() {
        "start" => app.mgr.start_queue(q),
        "stop" => app.mgr.stop_queue(q),
        _ => {}
    }
    done(&app)
}

async fn to_queue(State(app): State<Shared>, Form(p): Params) -> Response {
    let q = get(&p, "q").parse::<u64>().ok().filter(|q| *q > 0);
    for id in targets(&app, id_of(&p)) {
        app.mgr.set_queue(id, q);
    }
    done(&app)
}

async fn all_done(State(app): State<Shared>, Path(n): Path<i32>) -> Response {
    app.mgr.set_when_all_done(AfterDone::from_index(n));
    done(&app)
}

async fn theme(State(app): State<Shared>, Path(n): Path<u32>) -> Response {
    let mut s = app.mgr.settings();
    s.theme = batiie_engine::config::normalize_theme(n);
    let _ = app.mgr.set_settings(s);
    done(&app)
}

async fn language(State(app): State<Shared>, Path(code): Path<String>) -> Response {
    let mut s = app.mgr.settings();
    s.language = if code == "auto" { String::new() } else { code };
    let eff = crate::i18n::effective(&s.language).to_string();
    let _ = app.mgr.set_settings(s);
    crate::i18n::apply(&eff);
    // every text changes: the page is loaded again
    app.push(crate::state::Push::Open("reload".into()));
    done(&app)
}

async fn toolbar_size(State(app): State<Shared>, Path(size): Path<String>) -> Response {
    let mut s = app.mgr.settings();
    s.toolbar_small = size == "small";
    let _ = app.mgr.set_settings(s);
    done(&app)
}

// ---------------------------------------------------------------- tray and the browser add-in

/// A click in the tray menu. True = leave the program.
pub fn tray_action(app: &App, action: TrayAction) -> bool {
    match action {
        TrayAction::Show => {
            app.show_main();
        }
        TrayAction::AddUrl => {
            app.show_main();
            super::add::request(app, super::add::AddOpen::url(String::new()));
        }
        TrayAction::ResumeAll => app.mgr.start_all(),
        TrayAction::StopAll => app.mgr.pause_all(),
        TrayAction::ToggleLimiter => {
            let mut s = app.mgr.settings();
            s.speed_limit_on = !s.speed_limit_on;
            if s.speed_limit_kb == 0 {
                s.speed_limit_kb = 500;
            }
            let _ = app.mgr.set_settings(s);
        }
        TrayAction::Scheduler => {
            app.show_main();
            app.open("/dlg/scheduler");
        }
        TrayAction::Options => {
            app.show_main();
            app.open("/dlg/settings");
        }
        TrayAction::About => {
            app.show_main();
            app.open("/dlg/about");
        }
        TrayAction::Exit => return true,
    }
    app.wake.notify_waiters();
    false
}



