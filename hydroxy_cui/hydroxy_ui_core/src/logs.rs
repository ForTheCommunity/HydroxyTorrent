#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    All,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
    Normal,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Error => "ERROR",
            LogLevel::Warn => "WARN",
            LogLevel::Info => "INFO",
            LogLevel::Debug => "DEBUG",
            LogLevel::Trace => "TRACE",
            LogLevel::Normal | LogLevel::All => "LOG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogCategory {
    Major,
    Minor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub number: usize,
    pub text: String,
    pub level: LogLevel,
    pub short_time: Option<String>,
    pub message: String,
}

impl LogLine {
    pub fn parse(number: usize, raw: impl Into<String>) -> Self {
        let text = raw.into();
        let level = Self::detect_level(&text);
        let mut rest = text.trim_start();
        let mut short_time = None;

        // Parse leading ISO timestamp `YYYY-MM-DDTHH:MM:SS...` or `YYYY-MM-DD HH:MM:SS...`
        if rest.len() >= 19 {
            let b = rest.as_bytes();
            if b[4] == b'-'
                && b[7] == b'-'
                && (b[10] == b'T' || b[10] == b' ')
                && b[13] == b':'
                && b[16] == b':'
            {
                short_time = Some(rest[11..19].to_string());
                if let Some(sp) = rest.find(|c: char| c.is_whitespace()) {
                    // If separator between date and time was space, advance past time token too.
                    let after_first = rest[sp..].trim_start();
                    if b[10] == b' ' {
                        if let Some(sp2) = after_first.find(|c: char| c.is_whitespace()) {
                            rest = after_first[sp2..].trim_start();
                        } else {
                            rest = "";
                        }
                    } else {
                        rest = after_first;
                    }
                }
            }
        }

        for prefix in [
            "ERROR", "FATAL", "PANIC", "WARNING", "WARN", "INFO", "DEBUG", "TRACE",
        ] {
            let trimmed = rest.trim_start_matches('[');
            if trimmed.len() >= prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix)
            {
                let after = trimmed[prefix.len()..]
                    .trim_start_matches(']')
                    .trim_start_matches(':')
                    .trim_start();
                rest = after;
                break;
            }
        }

        let message = if rest.is_empty() {
            text.clone()
        } else {
            rest.to_string()
        };

        Self {
            number,
            text,
            level,
            short_time,
            message,
        }
    }

    pub fn detect_level(text: &str) -> LogLevel {
        let upper = text.to_ascii_uppercase();
        if upper.contains("ERROR")
            || upper.contains("FATAL")
            || upper.contains("PANIC")
            || upper.contains("FAIL")
        {
            LogLevel::Error
        } else if upper.contains("WARN") {
            LogLevel::Warn
        } else if upper.contains("INFO") {
            LogLevel::Info
        } else if upper.contains("DEBUG") {
            LogLevel::Debug
        } else if upper.contains("TRACE") {
            LogLevel::Trace
        } else {
            LogLevel::Normal
        }
    }
}
