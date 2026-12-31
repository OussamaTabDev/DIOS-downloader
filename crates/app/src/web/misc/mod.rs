use crate::state::App;
use batiie_engine::TorrentSource;

pub mod runtime;

pub use runtime::spawn_ticker;

/// After an update: what is new; the first start: the browser add-in; otherwise a tip.
pub fn first_run_dialogs(app: &App) {
    let mut s = app.mgr.settings();
    let now = env!("CARGO_PKG_VERSION");
    let mut changed = false;
    let mut show_whats_new = false;
    let mut show_browsers = false;
    let mut show_tip = false;

    if s.last_version != now {
        // an empty last_version on a copy used before = an update from 1.0.3
        let updated = if s.last_version.is_empty() { s.extension_prompted } else { true };
        s.last_version = now.into();
        changed = true;
        show_whats_new = updated;
    }
    if !s.extension_prompted {
        // first start: help adding the browser extension
        s.extension_prompted = true;
        changed = true;
        show_browsers = true;
    } else if s.show_tips {
        show_tip = true;
    }

    if changed {
        let _ = app.mgr.set_settings(s);
    }

    if show_whats_new {
        super::info::whats_new(app);
    }
    if show_browsers {
        app.open("/dlg/browsers");
    } else if show_tip {
        super::info::show_tip(app, false);
    }
}
pub fn open_torrent_add(app: &App, s: Option<TorrentSource>) {
    super::torrent::open_add(app, s)
}
pub fn open_links(app: &App, l: crate::api::LinksRequest) {
    super::grab::open_links(app, l)
}
pub use super::info::{properties_dialog, refresh_dialog};
