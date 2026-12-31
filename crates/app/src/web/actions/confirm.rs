use super::super::ui::*;
use super::super::Shared;
use super::{closing, done, flag, get, modal, Params};
use crate::i18n::{t, tf};
use crate::state::App;
use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use batiie_engine::{DownloadId, Status};
use maud::{html, Markup};
use std::collections::{HashMap, HashSet};

/// A checkbox shown inside the dialog: id, label and initial state.
pub struct Check<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub on: bool,
}

/// A question with two buttons, optionally with one checkbox.
pub fn confirm(id: &str, title: &str, text: &str, ok: &str, post: &str, vals: serde_json::Value) -> Markup {
    confirm_check(id, title, text, ok, post, vals, None)
}

/// A question with two buttons and one optional checkbox. The checkbox state
/// is added to hx-vals at click time by `deleteVals` (see index.js).
pub fn confirm_check(
    id: &str,
    title: &str,
    text: &str,
    ok: &str,
    post: &str,
    vals: serde_json::Value,
    check: Option<Check>,
) -> Markup {
    dialog(
        id,
        title,
        "small",
        None,
        html! {
            div class="dlg-body ask" {
                span class="ask-i" { (icon("help")) }
                div class="ask-t" { @for l in text.lines() { @if l.is_empty() { br; } @else { p { (l) } } } }
                @if let Some(ck) = check {
                    label class="dlg-check" {
                        input type="checkbox" id=(ck.id) checked[ck.on];
                        (ck.label)
                    }
                }
            }
            (footer(html! {
                button type="button" class="btn primary" autofocus hx-post=(post) hx-vals=(vals.to_string()) hx-swap="none" { (ok) }
                (btn_close(&t("Cancel")))
            }))
        },
    )
}

pub(super) fn completed_file_missing(status: Status, path: &std::path::Path) -> bool {
    matches!(status, Status::Completed | Status::Missing) && matches!(path.try_exists(), Ok(false))
}

pub(super) fn missing_completed(app: &App) -> Vec<DownloadId> {
    app.mgr
        .snapshot()
        .into_iter()
        .filter(|v| completed_file_missing(v.status, &v.save_path))
        .map(|v| v.id)
        .collect()
}

pub(super) fn delete_dialog(app: &App, ids: &[DownloadId]) -> Response {
    if ids.is_empty() {
        app.toast(t("Select a download first"));
        return done(app);
    }
    let csv = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let remove_files = app.mgr.settings().remove_files_on_delete;
    let (title, text) = if ids.len() == 1 {
        let Some(v) = app.mgr.get(ids[0]) else { return done(app) };
        if v.status == Status::Completed {
            (
                t("Delete download"),
                tf("Remove “{}” from the download list?", &[&v.file_name]),
            )
        } else {
            (
                t("Delete download"),
                tf("Delete the unfinished download “{}”?\nThe partly downloaded data will be removed.", &[&v.file_name]),
            )
        }
    } else {
        (
            t("Delete downloads"),
            tf("Remove these {} downloads from the download list?\n(Parts of unfinished downloads are cleaned up.)", &[&ids.len()]),
        )
    };
    let check = Check {
        id: "c-del-files",
        label: &t("Also delete the file(s) from the PC"),
        on: remove_files,
    };
    modal(confirm_check("c-delete", &title, &text, &t("OK"), "/do/delete", serde_json::json!({ "ids": csv }), Some(check)))
}

pub(super) fn ids_of(p: &HashMap<String, String>) -> Vec<DownloadId> {
    get(p, "ids").split(',').filter_map(|s| s.trim().parse().ok()).collect()
}

fn cleanup_removed(app: &App, ids: &[DownloadId]) {
    if ids.is_empty() {
        return;
    }
    let removed: HashSet<DownloadId> = ids.iter().copied().collect();
    let mut ui = app.ui();
    ui.sel.retain(|id| !removed.contains(id));
    if ui.focus.is_some_and(|id| removed.contains(&id)) {
        ui.focus = None;
    }
    if ui.anchor.is_some_and(|id| removed.contains(&id)) {
        ui.anchor = None;
    }
    drop(ui);
    for &id in ids {
        super::super::progress::close_window(app, id);
    }
}

/// The answers of the confirmation windows.
pub(super) async fn do_it(State(app): State<Shared>, Path(name): Path<String>, Form(p): Params) -> Response {
    let ids = ids_of(&p);
    match name.as_str() {
        "delete" => {
            let del_file = flag(&p, "remove_files");
            match ids.len() {
                0 => {}
                1 => app.mgr.remove(ids[0], del_file),
                _ if del_file => {
                    // deleting the files too: one call per download (remove_many keeps the files)
                    ids.iter().for_each(|&i| app.mgr.remove(i, true));
                }
                _ => app.mgr.remove_many(&ids),
            }
            cleanup_removed(&app, &ids);
            return closing(&app, "c-delete");
        }
        "restart" => {
            for &id in &ids {
                app.mgr.restart(id);
            }
            if ids.len() <= 8 {
                for &id in &ids {
                    super::show_progress_for_start(&app, id);
                }
            }
            return closing(&app, "c-restart");
        }
        "deletedone" => {
            let del_file = flag(&p, "remove_files");
            let done_ids: Vec<DownloadId> = app
                .mgr
                .snapshot()
                .iter()
                .filter(|v| matches!(v.status, Status::Completed | Status::Missing))
                .map(|v| v.id)
                .collect();
            if del_file {
                done_ids.iter().for_each(|&i| app.mgr.remove(i, true));
            } else {
                app.mgr.remove_completed();
            }
            cleanup_removed(&app, &done_ids);
            return closing(&app, "c-deldone");
        }
        "cleanmissing" => {
            let missing: HashSet<DownloadId> = missing_completed(&app).into_iter().collect();
            let ids: Vec<DownloadId> = ids.into_iter().filter(|id| missing.contains(id)).collect();
            if !ids.is_empty() {
                app.mgr.remove_many(&ids);
                cleanup_removed(&app, &ids);
            }
            return closing(&app, "c-cleanmissing");
        }
        _ => {}
    }
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_only_matches_missing_completed_files() {
        let path = std::env::temp_dir().join(format!(
            "batiie-missing-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_file(&path);
        assert!(completed_file_missing(Status::Completed, &path));
        assert!(!completed_file_missing(Status::Paused, &path));
        std::fs::write(&path, b"keep").unwrap();
        assert!(!completed_file_missing(Status::Completed, &path));
        std::fs::remove_file(path).unwrap();
    }
}
