# Bug / UI / Flow Audit (code-based)

Date: 2026-12-30  
Scope: static audit of engine + app shell + web UI + extension/build assets (no runtime browser automation).  
Method: 5 parallel audit agents (frontend/UI, web handlers/flows, engine correctness, shell/platform integration, assets/build/extension consistency), then deduped.

## Summary

- **High:** 9 findings
- **Medium:** 20 findings
- **Low:** 13 findings
- Primary risk clusters: Add/Torrent/Refresh dialog flow breakage, stale UI state after delete/restart, engine cancel/finalize/persistence races, Windows fallback/tray lifecycle issues, extension popup runtime errors.

---

## A. Frontend / UI / Layout

### A1. [High] Mobile sidebar cannot be opened (no toggle control rendered)
- **Evidence:** `crates/app/src/web/page.rs:746-783` renders menubar/toolbar/sidebar but no `#category-toggle`; `crates/app/assets/web/app.js:76-87,435` expects `#category-toggle`; `crates/app/assets/web/app.css:1582-1598,1636-1638` hides `.side` at `<=760px` and only shows when `.app.side-open`.
- **Impact:** On narrow widths the category/queue sidebar is inaccessible.
- **Fix:** Render an accessible toggle button (`id="category-toggle"`, `aria-controls="sidebar"`, `aria-expanded` synced) in toolbar/menubar; keep JS/CSS contract.

### A2. [High] Submenu actions do not close menus
- **Evidence:** `crates/app/src/web/menus.rs:73-81,177-214,265-304` nests submenu `.mi` items inside `.mi.has-sub`; `crates/app/assets/web/app.js:266-277` returns early for any `.menu .mi.has-sub` before normal `.mi` handling.
- **Impact:** Clicking submenu commands (View arrange/toolbar, queue actions, speed/after-done, move-to-queue) triggers action but leaves menu stuck open.
- **Fix:** Treat only the submenu trigger as "has-sub click"; close menu when a real submenu item is clicked (or restructure submenu DOM/ARIA so items are not descendants of trigger item).

### A3. [Medium] "Clear filter" empty-state button is inert
- **Evidence:** `crates/app/src/web/page.rs:493-507` renders `data-clear="#q"`; no `#q` exists in page; `crates/app/assets/web/app.js:604-607` only clears DOM input + fires `change`; server-side filter is `/search` (`crates/app/src/web/actions/selection.rs:55-58`).
- **Impact:** Filtered-empty view cannot be cleared from UI.
- **Fix:** Make clear action post `/search` with `q=""` (or add real `#q` input wired to `/search` and keep clear in sync).

### A4. [Medium] "Filter the list..." menu command targets missing `#q`
- **Evidence:** `crates/app/src/web/menus.rs:175,217-220` uses `data-focus="#q"`; no `#q` rendered in `page.rs`.
- **Impact:** Menu command appears functional but does nothing.
- **Fix:** Add real search input and wire to `/search`, or convert menu command to a real filter UI action.

### A5. [Medium] File picker replaces inputs and drops field metadata
- **Evidence:** `crates/app/src/web/actions/file_ops.rs:91-105` returns a generic `<input>` (special-cases only `bg_image`/`torrent_path` hx attrs). Affected fields include settings temp dir (`settings.rs:223-229`), grab destination (`grab.rs:225-228`), scheduler queue folder (`sched.rs:132-136`), category folder (`info.rs:392-398`), settings bg image placeholder (`settings.rs:353-360`), torrent path/title (`torrent.rs:249-270`).
- **Impact:** After Browse, placeholders/titles/behavior hints disappear; inconsistent UX.
- **Fix:** Preserve per-field attrs when returning picker input (or swap only value via OOB/value-targeted response).

### A6. [Low] Duplicate `data-clear` handler in `win.js`
- **Evidence:** `crates/app/assets/web/win.js:144-155` handles `[data-clear]` twice.
- **Impact:** Duplicate clear/change events; redundant dependent requests.
- **Fix:** Keep a single handler.

### A7. [Low] Undefined `closeFloat()` in `app.js`
- **Evidence:** `crates/app/assets/web/app.js:125` calls `closeFloat(d)`; no definition in file.
- **Impact:** Latent runtime error if a `.float` close control appears.
- **Fix:** Remove dead float-close path or implement `closeFloat()` intentionally.

### A8. [Low] Full SSE diff drops `hidden` on `#look` / `#title`
- **Evidence:** `crates/app/src/web/page.rs:649-666,785-786,670` (`diff_lite` preserves hidden, full diff does not).
- **Impact:** DOM state inconsistency after full diff (hidden styling contract broken).
- **Fix:** Include `hidden` in full-diff OOB replacements for `#look` and `#title`.

### A9. [Low] Main-page boot JSON missing localized strings used by `app.js`
- **Evidence:** `crates/app/src/web/page.rs:773-775` provides `close/ok/cancel/notice` only; `crates/app/assets/web/app.js:137,149,553,618` reads `onlyTorrent`/`copied` too.
- **Impact:** Some toasts fall back to English.
- **Fix:** Add `copied` and `onlyTorrent` to boot JSON.

---

## B. Web Handlers / Dialog / Route Flows

### B1. [High] Add-download dialog missing controls expected by handlers (form not wired)
- **Evidence:** `crates/app/src/web/add.rs:224-242` defines category/remember OOB fragments but initial dialog (`:340-370`) renders only URL/info/save/footer; handlers read `remember/category/queue/description/connections/uselogin/user/password` (`:473-505`, `:404-405`).
- **Impact:** Users cannot set category/queue/description/login/connections in Add dialog; OOB updates target missing IDs; defaults silently applied.
- **Fix:** Render full form controls in initial dialog (stable IDs matching OOB targets) and include hidden/default fields where appropriate.

### B2. [Medium] Delete/cleanup flows leave stale selection/focus state
- **Evidence:** `crates/app/src/web/actions/confirm.rs:120-171` (`delete` prunes only `sel`; `deletedone` does not prune/close windows; `cleanmissing` prunes sel/focus/anchor).
- **Impact:** Stale selected/focused/anchor IDs after deletion/cleanup; inconsistent keyboard/menu behavior.
- **Fix:** Centralize post-removal cleanup (prune sel/focus/anchor, close progress windows) for delete/delete-completed/clean-missing.

### B3. [Medium] Refresh-download-address flow is global and racy
- **Evidence:** `crates/app/src/web/info.rs:649-724` stores one global refresh waiting ID; stop/close clears unconditionally; invalid manual URL returns silent no-op; browser pickup applies to global waiting ID (`crates/app/src/web/actions/bridge.rs:201-229`).
- **Impact:** Wrong download can be refreshed, session can be cleared by another dialog, invalid URL gives no feedback.
- **Fix:** Track waiting refresh by download ID/token; validate target on use/stop/close; return inline validation error.

### B4. [Medium] Torrent confirm rejects resolved file-backed torrent if source file disappears
- **Evidence:** `crates/app/src/web/torrent.rs:98-167,305-332,369-381` (`source_of` requires existing file for file mode; confirm revalidates form source).
- **Impact:** Resolved preview cannot be confirmed if temp `.torrent` file was moved/deleted after resolve.
- **Fix:** Validate confirm against pending resolved source identity/metadata (not current file existence) once resolved.

### B5. [Low] Restart/redownload does not open progress window
- **Evidence:** `crates/app/src/web/actions/mod.rs:101-135` opens progress for resume/start path; restart confirm path (`crates/app/src/web/actions/confirm.rs:133-136`) only restarts+closes dialog.
- **Impact:** Weaker feedback than start/resume.
- **Fix:** Reuse progress-open behavior after restart where appropriate.

### B6. [Low] Batch dialog has no paste button but has `/dlg/batch/paste` handler
- **Evidence:** `crates/app/src/web/batch.rs:22-29,100-158,164-179`.
- **Impact:** Intended paste affordance unreachable.
- **Fix:** Add paste button wired to existing handler (htmx target `#blinks`) or remove dead route.

### B7. [Low] File-menu commands are always enabled and silently no-op without valid selection
- **Evidence:** `crates/app/src/web/menus.rs:103-118`; dispatch in `crates/app/src/web/actions/mod.rs:99-299` no-ops when no target/invalid kind.
- **Impact:** Dead-end commands/confusing UX.
- **Fix:** Disable/hide inapplicable commands based on selection/status or return explicit toast/error.

### B8. [Low] Torrent summary endpoint returns 204 for missing pending state
- **Evidence:** `crates/app/src/web/torrent.rs:86-95,352-361`.
- **Impact:** Stale selected-count/size summary can remain.
- **Fix:** Return explicit innerHTML/OOB empty-state instead of 204.

---

## C. Engine / Download Correctness

### C1. [High] Cancelled HLS/DASH can be finalized as completed
- **Evidence:** `crates/engine/src/manager.rs:1315-1403` treats `Ok(())` as completed; `crates/engine/src/dash.rs:167-178` merge awaited without cancel recheck; `crates/engine/src/hls.rs:193-224` join/assembly path not fully cancel-safe.
- **Impact:** Paused/cancelled download may be recorded as completed and trigger post-complete actions.
- **Fix:** Treat `Ok` as cancelled when token cancelled; recheck cancellation before/after merge/join and return `Cancelled`.

### C2. [High] HLS/DASH finalize destructively before final move succeeds
- **Evidence:** `crates/engine/src/hls.rs:200-224` deletes temp dir after assembling output; `crates/engine/src/dash.rs:174-179` deletes part files after merge; manager finalizes later via `finish_file` (`manager.rs:1539,1839,1724-1756`).
- **Impact:** If `finish_file` fails, retry can lose reusable assembled/part data and force full redownload (and possible partial copy leftovers).
- **Fix:** Keep source artifacts until final target is durably placed; make copy fallback atomic (temp+rename), or detect existing completed `.sgpart` and skip rework.

### C3. [High] Queue/"all done" actions can fire while paused/quota-blocked/failed
- **Evidence:** `crates/engine/src/manager.rs:652-663,1897-1944,1953-1974,2006-2028`.
- **Impact:** Exit/sleep/shutdown/hibernate may run when work is only paused/blocked or not actually successful.
- **Fix:** Distinguish "idle now" from "all succeeded"; gate actions on no active/queued work and no blocked/quota-paused state (and define success criteria explicitly).

### C4. [High] Torrent restart races detach/delete and leaves stale progress state
- **Evidence:** `crates/engine/src/manager.rs:1054-1105` (async remove + immediate queue/pump/reset incomplete).
- **Impact:** New run can conflict with old session removal; stale bytes/progress/quota counters may persist/show.
- **Fix:** Sequence restart (cancel -> await detach/remove -> reset record+progress+meters -> queue/pump).

### C5. [High] Live torrent file-selection update mutates task-owned status/progress
- **Evidence:** `crates/engine/src/manager.rs:526-559,1326-1403,1546-1630`.
- **Impact:** Record/task divergence (completed/paused state while task active), inconsistent persisted totals/progress.
- **Fix:** Only apply selection changes via synchronized path; do not mark completed while active task owns state.

### C6. [Medium] `discard()` does not detach torrent session
- **Evidence:** `crates/engine/src/manager.rs:740-767` vs `remove()` `666-694`.
- **Impact:** Discarded torrent may keep running/seeding with no manager record.
- **Fix:** Detach torrent session before cleanup (define delete semantics).

### C7. [Medium] `retarget()` can break resume for running non-`work_stem` downloads
- **Evidence:** `crates/engine/src/manager.rs:900-937`; `crates/engine/src/model.rs:268-317`.
- **Impact:** Persisted temp/part paths diverge from actual in-use files; restart may lose resume progress.
- **Fix:** Restrict retarget during active download or atomically move temp artifacts and update path-bearing fields.

### C8. [Medium] `move_file()` torrent detach/copy-remove is not atomic
- **Evidence:** `crates/engine/src/manager.rs:770-801`.
- **Impact:** Move may fail due to active session; or duplicate files + stale record path on partial failure.
- **Fix:** Await detach for torrents; use atomic copy-to-temp+rename and only update record after successful move.

### C9. [Medium] `change_target()` rollback incomplete for multi-file moves
- **Evidence:** `crates/engine/src/manager.rs:870-895`.
- **Impact:** Temp artifacts split across locations after partial failure; resume/cleanup can miss data.
- **Fix:** Preflight + rollback journal / staged commit.

### C10. [Medium] HTTP resume lacks range/content validation and local consistency checks
- **Evidence:** `crates/engine/src/http_download.rs:100-124,254-321`; `crates/engine/src/segments.rs`.
- **Impact:** Wrong range response or truncated part file can corrupt output silently.
- **Fix:** Validate `Content-Range` against requested range/total; validate local part size/segment invariants before resume.

### C11. [Medium] Network operations can hang indefinitely (missing timeouts/cancel-aware waits)
- **Evidence:** `crates/engine/src/http.rs:99-126,191-224`; `crates/engine/src/http_download.rs:268-287`; `crates/engine/src/hls.rs:47-60,145-165,193-224`.
- **Impact:** Stalled DNS/TLS/body reads can hang probe/download/fetch; cancel may not take effect promptly.
- **Fix:** Add read/request timeouts and cancel-aware waits; bound playlist/key fetch sizes.

### C12. [Medium] Progress-reset retry loop can run forever
- **Evidence:** `crates/engine/src/http_download.rs:209-251`.
- **Impact:** Broken server that makes partial progress can cause infinite retries.
- **Fix:** Add total retry budget / wall-clock budget independent of progress.

### C13. [Medium] Download list persistence has race/durability gaps
- **Evidence:** `crates/engine/src/store.rs:7-26`; `crates/engine/src/manager.rs:1888-1890,1130-1144`.
- **Impact:** Concurrent saves can interleave (same temp filename), state loss/corruption on crash.
- **Fix:** Serialize saves, unique temp file, fsync temp + rename + best-effort dir fsync.

### C14. [Low/Medium] Stale runtime counters/IDs (quota/progress drift)
- **Evidence:** `crates/engine/src/manager.rs:666-767,1054-1105,1842-1944`.
- **Impact:** Over-counted quota after restart, stale `quota_paused` IDs.
- **Fix:** Centralize runtime-counter reset and prune quota-paused IDs on remove/discard.

---

## D. App Shell / Platform / Integration

### D1. [High] `notify_existing()` treats any HTTP 200 as Batiie instance
- **Evidence:** `crates/app/src/api.rs:139-157`; used by `crates/app/src/main.rs:33-41`.
- **Impact:** Port collision with unrelated localhost service can make app exit and forward requests to wrong service.
- **Fix:** Require validated Batiie response body/marker for the endpoint, not generic 200.

### D2. [High] Port bind failure fallback allows concurrent instances / disables extension API
- **Evidence:** `crates/app/src/main.rs:33-41,119-127`.
- **Impact:** Two instances may run against same data dir; extension API silently unavailable.
- **Fix:** Use independent single-instance lock or fail loudly on unconfirmed port collision.

### D3. [High] Windows browser-fallback mode lacks Win32 message pump for tray
- **Evidence:** `crates/app/src/shell.rs:35-69`; tray implementation `crates/app/src/tray.rs:29-99`.
- **Impact:** Tray can become unresponsive; `--background` fallback may leave orphan invisible process.
- **Fix:** Pump Win32 messages in fallback mode on tray thread.

### D4. [Medium] Hide action hides window without tray recovery guarantee
- **Evidence:** `crates/app/src/web/actions/mod.rs:227-233`; `crates/app/src/shell.rs:196-197,249-257`.
- **Impact:** Window can become hidden with no restore path when tray unavailable.
- **Fix:** Gate hide by tray-available/close-to-tray capability and centralize behavior.

### D5. [Medium] Main-window hidden state desync across restore paths
- **Evidence:** `crates/app/src/web/actions/mod.rs:227-230,357-386`; `crates/app/src/web/actions/bridge.rs:138-146,199-201`; `crates/app/src/web/grab.rs:168-170`; `crates/app/src/shell.rs:191-198,249-257`.
- **Impact:** Stale internal hidden state (future logic/UI footgun).
- **Fix:** Centralize show/hide state transition.

### D6. [Medium] Stale `ForceClose` timer can close reopened dialog window
- **Evidence:** `crates/app/src/shell.rs:236-247,401-411`.
- **Impact:** Newly reopened dialog with same label may be closed unexpectedly.
- **Fix:** Generation/token per opened slot; ignore stale force-close.

### D7. [Medium] `--background` first-instance suppresses explicit torrent/magnet arg handling
- **Evidence:** `crates/app/src/main.rs:30,135-141`.
- **Impact:** User-requested open/add action is ignored on first background launch.
- **Fix:** Do not suppress explicit torrent/magnet arg processing.

### D8. [Medium] Autostart migration re-enables autostart unconditionally
- **Evidence:** `crates/app/src/autostart.rs:33-44,100-108`.
- **Impact:** Users who disabled autostart may have it silently re-enabled after migration.
- **Fix:** Preserve prior enabled state; only migrate when appropriate.

### D9. [Medium] Linux sound playback leaks zombie processes
- **Evidence:** `crates/app/src/sound.rs:33-52`.
- **Impact:** Defunct processes accumulate over long sessions.
- **Fix:** Reap child processes (`wait` in reaper thread) or detach properly.

### D10. [Low] Linux ffplay fallback uses obsolete `-nodsp`
- **Evidence:** `crates/app/src/sound.rs:44-49`.
- **Impact:** Silent sound fallback failure on ffplay-only systems.
- **Fix:** Remove `-nodsp` and handle fallback on quick failure.

### D11. [Low] Windows async `PlaySoundW` uses stack buffer lifetime-risk pattern
- **Evidence:** `crates/app/src/sound.rs:18-23`.
- **Impact:** Potential unreliable/UB-prone async playback behavior.
- **Fix:** Play synchronously on worker thread or keep buffer alive until completion.

### D12. [Low] Browser-fallback/test mode drops windowed dialog `ShellCmd::Open` for `/w/dlg/*`
- **Evidence:** `crates/app/src/shell.rs:13-23,46-49`; `crates/app/src/main.rs:99-102`; `crates/app/src/web/windows.rs:122-137`.
- **Impact:** Dialogs can be lost in fallback/fake-windowed test mode.
- **Fix:** Open `/w/dlg/*` in browser fallback or keep `windowed=false` unless native shell active.

### D13. [Low] Tray labels/tooltips hardcoded English
- **Evidence:** `crates/app/src/tray.rs:31-39,54,68,143-178`.
- **Impact:** Inconsistent localization.
- **Fix:** Use i18n keys; update/rebuild tray text on language changes if supported.

### D14. [Low] `first_run_dialogs()` settings updates race with background tasks
- **Evidence:** `crates/app/src/web/misc/mod.rs:9-30`; startup sequence in `crates/app/src/main.rs:119-141`.
- **Impact:** Startup settings mutations can overwrite concurrent changes.
- **Fix:** Collapse into one atomic settings update.

### D15. [Low] Extension magnet handling case-sensitive in one path
- **Evidence:** `crates/app/src/web/actions/bridge.rs:161-164` vs `:206-215`.
- **Impact:** Uppercase `MAGNET:` URLs may bypass torrent flow.
- **Fix:** Case-insensitive magnet prefix check in `handle_api()`.

---

## E. Extension / Build / Config Consistency

### E1. [High] Extension popup JS references missing DOM nodes
- **Evidence:** `extension/popup.js:41,51-56,61,76`; `extension/popup.html` has no `#status`, `#media-count`, `#sizes` controls.
- **Impact:** Popup init/render can throw; media list/status UI broken.
- **Fix:** Reconcile popup HTML/JS IDs and responsibilities (or guard missing nodes).
- **Status (2026-12-30):** Fixed. `popup.html` now includes `#status`, `#media-count`, and `#sizes` controls (matching existing CSS/JS contract), and `popup.js` guards missing nodes during init/render.

### E2. [Medium] Linux tarball README runtime deps mismatch actual WebKit/GTK stack
- **Evidence:** `build-linux.sh:8-13,135-143` vs CI/workflow deps and actual Tauri/wry-webkit stack.
- **Impact:** Users install wrong packages; app fails to launch.
- **Fix:** Update README text to match real runtime deps.
- **Status (2026-12-30):** Fixed. Linux tarball README now lists the actual WebKitGTK 4.1 + GTK 3 runtime stack (and appindicator/portal) consistent with build/CI.

### E3. [Medium] Windows local build emits `version.json` incompatible with updater signature contract
- **Evidence:** `build-windows.ps1:230-233` writes unsigned schema; CI signs (`.github/workflows/build.yml:143-152`); updater requires signature (`crates/engine/src/selfupdate.rs:39-47,109-146`).
- **Impact:** Manually published local build update metadata will be rejected by updater.
- **Fix:** Align local script output with signed schema (or mark dev-only/non-release clearly).
- **Status (2026-12-30):** Fixed (safe/guarded). Local build now emits `version.json` with the same schema shape including `sig` (empty when no `UPDATE_SIGNING_KEY`), prints an explicit LOCAL/UNSIGNED warning, and will sign when `UPDATE_SIGNING_KEY` is available. CI remains the canonical source of published release manifests.

### E4. [Low] Duplicate clear-handler in win.js (also listed as A6)
- **Evidence:** `crates/app/assets/web/win.js:143-155`.
- **Impact:** Duplicate side effects.
- **Fix:** Remove duplicate.

### E5. [Low] Unused embedded/served web assets
- **Evidence:** `crates/app/src/web/assets.rs:14-15,31-36` embeds/serves `icon.png` and `logo.png` without UI references.
- **Impact:** Dead binary/maintenance surface.
- **Fix:** Remove or wire intentionally.
- **Status (2026-12-30):** Fixed. Removed unused `icon.png`/`logo.png` embeds and `/static` route mappings from `assets.rs` (no UI/runtime references found).

### E6. [Low] Version coupling drift (app 2.6.0 vs extension 2.0.1) — intentional but easy to break
- **Evidence:** workspace `Cargo.toml` app version 2.6.0; `extension/manifest*.json` 2.0.1; API exposes both (`crates/app/src/api.rs`).
- **Impact:** Release confusion/regressions if not managed.
- **Fix:** Document policy in release checklist (or automate validation).
- **Status (2026-12-30):** Documented (no version bumps).

#### Version coupling policy (app vs browser extension)
- The **app** version (`Cargo.toml` workspace version, emitted as `version` in `/ping` and release metadata) and the **browser extension** version (`extension/manifest.json` + `extension/manifest.firefox.json`, emitted as `ext`) are **independent** version tracks.
- Do **not** bump extension manifests just because the app version changes. Bump extension manifest versions only when extension package contents/behavior change and a store/reload/update rollout is intended.
- When extension files change for a release, keep `manifest.json` and `manifest.firefox.json` versions in sync with each other, update the Firefox signed-XPI/update metadata flow as needed, and verify the app still serves/advertises the expected `ext` version.
- Release checklist: confirm app version, extension version(s), and `version.json`/Firefox update artifacts are intentional before publishing (CI signs the canonical Windows update manifest).

---

## Fix Plan (swarm)

- **Fix-UI:** A1-A9, B6/B7 UI-side pieces (menus/page/js/css/win/ui)
- **Fix-Web:** B1-B8 (actions/add/batch/info/torrent/progress/update/settings/menus handlers as needed)
- **Fix-Engine:** C1-C14
- **Fix-Platform:** D1-D15 + guard/events integration
- **Fix-Ext/Build:** E1-E6

All fixes should be verified with `cargo check -p batiie-engine` and `cargo check -p batiie` (and targeted tests where relevant).
