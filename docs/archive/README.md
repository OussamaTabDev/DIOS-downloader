# Archived legacy artifacts

These files were moved here during a small repo-organization cleanup because they are not referenced by source or build code. They are kept for manual/reference use only.

- `restyle_dialogs.py` — one-off Python helper script formerly at `crates/app/src/web/restyle_dialogs.py`; it patched dialog markup in `torrent.rs`, `grab.rs`, and `batch.rs`.
- `dialogs.css` — legacy dialog CSS snippet formerly at `crates/app/assets/web/dialogs.css`.
- `windows.css` — legacy sub-window CSS snippet formerly at `crates/app/assets/web/windows.css`.

If any of these are needed again, review and re-integrate them deliberately rather than assuming they are wired into the current build.
