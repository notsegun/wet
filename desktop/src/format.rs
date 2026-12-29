pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bps: u64) -> String {
    if bps == 0 {
        return String::new();
    }
    format!("{}/s", format_bytes(bps))
}

pub fn format_eta(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    if secs < 60 {
        format!("{secs}s left")
    } else if secs < 3600 {
        format!("{}m {}s left", secs / 60, secs % 60)
    } else {
        format!("{}h {}m left", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn short_path(path: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let h = home.to_string_lossy();
        if let Some(rest) = path.strip_prefix(h.as_ref()) {
            if rest.is_empty() {
                return "~".into();
            }
            return format!("~{rest}");
        }
    }
    path.to_string()
}
