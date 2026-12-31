use super::super::Shared;
use super::{done, flag, get, hdr, id_of, Params};
use crate::state::App;
use axum::extract::{Form, Path, State};
use axum::response::{IntoResponse, Response};
use batiie_engine::DownloadId;
use std::collections::HashSet;

/// The downloads an action works on: the whole selection when the clicked one is
/// part of it, otherwise only that one. In list order.
pub fn targets(app: &App, id: Option<DownloadId>) -> Vec<DownloadId> {
    let snap = super::super::page::snap(app);
    let sel = app.ui().sel.clone();
    match id {
        Some(id) if sel.contains(&id) && sel.len() > 1 => {
            let v: Vec<DownloadId> = snap.all.iter().map(|v| v.id).filter(|x| sel.contains(x)).collect();
            if v.is_empty() { sel } else { v }
        }
        Some(id) => vec![id],
        None => snap.all.iter().map(|v| v.id).filter(|x| sel.contains(x)).collect(),
    }
}

pub fn select_all(app: &App) {
    let ids: Vec<u64> = super::super::page::snap(app).shown.iter().map(|v| v.id).collect();
    let mut ui = app.ui();
    ui.sel = ids;
}

pub(super) async fn view(State(app): State<Shared>, Form(p): Params) -> Response {
    let v = get(&p, "v");
    if !v.is_empty() {
        let mut ui = app.ui();
        ui.view = v;
        ui.sel.clear();
        ui.focus = None;
    }
    done(&app)
}

pub(super) async fn tree(State(app): State<Shared>, Form(p): Params) -> Response {
    {
        let mut ui = app.ui();
        match get(&p, "k").as_str() {
            "all" => ui.open_all = !ui.open_all,
            "unf" => ui.open_unf = !ui.open_unf,
            "fin" => ui.open_fin = !ui.open_fin,
            "queues" => ui.open_queues = !ui.open_queues,
            _ => {}
        }
    }
    done(&app)
}

pub(super) async fn search(State(app): State<Shared>, Form(p): Params) -> Response {
    app.ui().search = p.get("q").cloned().unwrap_or_default();
    done(&app)
}

pub(super) async fn sort(State(app): State<Shared>, Form(p): Params) -> Response {
    let k = get(&p, "k");
    let mut s = app.mgr.settings();
    if s.sort_by == k {
        s.sort_desc = !s.sort_desc;
    } else {
        s.sort_by = k;
        s.sort_desc = false;
    }
    let _ = app.mgr.set_settings(s);
    done(&app)
}

pub(super) async fn sort_by(State(app): State<Shared>, Path(key): Path<String>) -> Response {
    let mut s = app.mgr.settings();
    s.sort_by = key;
    let _ = app.mgr.set_settings(s);
    done(&app)
}

pub(super) async fn sort_dir(State(app): State<Shared>, Path(dir): Path<String>) -> Response {
    let mut s = app.mgr.settings();
    s.sort_desc = dir == "desc";
    let _ = app.mgr.set_settings(s);
    done(&app)
}

/// Click on a row: alone, Ctrl = add / remove, Shift = range from the last click.
pub(super) async fn sel_click(State(app): State<Shared>, Form(p): Params) -> Response {
    let Some(id) = id_of(&p) else { return done(&app) };
    let (ctrl, shift) = (flag(&p, "ctrl"), flag(&p, "shift"));
    let order: Vec<u64> = super::super::page::snap(&app).shown.iter().map(|v| v.id).collect();
    {
        let mut ui = app.ui();
        ui.focus = Some(id);
        if shift {
            let anchor = ui.anchor.filter(|a| order.contains(a)).unwrap_or(id);
            let a = order.iter().position(|x| *x == anchor).unwrap_or(0);
            let b = order.iter().position(|x| *x == id).unwrap_or(0);
            let range: Vec<u64> = order[a.min(b)..=a.max(b)].to_vec();
            if ctrl {
                for r in range {
                    if !ui.sel.contains(&r) {
                        ui.sel.push(r);
                    }
                }
            } else {
                ui.sel = range;
            }
        } else if ctrl {
            if let Some(i) = ui.sel.iter().position(|x| *x == id) {
                ui.sel.remove(i);
            } else {
                ui.sel.push(id);
            }
            ui.anchor = Some(id);
        } else {
            ui.sel = vec![id];
            ui.anchor = Some(id);
        }
    }
    done(&app)
}

pub(super) async fn sel_all(State(app): State<Shared>) -> Response {
    select_all(&app);
    done(&app)
}

/// Replace or extend the selection with the visible rows covered by a drag box.
pub(super) async fn sel_drag(State(app): State<Shared>, Form(p): Params) -> Response {
    let snap = super::super::page::snap(&app);
    let visible: HashSet<u64> = snap.shown.iter().map(|v| v.id).collect();
    let requested: HashSet<u64> = get(&p, "ids")
        .split(',')
        .filter_map(|id| id.parse().ok())
        .filter(|id| visible.contains(id))
        .collect();
    let anchor = get(&p, "anchor").parse::<u64>().ok();
    let focus = get(&p, "focus").parse::<u64>().ok();
    let mut ui = app.ui();
    let mut selected = requested;
    if flag(&p, "ctrl") {
        selected.extend(ui.sel.iter().copied());
    }
    ui.sel = snap.all.iter().map(|v| v.id).filter(|id| selected.contains(id)).collect();
    ui.anchor = anchor.filter(|id| ui.sel.contains(id)).or_else(|| ui.sel.first().copied());
    ui.focus = focus.filter(|id| ui.sel.contains(id)).or_else(|| ui.sel.last().copied());
    done(&app)
}

/// Arrow keys, Home / End, PageUp / PageDown.
pub(super) async fn sel_key(State(app): State<Shared>, Form(p): Params) -> Response {
    let order: Vec<u64> = super::super::page::snap(&app).shown.iter().map(|v| v.id).collect();
    if order.is_empty() {
        return done(&app);
    }
    let shift = flag(&p, "shift");
    {
        let mut ui = app.ui();
        let cur = ui.focus.and_then(|f| order.iter().position(|x| *x == f));
        let last = order.len() - 1;
        let idx = match (get(&p, "k").as_str(), cur) {
            ("up", Some(i)) => i.saturating_sub(1),
            ("up", None) => last,
            ("down", Some(i)) => (i + 1).min(last),
            ("down", None) => 0,
            ("home", _) => 0,
            ("end", _) => last,
            ("pgup", Some(i)) => i.saturating_sub(10),
            ("pgdn", Some(i)) => (i + 10).min(last),
            (_, i) => i.unwrap_or(0),
        };
        let id = order[idx];
        ui.focus = Some(id);
        if shift {
            let anchor = ui.anchor.filter(|a| order.contains(a)).unwrap_or(id);
            let a = order.iter().position(|x| *x == anchor).unwrap_or(0);
            ui.sel = order[a.min(idx)..=a.max(idx)].to_vec();
        } else {
            ui.sel = vec![id];
            ui.anchor = Some(id);
        }
    }
    done(&app)
}

pub(super) async fn context_menu(State(app): State<Shared>, Form(p): Params) -> Response {
    let Some(id) = id_of(&p) else { return done(&app) };
    {
        let mut ui = app.ui();
        if !ui.sel.contains(&id) {
            ui.sel = vec![id];
            ui.anchor = Some(id);
        }
        ui.focus = Some(id);
    }
    app.wake.notify_waiters();
    let x: i32 = get(&p, "x").parse().unwrap_or(0);
    let y: i32 = get(&p, "y").parse().unwrap_or(0);
    let mut r = super::super::menus::row_menu(&app, id, x, y).into_response();
    hdr(&mut r, "hx-retarget", "#ctx");
    hdr(&mut r, "hx-reswap", "innerHTML");
    r
}
