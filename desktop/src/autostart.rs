use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn autostart_path() -> Option<PathBuf> {
    dirs::config_dir().map(|c| c.join("autostart").join("wet.desktop"))
}

pub fn set_launch_at_login(enabled: bool) {
    let Some(path) = autostart_path() else {
        return;
    };
    if !enabled {
        let _ = fs::remove_file(&path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wet".into());
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=wet\n\
         Comment=fast, private wireless file transfer over your local wi-fi\n\
         Exec=\"{exe}\" --background\n\
         Icon=run.ntsn.wet\n\
         Terminal=false\n\
         Categories=Network;FileTransfer;Utility;\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    let _ = fs::write(path, content);
}

pub fn open_folder(path: &str) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

/// Ensure bundled URW Gothic fonts are available to Fontconfig for this user
/// so wet renders with the exact tde family typeface on Fedora without system installs.
pub fn ensure_user_fonts() {
    let Some(data_dir) = dirs::data_local_dir() else {
        return;
    };
    let font_dir = data_dir.join("fonts").join("wet");
    let book = font_dir.join("URWGothic-Book.otf");
    let demi = font_dir.join("URWGothic-Demi.otf");
    if book.exists() && demi.exists() {
        return;
    }
    if fs::create_dir_all(&font_dir).is_ok() {
        let _ = fs::write(&book, include_bytes!("../../brand/fonts/URWGothic-Book.otf"));
        let _ = fs::write(&demi, include_bytes!("../../brand/fonts/URWGothic-Demi.otf"));
    }
}
