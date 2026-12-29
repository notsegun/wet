pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} gb", b / GB)
    } else if b >= MB {
        format!("{:.1} mb", b / MB)
    } else if b >= KB {
        format!("{:.0} kb", b / KB)
    } else {
        format!("{bytes} b")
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

pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{:.1}s", (ms.max(100) as f64) / 1000.0)
    } else if ms < 60_000 {
        format!("{:.1}s", (ms as f64) / 1000.0)
    } else {
        let secs = ms / 1000;
        if secs < 3600 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
        }
    }
}

pub fn format_transfer_stats(tx: &wet_core::TransferView) -> String {
    let mut parts = vec![format_bytes(tx.total_bytes)];
    if tx.duration_ms > 0 {
        parts.push(format_duration(tx.duration_ms));
    }
    if tx.avg_speed_bps > 0 {
        parts.push(format!("avg {}", format_speed(tx.avg_speed_bps)));
    }
    if tx.max_speed_bps > 0 && tx.max_speed_bps != tx.avg_speed_bps {
        parts.push(format!("max {}", format_speed(tx.max_speed_bps)));
    }
    if tx.min_speed_bps > 0 && tx.min_speed_bps != tx.max_speed_bps {
        parts.push(format!("min {}", format_speed(tx.min_speed_bps)));
    }
    if tx.skipped_files > 0 {
        parts.push(format!("{} skipped", tx.skipped_files));
    }
    parts.join(" · ")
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
