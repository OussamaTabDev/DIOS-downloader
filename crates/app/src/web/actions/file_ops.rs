use super::{get, Params};
use crate::clipboard;
use axum::extract::{Form, Path};
use axum::response::{IntoResponse, Response};
use batiie_engine::DownloadView;
use maud::html;

pub fn reveal_in_folder(v: &DownloadView) {
    let dir = v.save_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if v.status == batiie_engine::Status::Completed && v.save_path.exists() {
            let _ = std::process::Command::new(batiie_engine::system::windows_tool("explorer.exe"))
                .raw_arg(format!("/select,\"{}\"", v.save_path.display()))
                .spawn();
            return;
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = open::that(&dir);
}

pub fn open_with(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new(batiie_engine::system::windows_tool("rundll32.exe"))
            .arg("shell32.dll,OpenAs_RunDLL")
            .arg(path)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = open::that(path);
    }
}

pub(super) fn sha256_of(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn set_clipboard(text: String) {
    if let Ok(mut c) = arboard::Clipboard::new() {
        let _ = c.set_text(text);
    }
    clipboard::mark_self_copy();
}

/// "Browse…": the system's folder / file window. The answer is the text box again.
pub(super) async fn pick(Path(kind): Path<String>, Form(p): Params) -> Response {
    let name = get(&p, "name");
    let current = p.get(&name).cloned().unwrap_or_default();
    let start = std::path::PathBuf::from(&current);
    let mut dlg = rfd::AsyncFileDialog::new();
    let dir = if start.is_dir() { Some(start.clone()) } else { start.parent().filter(|d| d.is_dir()).map(|d| d.to_path_buf()) };
    if let Some(d) = dir {
        dlg = dlg.set_directory(d);
    }
    let picked: Option<String> = match kind.as_str() {
        "folder" => dlg.pick_folder().await.map(|h| h.path().display().to_string()),
        "file" => dlg.pick_file().await.map(|h| h.path().display().to_string()),
        "image" => dlg
            .add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
            .pick_file()
            .await
            .map(|h| h.path().display().to_string()),
        "sound" => {
            #[cfg(windows)]
            let dlg = if current.is_empty() { dlg.set_directory(r"C:\Windows\Media") } else { dlg };
            dlg.add_filter("Sounds", &["wav"]).pick_file().await.map(|h| h.path().display().to_string())
        }
        "torrent" => dlg.add_filter("Torrent", &["torrent"]).pick_file().await.map(|h| h.path().display().to_string()),
        "save" => dlg.save_file().await.map(|h| h.path().display().to_string()),
        _ => None,
    };
    let value = picked.unwrap_or(current);
    let placeholder = p
        .get("__placeholder")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match name.as_str() {
            "bg_image" => crate::i18n::t("none (the theme's colors)"),
            "torrent_path" => crate::i18n::t("Choose a torrent file"),
            "temp_dir" => crate::i18n::t("next to the file (default)"),
            _ => String::new(),
        });
    let title_param = p.get("__title").cloned().unwrap_or_default();
    let title = match title_param.as_str() {
        "__value__" => value.clone(),
        "" => match name.as_str() {
            "torrent_path" => value.clone(),
            _ => String::new(),
        },
        other => other.to_string(),
    };
    // Picker responses replace their input, so preserve its behavior/metadata.
    let live = name == "bg_image";
    let torrent = name == "torrent_path";
    html! {
        input class="in" type="text" name=(name) value=(value)
            placeholder=[(!placeholder.is_empty()).then_some(placeholder.as_str())]
            title=[(!title.is_empty()).then_some(title.as_str())]
            autocomplete="off" spellcheck="false"
            hx-post=[live.then_some("/dlg/settings/preview").or(torrent.then_some("/dlg/torrent/resolve"))]
            hx-trigger=[live.then_some("change").or(torrent.then_some("load, change"))]
            hx-include=[live.then_some("#st-form [name=theme],#st-form [name=text_size],#st-form [name=font],#st-form [name=bg_image],#st-form [name=bg_strength]").or(torrent.then_some("#tor-form"))]
            hx-target=[torrent.then_some("#tor-info")]
            hx-swap=[live.then_some("none").or(torrent.then_some("outerHTML"))]
            data-fire=[live.then_some("1").or(torrent.then_some("1"))];
    }
    .into_response()
}
