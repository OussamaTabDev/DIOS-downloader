//! The interface server. It listens on 127.0.0.1 only, answers htmx requests with
//! HTML fragments and pushes live changes over one server-sent-events stream.
//!
//! Because it controls a program that can open files and delete things, it is
//! locked down: a secret that only the program's own window knows, a check of the
//! Host and Origin headers (against other web pages and DNS rebinding), and a
//! custom header on everything that changes something.
pub mod actions;
pub mod add;
pub mod batch;
pub mod ext;
pub mod grab;
pub mod info;
pub mod menus;
pub mod misc;
pub mod progress;
pub mod sched;
pub mod settings;
pub mod torrent;
pub mod ui;
pub mod update;
pub mod windows;
pub mod page;
pub mod playlist;

mod assets;
mod events;
mod guard;

use crate::state::App;
use axum::middleware;
use axum::routing::get;
use axum::Router;
use std::sync::Arc;

pub(crate) type Shared = Arc<App>;

pub use actions::tray_action;

pub fn router(app: Shared) -> Router {
    let r = Router::new()
        .route("/", get(assets::index))
        .route("/static/{name}", get(assets::static_file))
        .route("/bg", get(assets::background))
        .route("/events", get(events::events));
    let r = actions::routes(r);
    let r = add::routes(r);
    let r = batch::routes(r);
    let r = menus::routes(r);
    let r = progress::routes(r);
    let r = sched::routes(r);
    let r = settings::routes(r);
    let r = info::routes(r);
    let r = ext::routes(r);
    let r = playlist::routes(r);
    let r = grab::routes(r);
    let r = torrent::routes(r);
    let r = update::routes(r);
    let r = windows::routes(r);
    r.layer(middleware::from_fn_with_state(app.clone(), guard::guard))
        .with_state(app)
}
