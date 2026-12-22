# Batiie: English-first refinement plan

## Scope and confidence

This is a proposed product and engineering plan, not an implementation or a record of completed fixes.

Reviewed the application’s server-rendered UI, route handlers, main-window and child-window JavaScript, shared styles, relevant state/configuration, and current documentation. Coverage includes the shell, list, menus, selection, add/duplicate handling, batch links, torrents, playlists, site grabber, settings, categories, queues/scheduler, progress/properties/completion, browser setup, search, import/export, help, and update status.

Findings described as current behavior are supported by source. No complete native-window click-through, accessibility assessment with assistive technology, or performance benchmark was performed for this audit. Layout suggestions remain proposals until verified in the real Windows/WebView2 surface and browser fallback. Performance opportunities below are source-level costs, not measured slowdowns or promised gains. Line references describe the inspected source and will move as implementation proceeds.

English comes first. Do not spend this pass translating or redesigning the localization system. Keep the existing `t(...)` path; reconcile changed English messages with other languages after the English flows are accepted.

## 1. Recommended direction

Make Batiie a calm download list with contextual actions, rather than a wall of equally prominent tools.

1. Correct misleading behavior before changing appearance.
2. Keep common actions visible; put specialist tools one clear level deeper.
3. Preserve capabilities, keyboard shortcuts, saved downloads, and user customizations. Moving an action is not removing the feature.
4. Use accurate verbs: pause, remove from list, delete files, move file, and stop a queue are different operations.
5. Show useful state and recovery next to the relevant item, instead of opening another alert for every outcome.
6. Keep Rust, Maud, HTMX, and the native shell. No SPA rewrite, new component framework, command palette, or speculative engine rewrite.

Some redundancy is useful: a command may legitimately exist in a menu, context menu, and shortcut. The problem is excessive prominence and inconsistent behavior, not duplication by itself.

## 2. Correctness and trust issues to address first

| Priority | Current behavior and evidence | Planned correction | Required proof |
|---|---|---|---|
| P0 | Enter posts `/act/activate` without an ID; the handler returns without activating anything when the ID is absent. `crates/app/assets/web/app.js:319`; `crates/app/src/web/actions.rs:468`. | Resolve the focused download explicitly, with a single selection/focus contract. Scope list shortcuts so they do not hijack focused menu/button controls. | Enter on active, paused, failed, and completed items; no selection; text fields; menus; configured activation behavior. |
| P0 | Duplicate replacement removes the old download with file deletion before creating its replacement, using a fixed delay. The destructive choice can be remembered. `crates/app/src/web/add.rs:597`; `crates/app/src/web/add.rs:656`. | Make keeping both the safe default. Separate destructive replacement, identify the affected path, and make replacement completion-aware. A failed replacement must not silently destroy the only good copy. | Existing completed/running/paused item; cancel; removal failure; replacement creation failure; remembered safe preferences. |
| P0 | When early downloading is enabled, opening Add can start a hidden download. Closing/cancelling discards it; retarget failure can still close the form and continue. `crates/app/src/web/add.rs:105`; `crates/app/src/web/add.rs:182`; `crates/app/src/web/add.rs:513`. | Default new interactions to metadata-only preparation until confirmation. Preserve existing preferences initially, but disclose early transfer/discard state when enabled. Keep the form and recovery available if destination changes fail. | Cancel/X/Escape before and after early completion; changed URL; invalid destination; add-to-queue; no unexpected loss of an early completed file. |
| P0 | Playlist results remain stored while the visible source URL can change; submission uses stored selections rather than the displayed source. Torrent confirmation also relies on stored resolved metadata. `crates/app/src/web/playlist.rs:93`; `crates/app/src/web/playlist.rs:200`; `crates/app/src/web/torrent.rs:341`. | Bind results to source and request generation. Mark them stale when the source changes; prevent stale/unresolved submission. Preserve manually chosen destinations when metadata arrives. | Load A, edit to B, submit; reopen with another clipboard URL; delayed responses arriving out of order; folder edits during loading. |
| P0 | Full `.ef2` exports include cookies and request metadata without a privacy explanation in the export choice. `crates/app/src/web/info.rs:717`; `crates/app/src/web/info.rs:748`. | Make links-only sharing the safe choice. Explain full-export contents; require explicit opt-in to include sensitive session metadata. Do not expose those values in UI diagnostics. | Authenticated-item export; links-only export; full export with/without session metadata; interoperable import. |
| P1 | The progress window’s Cancel pauses and closes; X is also wired to that endpoint. Hide closes without pausing. `crates/app/src/web/progress.rs:180`; `crates/app/src/web/progress.rs:192`; `crates/app/src/web/progress.rs:249`. | Make window dismissal non-mutating. Keep Pause explicit. If a cancel/discard feature is offered, label its effect and confirm any data deletion. Define Escape consistently rather than assuming it already works in every child window. | Button, native X, Escape, and background transfer state; partial files retained unless deletion was explicitly requested. |
| P1 | Completion controls in a single download’s progress window save global completion-dialog/force-shutdown settings. `crates/app/src/web/progress.rs:213`; `crates/app/src/web/progress.rs:259`. | Keep app-wide preferences in Settings. Keep per-download completion behavior local and clearly scoped. | Change one item, finish another, restart; global and local settings remain independent. |
| P1 | Clearing remembered category folders persists immediately despite the surrounding Settings Save/Cancel flow. `crates/app/src/web/settings.rs:221`; `crates/app/src/web/settings.rs:597`. | Stage it until Save, or expose it as an explicit immediate reset with confirmation. Prefer staged edits for this dialog. | Reset then Cancel/X; reset then Save; persistence failure. |
| P1 | The grabber’s result filter reuses crawl-template labels, but its last option is interpreted as web pages. Hidden selections and matches beyond the rendered row cap can still be downloaded. `crates/app/src/web/grab.rs:82`; `crates/app/src/web/grab.rs:106`; `crates/app/src/web/grab.rs:185`; `crates/app/src/web/grab.rs:370`. | Separate option definitions; expose selection scope and hidden selected counts; make bulk-action scope explicit. | Each type option; select images then filter to audio; more than 1,500 matches; clear matching versus clear all. |

P0 means fix before the refinement release, not a claim that the app was runtime-tested during this audit.

## 3. Main window: what to keep, merge, move, and remove

### Primary action area

Recommended default:

- One **Add download** split control, not separate top-level Add URL / Add Batch / Add Torrent / Paste / Playlist buttons.
- **Resume** and **Pause** for eligible selected downloads. Keep both available for mixed selections; do not force an ambiguous single toggle.
- A selected-count/action area with **Remove from list** and **More**.
- One search field, always easy to reach.

Keep specialist entry points in the Add menu: multiple links, torrent file, playlist, and numbered-link pattern. Pasting into Add should detect a URL, magnet/info hash, or several links locally and lead to the appropriate existing flow. A website crawler is a specialist tool, not another mandatory step in normal Add.

Remove these from the always-visible toolbar, not from the application:

- Paste as its own peer to Add; preserve Ctrl+V and a paste affordance inside Add.
- Stop All, Delete Done, and Clean Missing; put bulk/history maintenance under Downloads.
- Options and Scheduler; expose Settings under Tools and queue/schedule management from the Queues section.
- Speed limiter as another large toolbar button; retain one compact status control that opens the relevant settings.
- Grabber and Playlist as large peer buttons; keep website collection under Tools and playlist acquisition under Add.

Evidence: sixteen action calls are currently rendered in `crates/app/src/web/page.rs:338`; several repeat in `crates/app/src/web/menus.rs:91` and `crates/app/src/web/menus.rs:122`. The toolbar is a horizontally overflowing, scrollbar-hidden strip: `crates/app/assets/web/app.css:48`.

Use one overflow menu if space is insufficient. Do not depend on invisible horizontal scrolling to reveal essential commands.

### Menus

Use **File / Downloads / Tools / View / Help** with clear ownership:

- File: add/import/export and exit.
- Downloads: selection actions, pause/resume all, history cleanup, global completion behavior.
- Tools: queues/schedules, website file collection, browser integration, Settings.
- View: columns, density, sidebar visibility, sorting.
- Help: shortcuts, updates, tips, About.

Context menus remain a full, state-aware alternative. Keep familiar shortcuts. When moving a command, also update its help text and tips; do not leave stale navigation instructions.

### Sidebar and filters

Replace repeated category subtrees under All / Unfinished / Finished with:

- A compact status-filter group.
- One collapsible Categories group.
- One Queues group, including a visible manage/add affordance.

Allow status and category to combine, showing active filter chips and a clear reset action. Preserve named queues; do not expose only numeric Q identifiers to users. Use real keyboard-focusable controls rather than click-only `div` elements pretending to be a tree.

Evidence: repeated category rendering and click-only sidebar controls in `crates/app/src/web/page.rs:375`–`crates/app/src/web/page.rs:450`.

### Download list

Recommended fresh-install columns: name, status/progress, size, speed, and time remaining. A compact status/progress cell can replace duplicate percentage/status/progress presentation in the default layout. Keep queue, timestamps, description, source, and destination available through Columns and Details.

Do not reset existing users’ saved column layouts. Offer an explicit reset to the new default.

Keep two useful row actions: the state-specific primary action and Open folder. Make them available on keyboard focus as well as hover, give them stable accessible names, and keep quick actions separate from selection gestures.

Selection needs a complete contract: click, Ctrl/Command toggle, Shift range, Ctrl+A in the current view, blank-space clear, context-click preservation, reverse drag, additive drag, cancellation, edge auto-scroll, and a truthful selected count. The current drag box is viewport-bound and has no edge scrolling: `crates/app/assets/web/app.js:197`–`crates/app/assets/web/app.js:275`.

Live updates must not erase an in-progress selection preview or steal focus. Validate this with actual SSE updates rather than only a static fixture.

## 4. File availability and cleanup

The recently added Clean Missing button should not remain a permanent primary toolbar command.

Recommended behavior:

1. Preserve download history when a file is moved/deleted; do not silently prune it.
2. Track file availability separately from transfer status: present, missing, or location unavailable/unknown.
3. Show an actionable availability message in the row/details surface, with Locate file, Remove from list, and Download again where appropriate.
4. Recheck through explicit Refresh, on meaningful focus/reopen events, or a bounded background scan. Do not perform synchronous filesystem checks for every row every SSE tick.
5. Group history cleanup commands together; show candidate counts after scanning and recheck immediately before applying.
6. Do not classify permission errors, unavailable network shares, or disconnected drives as confirmed file deletion.

The current cleanup code checks only Completed paths that return `Ok(false)`, confirms, and rechecks before list removal: `crates/app/src/web/actions.rs:361`; `crates/app/src/web/actions.rs:412`; `crates/app/src/web/actions.rs:628`. Preserve those safety properties. Do not promise Undo for unfinished removals after temporary data has been destroyed. Undo can be added to completed-history removal only when its metadata can genuinely be restored without touching files.

## 5. Acquisition workflows

| Component | Keep | Refine / merge / add | Evidence |
|---|---|---|---|
| Single download | URL, useful metadata, editable destination, queue option, advanced authentication/connections | Metadata-only preparation by default; fewer initial fields; move note, category defaults, and connections into Advanced. Fetch details after an intentional paste/Enter action; separate metadata loading from starting a transfer. | `crates/app/src/web/add.rs:325`–`crates/app/src/web/add.rs:374` |
| Queue choice | Immediate transfer and adding for later are both valid | Use the same decision pattern across sources. Either retain chosen queue membership when starting now, or show the selector only for queue mode. Do not silently ignore a visible setting. | `crates/app/src/web/add.rs:492`; `crates/app/src/web/torrent.rs:364` |
| Duplicate link | Existing-download detection and numbered copies | State-specific existing-item action; destructive replacement separated from routine choices; action-specific confirmation buttons. | `crates/app/src/web/add.rs:633` |
| Multiple links | Paste/list input and numbered patterns | Review valid, invalid, repeated, and already-listed counts. Do not silently drop lines. Offer intentional duplicate handling. Keep numbered patterns as a secondary mode. | `crates/app/src/web/actions.rs:793`; `crates/app/src/web/batch.rs:177` |
| Pattern generator | Numeric/letter ranges and padding | Validate entire letter boundaries; hide padding in letter mode; summarize without expanding all URLs; guarantee preview/submission agreement. | `crates/app/src/web/batch.rs:31`–`crates/app/src/web/batch.rs:83` |
| Torrent | Browse/drop, magnet input, metadata, selective files | Auto-detect pasted source type; preserve text on unsuccessful paste; distinguish invalid, missing, unreadable, resolving, and failed states. Store imported metadata under collision-safe identities, not just the original basename. | `crates/app/src/web/torrent.rs:66`; `crates/app/src/web/torrent.rs:239`; `crates/app/src/web/torrent.rs:277` |
| Playlist | Quality, numbering, selective entries, simultaneous-download limit | Bind results to source; preserve user-edited folder; show count in the submit action; make new-queue creation visible. | `crates/app/src/web/playlist.rs:93`–`crates/app/src/web/playlist.rs:131`; `crates/app/src/web/playlist.rs:216` |
| Website collection | Search/type filters and controlled crawl scope | One stateful Explore/Stop control; show Stopped versus Completed versus Failed/Limit reached when supported; explicit hidden-selection counts; disclose duplicate skips; move depth/concurrency into Advanced without hiding cross-site scope. | `crates/app/src/web/grab.rs:198`; `crates/app/src/web/grab.rs:283`; `crates/app/src/web/grab.rs:306`; `crates/app/src/web/grab.rs:384` |

Starting a selected queue can start pre-existing items, not only newly added ones. The form and confirmation summary must say so. Do not silently change that behavior while unifying the UI.

## 6. Details, completion, settings, and supporting surfaces

### Progress and properties

Move toward one **Download details** surface with Overview, Files when relevant, and Advanced settings. Avoid forcing a new top-level window for every inspection. Preserve an explicit detached-window option for users who need separate monitors/workspaces; do not remove native-window support in the first cleanup pass.

- Put live progress and errors in Overview.
- Show transfer-specific limits/completion behavior without changing app-wide defaults.
- Keep Open file/Open folder adjacent to the real file location.
- Make moving a completed file an explicit action; changing a destination must say whether an existing file will move. Current Properties changes both active targets and completed-file locations through one Save To field: `crates/app/src/web/info.rs:106`; `crates/app/src/web/info.rs:153`.
- Use inline retry/recovery first. Retain technical error details in a disclosure with a copy action.

Prefer a non-blocking completion notification with Open file/Open folder over a forced always-on-top completion dialog. Preserve the current notification preference while introducing the new default deliberately. Current add/completion windows are configured to open on top under the pointer: `crates/app/src/web/windows.rs:46`; `crates/app/src/web/windows.rs:70`.

### Settings

Consolidate ten tabs into six sections: **General**, **Downloads & folders**, **Browser integration**, **Network & limits**, **Notifications**, and **Appearance**. Put specialist controls in Advanced disclosures within their owning section, not a second catch-all settings system.

- Browser capture/file types/exclusions belong together.
- Connection counts, proxy, server exceptions, torrent limits, and global limiter belong in Network & limits.
- Download/progress/completion window preferences and sounds belong in Notifications.
- Folder rules and remembered category locations belong together.
- Keep HTTP/site authentication clearly named and scoped.
- Use Save changes/Cancel for staged forms; label immediately applied controls explicitly. Never mix silent persistence into an otherwise cancellable form.
- Validate conflicting browser modifier choices rather than saving contradictory policies.
- Use real tab/navigation semantics and preserve focus after HTMX swaps.

Evidence: settings structure and ten-tab form in `crates/app/src/web/settings.rs:68`; `crates/app/src/web/settings.rs:166`. Browser modifier fields in `crates/app/src/web/settings.rs:199`.

### Queues and schedules

Keep queues as a useful capability, but treat scheduling as part of queue management rather than another global peer button.

- Put basic queue name, concurrency, and files first; show Schedule when needed.
- Summarize the next scheduled run and any stop/completion action in readable English, including the applicable local time context.
- Do not confuse removing membership with deleting a download or file.
- Disable reorder/remove controls with no selection; explain empty queues inline.
- Make Save and Start effects distinct; switching queue/pane must not silently lose uncommitted edits.

Evidence: `crates/app/src/web/sched.rs:54`–`crates/app/src/web/sched.rs:154`; membership removal only calls `set_queue(id, None)` at `crates/app/src/web/sched.rs:333`.

### Search

Unify Filter and Find around the existing search field. Ctrl+F should focus it. Keep advanced matching and source-field options in a small disclosure; preserve F3 result navigation where useful. Make current-view versus all-downloads scope explicit.

The current filter matches name/URL/description, while Find adds other source fields and can switch to All: `crates/app/src/web/page.rs:119`; `crates/app/src/web/info.rs:292`. Merging must preserve useful capabilities rather than merely deleting the Find dialog.

### Import/export, browser setup, help, and updates

- Import: review/add/skipped-invalid/skipped-duplicate summary, with links-only and full-list formats clearly distinguished.
- Browser setup: name the actual browser/action; provide a fallback when opening a store/setup page fails; retain manual folder setup for supported cases. Do not claim installation succeeded merely because a page opened.
- Help/About: keep version, support, attribution, license, and real release information. Replace first-run tip/splash interruptions with useful empty-state onboarding; retain tips on demand.
- Remove stale or unmeasured claims from tips/release copy. Current copy promises almost no idle work with thousands of downloads without measurements from this audit: `crates/app/src/web/info.rs:499`.
- Updates: show checking/downloading/ready/waiting/error state and an install handoff. Keep existing verification and update protections intact. The current automatic path can prepare/install without a matching visible status: `crates/app/src/web/update.rs:57`–`crates/app/src/web/update.rs:89`.

## 7. English copy and typing rules

Use sentence case, direct verbs, and one term per concept. Humanized means clear and helpful—not chatty, cute, or filled with exclamation marks. Use ellipses for actions that open another decision, not every command.

| Current wording | Proposed English | Context |
|---|---|---|
| Download File Info | Add download | New-download dialog |
| Add URL | Add download | General entry point |
| Start Download | Download now | Explicit immediate transfer |
| Download Later | Add to queue | Deferred transfer; show chosen queue |
| Stop download | Pause download | Retains resumable data |
| Delete / Remove | Remove from list | When downloaded files are retained |
| Delete Done | Remove completed entries… | History cleanup |
| Clean Missing | Remove missing entries… | History cleanup, not disk cleanup |
| Delete from queue | Remove from queue | Membership only |
| Wildcard size | Number padding | Pattern generation |
| Files at the same time | Simultaneous downloads | Concurrency |
| Check all / Uncheck all | Select all / Clear selection | Qualify matching/visible scope where needed |
| Use authorization | HTTP authentication | Advanced server login |
| Save To / Save As | Save as, or File location | Match whether editing a destination or inspecting an existing file |
| The file is not there any more | File not found at this location. It may have been moved or deleted. | Confirmed missing path, not inaccessible storage |
| Check the videos you want first | Select at least one video to continue. | Actionable validation |
| No valid http:// or https:// links | Enter at least one HTTP or HTTPS link. | Include rejected-line details in batch flows |
| From must be smaller than To | End must be greater than or equal to start. | Matches the generator’s allowed equal-boundary behavior |
| OK | Save changes / Add downloads / Remove entries / Replace file | Use the operation’s verb |
| Don't show this again | Show completion notifications for all downloads | Positive wording with explicit global scope; keep this preference in Settings |

Typing behavior:

- Preserve entered text, caret position, custom destination, filter, and selection while async metadata changes.
- Do not clear a valid field because clipboard access failed.
- Distinguish checking details, resolving metadata, adding, downloading, and saving; show feedback on the actual action.
- Disable repeated submission while an operation is pending; show a recovery action on failure.
- Keep errors near the affected field, with the input intact. Do not close a form before its save/move operation succeeds.
- Keep paths, URLs, and technical values selectable/copyable. Spellcheck is appropriate for freeform notes, not paths or identifiers.
- Use natural singular/plural summaries rather than `file(s)` and show actionable counts, including skipped entries.

## 8. Performance and maintainability plan

Do not increase connection counts or claim faster downloads as part of UI cleanup. Preserve the current row fingerprints, HTMX partial updates, local-only server, and content-visibility optimization. Improve measured work rather than replacing functioning architecture.

| Source-level cost / risk | Proposed change | Focused verification |
|---|---|---|
| Each main SSE connection calls the full diff every 250 ms while changing, then every second after quiet periods. `crates/app/src/web/mod.rs:246`–`crates/app/src/web/mod.rs:269`. | Separate structural/configuration changes from live transfer telemetry. Avoid recomputing unchanged chrome; suspend visual-only polling in hidden/minimized surfaces, waking immediately on return. Do not pause the download engine. | Small idle/active fixtures and one versus several windows; record update work, payload bytes, and wake-up correctness. |
| `snap` clones all download views, clones shown views again, and validates selection with nested scans. Search lowercases the query per row. `crates/app/src/web/page.rs:119`; `crates/app/src/web/page.rs:146`. | Use one render snapshot with shown IDs/indices; precompute normalized search once; use membership sets where repeated lookup warrants them. Keep ordering explicit. | Filter/sort/selection tests, including select-all; scaled fixture allocation/time comparison. |
| String sort keys allocate lowercased text during key extraction; destination sorting builds paths. `crates/app/src/web/page.rs:94`. | Cache expensive sort keys for one sort; invalidate only for fields that affect the chosen order. Do not cache values indefinitely without a correctness contract. | Stable expected ordering, equal keys, changing telemetry sorts, and small sort benchmarks. |
| `diff` constructs fresh maps and clones unchanged HTML row strings before replacing the old cache. `crates/app/src/web/page.rs:582`–`crates/app/src/web/page.rs:616`. | Update/reuse cached row entries in place; render changed rows and full-list contents only when needed. Compute shared counters once per snapshot. | No-op diff produces no update; one changed row; reorder; add/remove; empty list; column changes. |
| Column invalidation compares against a header cache already updated earlier in the same diff. `crates/app/src/web/page.rs:548`; `crates/app/src/web/page.rs:604`. | Verify settings-only column changes first; retain the old layout signature until deciding whether list-level grid properties need updating. This is an identified invalidation risk, not a runtime-confirmed defect. | Reset columns, hide/show, reorder, and width changes through every entry point, not just live pointer resizing. |
| Speed-history cleanup searches the views for every history ID. `crates/app/src/web/misc.rs:54`. | Build current eligible IDs once per sample rather than nested scans. Retain bounded histories and pause/resume continuity. | Running/paused/completed/removed transitions; small many-entry fixture. |
| Pattern preview expands up to 10,000 URLs merely to display a few examples. `crates/app/src/web/batch.rs:31`–`crates/app/src/web/batch.rs:83`. | Calculate count/endpoints directly; expand only at confirmed submission. | Numeric and letter edges, limits, padding, preview/submission equality. |
| Grabber polling can replace the whole result list every 500 ms. `crates/app/src/web/grab.rs:129`; `crates/app/src/web/grab.rs:318`. | Incremental result updates and bounded/paged rendering; preserve scroll/focus/checks. Add virtualization only if measured rendering still needs it. | Incoming results during selection/filtering; small payload/rendering comparison; selection beyond one page. |
| Dialog utilities are copied between `app.js` and `win.js`; styling has base rules plus later override layers. `crates/app/assets/web/win.js:57`; `crates/app/assets/web/app.css:621`. | Extract only genuinely shared dialog behavior; keep native lifecycle code separate. Consolidate superseded CSS rules after visual verification instead of adding another override block. | Native child windows and browser modal fallback both behave correctly; visual comparison at compact/default/scaled text sizes. |

No new dependency is justified yet. Prefer small render models and shared action metadata over a generic component/configuration framework. Centralize labels, enabled-state logic, and scope for actions reused across toolbar/context/menu, while preserving their different presentation needs.

## 9. Implementation sequence and acceptance gates

### Phase 1 — Trust and interaction correctness

Implement the P0/P1 lifecycle, source-binding, privacy, keyboard-activation, and settings-scope corrections above before moving buttons. Add regressions for the demonstrated edge cases. Make completion, removal, file deletion, and window dismissal contracts explicit.

Gate: inputs stay intact on failures; no surprising file deletion or global-setting change; the selected source and selected download are the ones acted on.

### Phase 2 — Lean shell and complete list interaction

Simplify the toolbar/menus/sidebar, introduce consistent action names, unify search scope, finish selection/keyboard behavior, and add file-availability feedback. Keep rare features reachable and preserve custom columns/preferences.

Gate: add, pause/resume, search, select, inspect, open, and remove can all be completed with mouse and keyboard at compact and normal window sizes, without hidden horizontal toolbar hunting. Missing files have an honest recovery path.

### Phase 3 — Consistent acquisition and details flows

Refine the source-specific add forms, batch review, torrent errors, playlist selection, and website collection. Introduce a coherent details surface and explicit queue behavior. Preserve the ability to detach where useful.

Gate: one coherent now-versus-queue choice; no stale async results; hidden selections and skipped entries are disclosed; native windows and browser fallback agree on outcomes.

### Phase 4 — Settings, secondary surfaces, and visual/copy consolidation

Reorganize settings, clarify queue scheduling, reduce completion/first-run interruptions, improve import/export and browser setup recovery, expose update status, and consolidate the existing visual rules. Audit all English messages and help references against actual behavior.

Gate: Save/Cancel is truthful; advanced capabilities remain reachable; focus/semantics are correct; no outdated or unverified product claims remain in reviewed surfaces.

### Phase 5 — Measured performance changes and release validation

Apply the targeted rendering/allocation improvements using small isolated fixtures and before/after measurements. Keep changes that improve work without worsening correctness or memory ownership. Avoid whole-engine optimization under this UI project.

Gate: report actual measurements and focused test results, not an adjective such as “optimized.” Validate the real app UI after the final implementation changes. Only then reconcile the accepted English messages with other languages.

## 10. Release verification matrix

These are future acceptance checks, not checks executed for this document.

- Item states: queued, connecting, downloading, merging, paused, failed, completed, and torrent metadata checking/seeding where applicable.
- File state: present, moved, deleted, restored before cleanup confirmation, permission denied, disconnected drive, unavailable share.
- Selection: one, none, mixed states, all matching, filtered, reverse range, additive drag, drag cancellation, drag across scroll edges, context-click, keyboard focus during live updates.
- Async sources: A/B request race, edit during load, close/reopen, invalid/empty clipboard, metadata failure, user-edited save path, repeated submit.
- Destructive transitions: duplicate replacement failure, unfinished removal, completed history-only removal, queue membership removal, category deletion, destination move failure.
- Data privacy/interoperability: links-only and full exports, optional session metadata, duplicate/invalid imports, existing saved preferences and column layouts.
- Settings: Save versus Cancel/X, staged reset, global versus per-download limits/completion preferences, conflicting browser modifier keys.
- Surfaces: Windows/WebView2 and browser-modal fallback; compact/default window sizes; increased text size; keyboard-only navigation; accessibility tree and screen-reader smoke check; live focus/scroll preservation.
- Performance: small deterministic idle/active lists, many selected rows, string-based sorts, no-op versus changed-row diffs, batch previews, incremental grabber results, and multiple visible/hidden detail windows.

## Non-goals

No automatic removal of missing history, no deletion of useful specialist features merely to reduce a button count, no silent resetting of existing preferences, no new connection-count tuning, no localization expansion during the English pass, and no framework rewrite.
