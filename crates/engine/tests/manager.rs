//! Manager bookkeeping that does not need the network: adding, naming
//! clashes, lookups, limits, queues, categories and moving finished files.

use batiie_engine::config::{AfterDone, MAIN_QUEUE};
use batiie_engine::store;
use batiie_engine::{DownloadKind, Manager, NewDownload, RequestHeaders, Settings, Status};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("batiie-mgr-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A manager whose settings live under `data_dir` and that saves into `data_dir/dl`.
/// A brand-new manager with its own folder (like the first start of the app).
fn fresh_manager(data_dir: &Path) -> Arc<Manager> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    // the ticker task needs a runtime that outlives the manager: leak it, the test is short
    let handle = Box::leak(Box::new(rt)).handle().clone();
    let m = Manager::new(handle, data_dir.to_path_buf()).unwrap();
    let mut s = m.settings();
    s.download_dir = data_dir.join("dl");
    s.category_folders = false;
    m.set_settings(s).unwrap();
    m
}

/// Start again on a folder that already has settings.json.
fn manager(data_dir: &Path) -> Arc<Manager> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let handle = Box::leak(Box::new(rt)).handle().clone();
    Manager::new(handle, data_dir.to_path_buf()).unwrap()
}

fn req(url: &str) -> NewDownload {
    NewDownload {
        url: url.to_string(),
        file_name: None,
        save_dir: None,
        headers: RequestHeaders::default(),
        connections: None,
        probe: None,
        audio_url: None,
        source_page: None,
        source_key: None,
        queue: None,
        description: None,
        pick_quality: None,
        early: false,
        start: false,
    }
}

#[test]
fn add_names_look_up_and_clash_rename() {
    let root = tmp("add");
    let m = fresh_manager(&root);
    let a = m.add(req("https://example.com/files/report.pdf"));
    let b = m.add(req("https://example.com/files/report.pdf"));
    assert_ne!(a, b, "each add gets its own id");
    let va = m.get(a).unwrap();
    let vb = m.get(b).unwrap();
    assert_eq!(va.file_name, "report.pdf");
    assert_ne!(vb.file_name, "report.pdf", "a second file with the same name must not overwrite the first");
    assert_eq!(va.status, Status::Paused);
    assert_eq!(va.kind, DownloadKind::Http);
    assert_eq!(va.save_path.parent().unwrap(), root.join("dl"), "no category folders -> straight into the download folder");
    assert_eq!(va.total_size, None, "no probe was given: size is unknown until it starts");
    assert_eq!(m.find_url("https://example.com/files/report.pdf"), Some(a));
    assert_eq!(m.find_url("https://example.com/other.zip"), None);
    assert_eq!(m.snapshot().len(), 2);
    m.remove(a, false);
    assert!(m.get(a).is_none());
    assert!(m.get(b).is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn per_download_limit_and_on_complete() {
    let root = tmp("limit");
    let m = fresh_manager(&root);
    let id = m.add(req("https://example.com/movie.mkv"));
    assert_eq!(m.get(id).unwrap().speed_limit_kb, None);
    m.set_download_limit(id, Some(250));
    assert_eq!(m.get(id).unwrap().speed_limit_kb, Some(250));
    m.set_download_limit(id, Some(0));
    assert_eq!(m.get(id).unwrap().speed_limit_kb, None, "0 means no limit");
    m.set_on_complete(id, AfterDone::Shutdown);
    assert_eq!(m.get(id).unwrap().on_complete, AfterDone::Shutdown);
    // an unknown id is a quiet no-op, never a panic
    m.set_download_limit(9999, Some(10));
    m.set_on_complete(9999, AfterDone::Sleep);
    m.pause(9999);
    m.remove(9999, false);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn moving_between_queues_keeps_positions_sane() {
    let root = tmp("queue");
    let m = fresh_manager(&root);
    let a = m.add(req("https://example.com/a.bin"));
    let b = m.add(req("https://example.com/b.bin"));
    let c = m.add(req("https://example.com/c.bin"));
    let q = m.add_queue("Night", 2, None).unwrap();
    assert_ne!(q, MAIN_QUEUE);
    for id in [a, b, c] {
        m.set_queue(id, Some(q));
        assert_eq!(m.get(id).unwrap().queue, Some(q));
    }
    let ids = || -> Vec<u64> { m.queue_files(q).into_iter().map(|v| v.id).collect() };
    let before = ids();
    assert_eq!(before.len(), 3);
    // moving the last item up swaps it with the one before it and keeps every item
    m.move_in_queue(before[2], -1);
    let after = ids();
    assert_eq!(after.len(), 3);
    assert_eq!(after[1], before[2]);
    assert_eq!(after[2], before[1]);
    // moving past the ends is ignored, not a panic
    m.move_in_queue(after[0], -5);
    m.move_in_queue(after[2], 5);
    assert_eq!(ids(), after);
    // a download in no queue is left alone
    m.set_queue(a, None);
    m.move_in_queue(a, -1);
    assert_eq!(m.queue_files(q).len(), 2);
    // deleting a custom queue sends its downloads back to the main queue
    m.delete_queue(q).unwrap();
    for id in [a, b, c] {
        assert_ne!(m.get(id).unwrap().queue, Some(q));
    }
    assert!(m.delete_queue(MAIN_QUEUE).is_err(), "the main queue can't be deleted");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restart_reloads_saved_state_and_requeues_running_ones() {
    let root = tmp("reload");
    let m = fresh_manager(&root);
    let id = m.add(req("https://example.com/archive.tar.gz"));
    m.set_download_limit(id, Some(64));
    m.set_on_complete(id, AfterDone::Hibernate);
    m.shutdown();
    drop(m);
    // the saved record is written when the manager shuts down
    assert!(root.join("downloads.json").exists());
    let m2 = manager(&root);
    let v = m2.get(id).unwrap();
    assert_eq!(v.file_name, "archive.tar.gz");
    assert_eq!(v.status, Status::Paused);
    assert_eq!(v.speed_limit_kb, Some(64));
    assert_eq!(v.on_complete, AfterDone::Hibernate);
    // a new download must not reuse the old id
    let next = m2.add(req("https://example.com/second.bin"));
    assert!(next > id);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn finished_file_can_be_moved_but_an_unfinished_one_cannot() {
    let root = tmp("move");
    let m = fresh_manager(&root);
    let id = m.add(req("https://example.com/data.csv"));
    // an unfinished download refuses, and nothing is created on the destination side
    let dest = root.join("elsewhere").join("moved.csv");
    assert!(m.move_file(id, &dest).is_err());
    assert!(!root.join("elsewhere").exists());
    assert!(m.move_file(9999, &dest).is_err());
    // make it look completed through the saved store, then load it again
    m.shutdown();
    let mut list = store::load_downloads(&root.join("downloads.json"));
    assert_eq!(list.len(), 1);
    let saved = root.join("dl").join("data.csv");
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, b"ok").unwrap();
    list[0].status = Status::Completed;
    store::save_downloads(&root.join("downloads.json"), &list).unwrap();
    drop(m);
    let m2 = manager(&root);
    assert_eq!(m2.get(id).unwrap().status, Status::Completed);
    m2.move_file(id, &dest).unwrap();
    assert!(dest.exists() && !saved.exists());
    let v = m2.get(id).unwrap();
    assert_eq!(v.file_name, "moved.csv");
    assert_eq!(v.save_path, dest);
    // the new place is remembered after another restart
    m2.shutdown();
    drop(m2);
    let m3 = manager(&root);
    assert_eq!(m3.get(id).unwrap().file_name, "moved.csv");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settings_round_trip_through_disk() {
    let root = tmp("settings");
    let m = fresh_manager(&root);
    let mut s = m.settings();
    assert!(s.version >= 5, "new settings are written at the current version");
    s.max_active = 3;
    s.connections = 6;
    s.retries = 4;
    // the old global speed limit moves to the main queue when an old file is loaded
    s.speed_limit_on = true;
    s.speed_limit_kb = 256;
    m.set_settings(s).unwrap();
    drop(m);
    // written to disk at once, and the file is the source of truth for the next start
    let path = root.join("settings.json");
    let on_disk: Settings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk.max_active, 3);
    assert_eq!(on_disk.connections, 6);
    assert_eq!(on_disk.retries, 4);
    let m2 = manager(&root);
    let s2 = m2.settings();
    assert_eq!(s2.download_dir, root.join("dl"));
    assert_eq!(s2.category_folders, false);
    assert_eq!(s2.queues.len(), 1);
    // Settings::load keeps a settings.json at the current version as it is
    let loaded = Settings::load(&path);
    assert_eq!(loaded.max_active, 3);
    assert_eq!(loaded.effective_limit(), 256 * 1024);
    // and an old file (no version) is migrated forward instead of being trusted
    let mut old: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("version");
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let migrated = Settings::load(&path);
    assert_eq!(migrated.connections, 32, "an unversioned file gets the current defaults");
    assert!(!migrated.column_visible("progress") || migrated.columns.iter().filter(|c| *c == "progress").count() == 1);
    let _ = std::fs::remove_dir_all(&root);
}
