# Architecture (deepening pass)

Short, factual map of the current codebase shape. This note records structure only (no code/behavior changes).

## Workspace shape

- Cargo workspace (`Cargo.toml`, resolver 2) with two members:
  - `crates/engine` (`batiie-engine`) — download engine library: probing, queue/schedule control, download execution, persistence, and support utilities.
  - `crates/app` (`batiie-app`, binary `batiie`) — desktop/web shell: native window/tray/startup/clipboard/browser integration plus the local web UI server.
- Dependency direction: `app -> engine` only (`crates/app/Cargo.toml` depends on `batiie-engine` via path). The app drives the engine through `engine::Manager`; the engine has no app dependency.

## Engine seams (`crates/engine/src/lib.rs`)

- Public surface is module-oriented; `lib.rs` re-exports key types (`Cancelled`, `AfterDone`/`Schedule`/`Settings`, `default_data_dir`/`DetailsEdit`/`Event`/`Manager`, and `model::*`).
- Core seams by role:
  - Orchestration/state: `manager.rs` (central owner for entries, queue/scheduling, speed/quota tracking, persistence, events, task control; currently one large module), `model`, `config`, `cancel`.
  - Download/protocol backends and transfer machinery: `http_download`, `hls`, `torrent`, `http`, `segments`, `limiter`, `grabber`, `ytdlp`, `mux`, plus helpers such as `m3u8`/`fileio`/`filename`.
  - Persistence/support: `store`, `category`, `secret`, `ef2`, `selfupdate`, `system`, `tools`.

## App/web seams (`crates/app/src`)

- Native shell modules: `main.rs` (bootstrap), `state.rs` (shared `App` holding `Arc<Manager>`, UI/add/misc/window state, push/shell channels), `shell.rs`, `tray.rs`, `clipboard.rs`, `api.rs`, `browsers.rs`, `autostart.rs`, `i18n.rs`, `sound.rs`.
- Web UI (`crates/app/src/web/mod.rs`) composes the localhost router: serves `/`, `/static/{name}`, `/bg`, `/events`, mounts feature route modules (`actions`, `add`, `batch`, `menus`, `progress`, `sched`, `settings`, `info`, `ext`, `playlist`, `grab`, `torrent`, `update`, `windows`, plus page/misc/ui modules), then applies `guard` middleware. Shared handle type is `Shared = Arc<App>`.
- Internal web seams:
  - `guard.rs` request gating (host/origin/token/custom-header checks), `events.rs` SSE push stream, `assets.rs` index/static/background serving.
  - `actions/` = `mod.rs` (main action routes, dialog/response helpers, selection/view commands) + `bridge.rs` (clipboard/drop/link classification and handoff into add/torrent/batch flows).
  - `misc/` = `runtime.rs` ticker (samples speeds, drains manager events, plays sounds/toasts, handles quota/power/exit and progress-window cleanup).
  - Feature modules own route handlers and HTML fragments; `ui.rs` provides shared rendering primitives.

## Next deepening candidates (deep-module vocabulary)

1. **DASH backend seam** — hide DASH video/audio URL coordination, download progress composition, and mux/finalization behind one narrow engine interface so callers request a DASH transfer, not its internal choreography.
2. **Manager decomposition** — break `manager.rs` into deeper modules with small interfaces (queue/scheduler policy, task lifecycle, persistence, event/quota reporting) so the manager exposes intent-level operations instead of a wide mutable interior.
3. **Dialog-state ownership** — move add/misc/window dialog state machines behind focused interfaces; route handlers should express user intent while the owner module manages mutexed state transitions and window lifecycle.
4. **App state / web decoupling** — narrow `App` into explicit services (engine facade, UI/session state, shell/push bridge) to reduce the `Arc<App>` shared-state surface passed through web and native layers.
5. **Tighter engine public interface** — shrink `engine`'s public API to task-oriented entry points (probe/add/control/query) and keep protocol/backend/model details behind stable module boundaries to limit leakage across the app/engine seam.
