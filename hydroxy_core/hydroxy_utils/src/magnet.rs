//! BEP 0009 Magnet URI parser (`magnet:?xt=urn:btih:...`) and `.magnet` stub file codec.
//!
//! Supports:
//! - `xt=urn:btih:<40-char-hex>` (v1 SHA-1 info_hash)
//! - `xt=urn:btih:<32-char-base32>` (RFC 4648 Base32 SHA-1 info_hash)
//! - Hybrid magnets containing multiple `xt=` parameters (extracts the v1 `urn:btih:` hash)
//! - `dn=` (percent-decoded / `+`-decoded display name)
//! - `tr=` (tracker announce URLs, deduplicated in order)
//! - `ws=` (BEP 0019 HTTP/HTTPS WebSeed URLs, deduplicated in order)
//! - `x.pe=` / `pe=` (direct peer `ip:port` / `[ipv6]:port` hints)
//! - `so=` (BEP 0053 Select Only file indices / inclusive ranges, e.g. `so=0,2,4-6`)

use std::net::SocketAddr;
use thiserror::Error;

use crate::torrent_info::OtherInfos;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MagnetParseError {
    #[error("Magnet URI must start with 'magnet:?'")]
    InvalidScheme,
    #[error("Magnet URI is missing a valid BitTorrent v1 'xt=urn:btih:<hash>' parameter")]
    MissingBtih,
    #[error("Invalid btih info_hash '{0}' (expected 40 hex chars or 32 Base32 chars)")]
    InvalidInfoHash(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnetUri {
    pub info_hash: [u8; 20],
    pub display_name: Option<String>,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
    pub peer_addrs: Vec<SocketAddr>,
    /// BEP 0053: Sorted, deduplicated file indices from `so=` parameter(s), if present.
    pub select_only: Option<Vec<usize>>,
    pub raw_uri: String,
}

/// Represents a persisted `.magnet` stub file inside `<watch_directory>/<category>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnetFileSpec {
    pub magnet: MagnetUri,
    pub sequential: bool,
    pub paused: bool,
}

impl MagnetUri {
    pub fn info_hash_hex(&self) -> String {
        OtherInfos::to_sha1(&self.info_hash)
    }

    /// Returns either the magnet's `dn` display name or a fallback `magnet-<short_hash>` label.
    pub fn fallback_title(&self) -> String {
        match &self.display_name {
            Some(dn) if !dn.trim().is_empty() => dn.trim().to_string(),
            _ => format!("magnet-{}", &self.info_hash_hex()[..12]),
        }
    }

    /// Converts BEP 0053 `select_only` indices into a `file_priority` vector of length `file_count`
    /// (`1` = Normal for selected indices, `0` = Skip for all others).
    /// Returns `None` if `so=` was not specified or matches no valid indices in `0..file_count`.
    pub fn to_file_priorities(&self, file_count: usize) -> Option<Vec<u8>> {
        let selected = self.select_only.as_ref()?;
        if file_count == 0 {
            return None;
        }
        let mut priorities = vec![0u8; file_count];
        let mut any_selected = false;
        for &idx in selected {
            if idx < file_count {
                priorities[idx] = 1;
                any_selected = true;
            }
        }
        if any_selected { Some(priorities) } else { None }
    }

    pub fn parse(input: &str) -> Result<Self, MagnetParseError> {
        let trimmed = input.trim();
        let query = if let Some(rest) = trimmed.strip_prefix("magnet:?") {
            rest
        } else if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("magnet:?") {
            &trimmed[8..]
        } else {
            return Err(MagnetParseError::InvalidScheme);
        };

        let mut info_hash: Option<[u8; 20]> = None;
        let mut display_name: Option<String> = None;
        let mut trackers: Vec<String> = Vec::new();
        let mut webseeds: Vec<String> = Vec::new();
        let mut peer_addrs: Vec<SocketAddr> = Vec::new();
        let mut select_only_set: Vec<usize> = Vec::new();
        let mut has_select_only = false;

        for part in query.split('&') {
            if part.is_empty() {
                continue;
            }
            let (raw_key, raw_val) = match part.split_once('=') {
                Some((k, v)) => (k.trim(), v.trim()),
                None => continue,
            };

            // Support indexed parameters like `tr.1=`, `xt.1=`, `ws.2=` per BEP 0009 / Magnet spec
            let base_key = raw_key
                .split_once('.')
                .and_then(|(prefix, suffix)| {
                    if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
                        Some(prefix)
                    } else {
                        None
                    }
                })
                .unwrap_or(raw_key);

            if base_key.eq_ignore_ascii_case("xt") {
                let decoded_xt = percent_decode_query(raw_val);
                let lower = decoded_xt.to_ascii_lowercase();
                if let Some(hash_part) = lower.strip_prefix("urn:btih:") {
                    let raw_hash_str = &decoded_xt[decoded_xt.len() - hash_part.len()..];
                    let parsed = decode_btih(raw_hash_str.trim())?;
                    info_hash = Some(parsed);
                }
            } else if base_key.eq_ignore_ascii_case("dn") {
                let decoded = percent_decode_query(raw_val);
                let clean = decoded.trim();
                if !clean.is_empty() && display_name.is_none() {
                    display_name = Some(clean.to_string());
                }
            } else if base_key.eq_ignore_ascii_case("tr") {
                let decoded = percent_decode_query(raw_val);
                let clean = decoded.trim().to_string();
                if !clean.is_empty() && !trackers.contains(&clean) {
                    trackers.push(clean);
                }
            } else if base_key.eq_ignore_ascii_case("ws") {
                let decoded = percent_decode_query(raw_val);
                let clean = decoded.trim().to_string();
                if (clean.starts_with("http://") || clean.starts_with("https://"))
                    && !webseeds.contains(&clean)
                {
                    webseeds.push(clean);
                }
            } else if raw_key.eq_ignore_ascii_case("x.pe") || base_key.eq_ignore_ascii_case("pe") {
                let decoded = percent_decode_query(raw_val);
                if let Ok(addr) = decoded.trim().parse::<SocketAddr>() {
                    if addr.port() != 0 && !peer_addrs.contains(&addr) {
                        peer_addrs.push(addr);
                    }
                }
            } else if base_key.eq_ignore_ascii_case("so") {
                let decoded = percent_decode_query(raw_val);
                let parsed_indices = parse_bep53_select_only(&decoded);
                if !parsed_indices.is_empty() {
                    has_select_only = true;
                    select_only_set.extend(parsed_indices);
                }
            }
        }

        let info_hash = info_hash.ok_or(MagnetParseError::MissingBtih)?;
        let select_only = if has_select_only {
            select_only_set.sort_unstable();
            select_only_set.dedup();
            Some(select_only_set)
        } else {
            None
        };

        Ok(Self {
            info_hash,
            display_name,
            trackers,
            webseeds,
            peer_addrs,
            select_only,
            raw_uri: trimmed.to_string(),
        })
    }
}

impl MagnetFileSpec {
    pub fn parse(file_text: &str) -> Result<Self, MagnetParseError> {
        let mut magnet_opt: Option<MagnetUri> = None;
        let mut sequential = false;
        let mut paused = false;

        for raw_line in file_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if magnet_opt.is_none() && line.len() >= 8 && line[..8].eq_ignore_ascii_case("magnet:?")
            {
                magnet_opt = Some(MagnetUri::parse(line)?);
            } else if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if k.eq_ignore_ascii_case("sequential") {
                    sequential = v == "1" || v.eq_ignore_ascii_case("true");
                } else if k.eq_ignore_ascii_case("paused") {
                    paused = v == "1" || v.eq_ignore_ascii_case("true");
                }
            }
        }

        let magnet = magnet_opt.ok_or(MagnetParseError::InvalidScheme)?;
        Ok(Self {
            magnet,
            sequential,
            paused,
        })
    }

    pub fn to_file_content(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.magnet.raw_uri);
        out.push('\n');
        if self.sequential {
            out.push_str("sequential=1\n");
        }
        if self.paused {
            out.push_str("paused=1\n");
        }
        out
    }
}

/// Decodes a 40-char hex or 32-char RFC 4648 Base32 `btih` info_hash into 20 bytes.
pub fn decode_btih(raw: &str) -> Result<[u8; 20], MagnetParseError> {
    if raw.len() == 40 && raw.is_ascii() {
        let mut out = [0u8; 20];
        for (i, chunk) in raw.as_bytes().chunks_exact(2).enumerate() {
            let s = std::str::from_utf8(chunk)
                .map_err(|_| MagnetParseError::InvalidInfoHash(raw.to_string()))?;
            out[i] = u8::from_str_radix(s, 16)
                .map_err(|_| MagnetParseError::InvalidInfoHash(raw.to_string()))?;
        }
        return Ok(out);
    }

    if raw.len() == 32 && raw.is_ascii() {
        let mut out = [0u8; 20];
        let mut bit_buf: u64 = 0;
        let mut bits: u32 = 0;
        let mut out_idx = 0usize;

        for &ch in raw.as_bytes() {
            let val: u64 = match ch {
                b'A'..=b'Z' => (ch - b'A') as u64,
                b'a'..=b'z' => (ch - b'a') as u64,
                b'2'..=b'7' => (ch - b'2' + 26) as u64,
                _ => return Err(MagnetParseError::InvalidInfoHash(raw.to_string())),
            };
            bit_buf = (bit_buf << 5) | val;
            bits += 5;
            while bits >= 8 {
                bits -= 8;
                if out_idx < 20 {
                    out[out_idx] = ((bit_buf >> bits) & 0xFF) as u8;
                    out_idx += 1;
                }
            }
        }
        if out_idx == 20 {
            return Ok(out);
        }
    }

    Err(MagnetParseError::InvalidInfoHash(raw.to_string()))
}

/// Decodes application/x-www-form-urlencoded / URI query components (`+` -> `' '` and `%XX`).
pub fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a BEP 0053 `so=` value (e.g. `"0,2,4,6-8"`) into file indices.
/// Caps individual range expansion to avoid memory DoS on malicious URIs.
const MAX_BEP53_INDICES: usize = 65_536;

fn parse_bep53_select_only(raw: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for token in raw.split(',') {
        let tok = token.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = tok.split_once('-') {
            if let (Ok(start), Ok(end)) = (
                start_s.trim().parse::<usize>(),
                end_s.trim().parse::<usize>(),
            ) {
                if start <= end {
                    let count = end.saturating_sub(start).saturating_add(1);
                    let remaining = MAX_BEP53_INDICES.saturating_sub(out.len());
                    let take = count.min(remaining);
                    for i in 0..take {
                        out.push(start + i);
                    }
                }
            }
        } else if let Ok(idx) = tok.parse::<usize>() {
            if out.len() < MAX_BEP53_INDICES {
                out.push(idx);
            }
        }
        if out.len() >= MAX_BEP53_INDICES {
            break;
        }
    }
    out
}

/// Sanitizes a torrent title into a safe single-component filename base (without extension).
pub fn sanitize_filename_stem(raw: &str, fallback_hex: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => '_',
            other => other,
        })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        fallback_hex.to_string()
    } else if cleaned.chars().count() > 180 {
        cleaned.chars().take(180).collect()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_magnet_hex_base32_hybrid_trackers_webseeds_and_peers() {
        let uri = "magnet:?xt=urn:btmh:1220cafebabe&xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+24.04%20Desktop&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=http%3A%2F%2Ftracker2.example.org%2Fannounce&ws=https%3A%2F%2Freleases.ubuntu.com%2F24.04%2F&x.pe=192.168.1.50:6881&x.pe=%5B2406:9cc0::1%5D:51413";
        let m = MagnetUri::parse(uri).unwrap();
        assert_eq!(
            m.info_hash_hex(),
            "0123456789abcdef0123456789abcdef01234567"
        );
        assert_eq!(m.display_name.as_deref(), Some("Ubuntu 24.04 Desktop"));
        assert_eq!(
            m.trackers,
            vec![
                "udp://tracker.opentrackr.org:1337/announce",
                "http://tracker2.example.org/announce"
            ]
        );
        assert_eq!(m.webseeds, vec!["https://releases.ubuntu.com/24.04/"]);
        assert_eq!(m.peer_addrs.len(), 2);

        // RFC 4648 Base32 of 20 zero bytes = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        let b32_uri = "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&dn=ZeroTest";
        let m_b32 = MagnetUri::parse(b32_uri).unwrap();
        assert_eq!(m_b32.info_hash, [0u8; 20]);
        assert_eq!(m_b32.display_name.as_deref(), Some("ZeroTest"));

        // Stub file roundtrip
        let spec = MagnetFileSpec {
            magnet: m,
            sequential: true,
            paused: false,
        };
        let encoded = spec.to_file_content();
        let decoded = MagnetFileSpec::parse(&encoded).unwrap();
        assert_eq!(decoded, spec);
    }

    #[test]
    fn test_bep0053_select_only_parsing_and_priorities() {
        let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&so=0,2,6-8,2&so.1=4%2C9-7%2Cbad";
        let m = MagnetUri::parse(uri).unwrap();
        assert_eq!(m.select_only, Some(vec![0, 2, 4, 6, 7, 8]));

        let prios = m.to_file_priorities(10).unwrap();
        assert_eq!(prios, vec![1, 0, 1, 0, 1, 0, 1, 1, 1, 0]);

        // Out-of-bounds indices are ignored; if none are in bounds, returns None
        let oob = MagnetUri::parse(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&so=50-52",
        )
        .unwrap();
        assert_eq!(oob.to_file_priorities(5), None);
    }
}
