# Glossary

Short, practical terms used in this codebase.

## Core model

- **Download** — One tracked transfer item (`DownloadRecord`) with an ID, URL(s), save path, status, kind, and persisted progress.
- **Download ID** (`DownloadId`) — Numeric identifier (`u64`) for a download.
- **Status** — Download state: `Queued`, `Connecting`, `Downloading`, `Assembling`, `Paused`, `Completed`, `Failed`, or `Missing`.
- **Download kind** — Transfer type: `Http` (normal/range-capable file), `Hls` (`.m3u8` stream), `Dash` (separate video/audio streams merged after download), or `Torrent`.
- **Probe / `ProbeResult`** — Pre-download URL inspection result (final URL, file name, size, resumability, content type, kind, etc.) used by add/info flows.
- **Request headers** (`RequestHeaders`) — Extra request data for a download (referer, cookies, user-agent, extra headers, optional auth). Cookies/auth are stored encrypted on disk.

## Engine (download core)

- **Engine** (`crates/engine`) — Core Rust library that implements probing, downloading, queues, persistence, and related logic. The UI talks mainly to `Manager`.
- **Manager** — Central engine owner for downloads: queueing, scheduling, speed/limit tracking, persistence, events, and task control.
- **Segment** — A byte range `[start, end)` of a file with a current `pos`; used for multi-connection HTTP downloads and resume state.
- **Segment plan / dynamic segmentation** — Initial split of a file across connections; idle connections can split the largest remaining active segment to keep work balanced.
- **HLS** — HTTP Live Streaming download (`.m3u8` playlist/parts). DRM-protected streams are refused.
- **DASH** — A download with separate video and audio URLs that are downloaded and then muxed into one output file.
- **Mux** — Media merge step (e.g., combining DASH video+audio) using external tools such as `ffmpeg` when needed.
- **yt-dlp** — External tool used by the engine for supported video-site extraction/URL refresh flows.
- **Grabber / Site Grabber** — Feature that crawls pages from a start URL and collects matching file links for batch adding.
- **Torrent** — BitTorrent download from a `.torrent` file or magnet link; may contain multiple files and uses the torrent engine/session.
- **Store / persistence** — Atomic JSON save/load for settings and the download list (`settings.json`, `downloads.json`) in the app data directory.
- **Speed limiter** — Global/per-download rate limiting (and quota-related pause logic) enforced by the manager/limiter.

## Queues and scheduling

- **Queue** (`QueueDef`) — Named download queue with its own parallelism, optional target folder, retries, schedule, and after-done behavior.
- **Main queue** — Built-in default queue (`MAIN_QUEUE`).
- **Schedule** — Time-based start/stop rules (global or per-queue) for automatic queue runs.
- **After-done action** (`AfterDone`) — What to do when work finishes: nothing, exit, sleep, shutdown, or hibernate.

## App and UI

- **App** (`crates/app`) — Desktop application shell that hosts the local web UI, tray, OS integration, and talks to the engine.
- **Web UI** — Local HTML/HTMX interface served by the app (routes under `crates/app/src/web`) and rendered in the app window/browser context.
- **App shell** — Native desktop wrapper/integration around the Web UI (window/tray/startup/clipboard/single-instance behavior).
- **Browser extension API** — Local `127.0.0.1` HTTP endpoint used by the browser extension to hand downloads/metadata to Batiie (protected by local checks/headers).
- **Category** (`CategoryDef`) — Sidebar/file grouping rule based on extensions (and optional site patterns) with a default save/location meaning.
