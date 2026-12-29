pub fn format_bytes(bytes: u64) -> String {
    format_bytes_f64(bytes as f64, false)
}

pub fn format_speed(bytes_per_sec: f64) -> String {
    format_bytes_f64(bytes_per_sec, true)
}

pub fn format_bytes_f64(bytes: f64, is_speed: bool) -> String {
    if !bytes.is_finite() || bytes <= 0.0 {
        return if is_speed {
            "0 B/s".to_string()
        } else {
            "0 B".to_string()
        };
    }

    const SUFFIXES: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let idx = (bytes.ln() / 1024_f64.ln()).floor().clamp(0.0, 4.0) as usize;
    let val = bytes / 1024_f64.powi(idx as i32);
    let unit = SUFFIXES[idx];

    if is_speed {
        format!("{val:.2} {unit}/s")
    } else {
        format!("{val:.2} {unit}")
    }
}

pub fn format_speed_limit(kbps: u64) -> String {
    if kbps == 0 {
        "∞ (Global)".to_string()
    } else if kbps >= 1024 {
        let mbps = kbps as f64 / 1024.0;
        if (mbps - mbps.round()).abs() < 1e-6 {
            format!("{:.0} MB/s", mbps)
        } else {
            format!("{mbps:.1} MB/s")
        }
    } else {
        format!("{kbps} KB/s")
    }
}

pub fn format_peer_limit(max_peers: usize) -> String {
    if max_peers == 0 {
        "Default (Global)".to_string()
    } else {
        format!("{max_peers} peers")
    }
}

pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86_400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    }
}
