use std::collections::BTreeMap;

use crate::models::TorrentFileItem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTorrentFileEntry {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTorrentPreview {
    pub name: String,
    pub files: Vec<ParsedTorrentFileEntry>,
    pub total_file_count: usize,
}

impl ParsedTorrentPreview {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionState {
    All,
    None,
    Mixed,
}

#[derive(Debug, Clone)]
pub struct FileTreeNode {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub file_id: Option<usize>,
    pub size: u64,
    pub progress: f64,
    pub priority: String,
    pub children: Vec<FileTreeNode>,
}

impl FileTreeNode {
    pub fn total_size(&self) -> u64 {
        if !self.is_dir {
            self.size
        } else {
            self.children.iter().map(Self::total_size).sum()
        }
    }

    pub fn effective_progress(&self) -> f64 {
        if !self.is_dir {
            return self.progress.clamp(0.0, 1.0);
        }
        let mut total = 0u64;
        let mut weighted = 0.0f64;
        for child in &self.children {
            let sz = child.total_size();
            total = total.saturating_add(sz);
            weighted += (sz as f64) * child.effective_progress();
        }
        if total == 0 {
            0.0
        } else {
            (weighted / total as f64).clamp(0.0, 1.0)
        }
    }

    pub fn file_ids(&self) -> Vec<usize> {
        if !self.is_dir {
            return self.file_id.into_iter().collect();
        }
        let mut out = Vec::new();
        for child in &self.children {
            out.extend(child.file_ids());
        }
        out
    }

    pub fn selection_state_from_priorities(&self, priorities: &[u8]) -> SelectionState {
        if !self.is_dir {
            let prio = self
                .file_id
                .and_then(|id| priorities.get(id).copied())
                .unwrap_or(1);
            return if prio == 0 {
                SelectionState::None
            } else {
                SelectionState::All
            };
        }
        if self.children.is_empty() {
            return SelectionState::All;
        }
        let mut any_on = false;
        let mut any_off = false;
        for child in &self.children {
            match child.selection_state_from_priorities(priorities) {
                SelectionState::Mixed => return SelectionState::Mixed,
                SelectionState::All => any_on = true,
                SelectionState::None => any_off = true,
            }
            if any_on && any_off {
                return SelectionState::Mixed;
            }
        }
        if any_on {
            SelectionState::All
        } else {
            SelectionState::None
        }
    }

    pub fn selection_state(&self) -> SelectionState {
        if !self.is_dir {
            return if self.priority.eq_ignore_ascii_case("skip") {
                SelectionState::None
            } else {
                SelectionState::All
            };
        }
        if self.children.is_empty() {
            return SelectionState::All;
        }
        let mut any_on = false;
        let mut any_off = false;
        for child in &self.children {
            match child.selection_state() {
                SelectionState::Mixed => return SelectionState::Mixed,
                SelectionState::All => any_on = true,
                SelectionState::None => any_off = true,
            }
            if any_on && any_off {
                return SelectionState::Mixed;
            }
        }
        if any_on {
            SelectionState::All
        } else {
            SelectionState::None
        }
    }

    pub fn priority_label(&self) -> String {
        if !self.is_dir {
            return self.priority.clone();
        }
        if self.children.is_empty() {
            return "Normal".to_string();
        }
        let first = self.children[0].priority_label();
        if self.children.iter().all(|c| c.priority_label() == first) {
            first
        } else {
            "Mixed".to_string()
        }
    }

    pub fn priority_label_from_slice(&self, priorities: &[u8]) -> &'static str {
        let ids = self.file_ids();
        if ids.is_empty() {
            return "Normal";
        }
        let first = priorities.get(ids[0]).copied().unwrap_or(1);
        if ids
            .iter()
            .all(|&id| priorities.get(id).copied().unwrap_or(1) == first)
        {
            priority_label_for(first)
        } else {
            "Mixed"
        }
    }
}

pub fn priority_label_for(level: u8) -> &'static str {
    match level {
        0 => "Skip",
        2 => "High",
        3 => "Maximum",
        _ => "Normal",
    }
}

pub fn build_file_tree_from_preview(preview: &ParsedTorrentPreview) -> Vec<FileTreeNode> {
    let items: Vec<TorrentFileItem> = preview
        .files
        .iter()
        .map(|f| TorrentFileItem {
            id: f.id,
            name: f.name.clone(),
            path: f.path.clone(),
            size: f.size,
            progress: 0.0,
            priority: "Normal".to_string(),
        })
        .collect();
    build_file_tree_from_items(&items)
}

pub fn build_file_tree_from_items(files: &[TorrentFileItem]) -> Vec<FileTreeNode> {
    #[derive(Default)]
    struct BuilderNode {
        full_path: String,
        is_dir: bool,
        file: Option<TorrentFileItem>,
        children: BTreeMap<String, BuilderNode>,
    }

    fn into_tree(name: String, node: BuilderNode) -> FileTreeNode {
        let mut children: Vec<FileTreeNode> = node
            .children
            .into_iter()
            .map(|(k, v)| into_tree(k, v))
            .collect();
        // Directories first, then alphabetical.
        children.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
        if let Some(f) = node.file {
            FileTreeNode {
                name,
                full_path: node.full_path,
                is_dir: false,
                file_id: Some(f.id),
                size: f.size,
                progress: f.progress,
                priority: f.priority,
                children: Vec::new(),
            }
        } else {
            FileTreeNode {
                name,
                full_path: node.full_path,
                is_dir: node.is_dir || !children.is_empty(),
                file_id: None,
                size: 0,
                progress: 0.0,
                priority: "Normal".to_string(),
                children,
            }
        }
    }

    let mut root = BuilderNode::default();
    for file in files {
        let clean = file.path.replace('\\', "/");
        let segments: Vec<&str> = clean
            .split('/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if segments.is_empty() {
            continue;
        }
        let mut cur = &mut root;
        let mut acc = String::new();
        for (i, seg) in segments.iter().enumerate() {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            let is_last = i + 1 == segments.len();
            let entry = cur
                .children
                .entry((*seg).to_string())
                .or_insert_with(|| BuilderNode {
                    full_path: acc.clone(),
                    is_dir: !is_last,
                    file: None,
                    children: BTreeMap::new(),
                });
            if is_last {
                entry.is_dir = false;
                entry.file = Some(file.clone());
            } else {
                entry.is_dir = true;
            }
            cur = entry;
        }
    }

    let mut out: Vec<FileTreeNode> = root
        .children
        .into_iter()
        .map(|(k, v)| into_tree(k, v))
        .collect();
    out.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    out
}

/// Parses `.torrent` bencode bytes client-side without copying the large `pieces`
/// blob, matching `hydroxy_cui/lib/configs/torrent_parser.dart` and skipping BEP 0047
/// padding files while preserving original `info.files` indices.
pub fn parse_torrent_preview(bytes: &[u8]) -> Option<ParsedTorrentPreview> {
    if bytes.is_empty() {
        return None;
    }
    let mut dec = BencodeDecoder {
        data: bytes,
        pos: 0,
    };
    let root = dec.decode().ok()?;
    let root_dict = root.as_dict()?;
    let info = root_dict.get("info")?.as_dict()?;

    let torrent_name = info
        .get("name.utf-8")
        .or_else(|| info.get("name"))
        .and_then(BValue::as_string)
        .unwrap_or_else(|| "Torrent".to_string());

    if let Some(raw_files) = info.get("files").and_then(BValue::as_list) {
        let mut entries = Vec::new();
        for (i, item) in raw_files.iter().enumerate() {
            let Some(dict) = item.as_dict() else {
                continue;
            };
            let size = dict
                .get("length")
                .and_then(BValue::as_int)
                .unwrap_or(0)
                .max(0) as u64;
            let raw_path = dict
                .get("path.utf-8")
                .or_else(|| dict.get("path"))
                .and_then(BValue::as_list);
            let mut segments = Vec::new();
            if let Some(list) = raw_path {
                for seg in list {
                    if let Some(s) = seg.as_string()
                        && !s.is_empty()
                    {
                        segments.push(s);
                    }
                }
            }
            let attr = dict.get("attr").and_then(BValue::as_string);
            let is_padding = attr.as_deref().is_some_and(|a| a.contains('p'))
                || segments.first().is_some_and(|s| s == ".pad")
                || segments
                    .last()
                    .is_some_and(|s| s.starts_with("_____padding_file_"));
            if is_padding {
                continue;
            }
            let file_name = segments
                .last()
                .cloned()
                .unwrap_or_else(|| format!("file_{i}"));
            let full_path = if segments.is_empty() {
                format!("{torrent_name}/{file_name}")
            } else {
                format!("{torrent_name}/{}", segments.join("/"))
            };
            entries.push(ParsedTorrentFileEntry {
                id: i,
                name: file_name,
                path: full_path,
                size,
            });
        }
        if entries.is_empty() {
            return None;
        }
        return Some(ParsedTorrentPreview {
            name: torrent_name,
            files: entries,
            total_file_count: raw_files.len(),
        });
    }

    let size = info
        .get("length")
        .and_then(BValue::as_int)
        .unwrap_or(0)
        .max(0) as u64;
    Some(ParsedTorrentPreview {
        name: torrent_name.clone(),
        files: vec![ParsedTorrentFileEntry {
            id: 0,
            name: torrent_name.clone(),
            path: torrent_name,
            size,
        }],
        total_file_count: 1,
    })
}

enum BValue<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BValue<'a>>),
    Dict(BTreeMap<String, BValue<'a>>),
}

impl<'a> BValue<'a> {
    fn as_int(&self) -> Option<i64> {
        match self {
            BValue::Int(v) => Some(*v),
            _ => None,
        }
    }

    fn as_string(&self) -> Option<String> {
        match self {
            BValue::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[BValue<'a>]> {
        match self {
            BValue::List(l) => Some(l.as_slice()),
            _ => None,
        }
    }

    fn as_dict(&self) -> Option<&BTreeMap<String, BValue<'a>>> {
        match self {
            BValue::Dict(d) => Some(d),
            _ => None,
        }
    }
}

struct BencodeDecoder<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BencodeDecoder<'a> {
    fn decode(&mut self) -> Result<BValue<'a>, ()> {
        let &b = self.data.get(self.pos).ok_or(())?;
        match b {
            b'i' => self.decode_int().map(BValue::Int),
            b'l' => self.decode_list().map(BValue::List),
            b'd' => self.decode_dict().map(BValue::Dict),
            b'0'..=b'9' => self.decode_bytes().map(BValue::Bytes),
            _ => Err(()),
        }
    }

    fn decode_int(&mut self) -> Result<i64, ()> {
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != b'e' {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err(());
        }
        let s = std::str::from_utf8(&self.data[start..self.pos]).map_err(|_| ())?;
        self.pos += 1;
        s.parse::<i64>().map_err(|_| ())
    }

    fn decode_bytes(&mut self) -> Result<&'a [u8], ()> {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != b':' {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err(());
        }
        let len_str = std::str::from_utf8(&self.data[start..self.pos]).map_err(|_| ())?;
        let len = len_str.parse::<usize>().map_err(|_| ())?;
        self.pos += 1;
        let end = self.pos.checked_add(len).ok_or(())?;
        if end > self.data.len() {
            return Err(());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn decode_list(&mut self) -> Result<Vec<BValue<'a>>, ()> {
        self.pos += 1;
        let mut out = Vec::new();
        while self.pos < self.data.len() && self.data[self.pos] != b'e' {
            out.push(self.decode()?);
        }
        if self.pos >= self.data.len() {
            return Err(());
        }
        self.pos += 1;
        Ok(out)
    }

    fn decode_dict(&mut self) -> Result<BTreeMap<String, BValue<'a>>, ()> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        while self.pos < self.data.len() && self.data[self.pos] != b'e' {
            let key_bytes = self.decode_bytes()?;
            let key = String::from_utf8_lossy(key_bytes).into_owned();
            if key == "pieces" {
                self.skip_value()?;
            } else {
                let val = self.decode()?;
                map.insert(key, val);
            }
        }
        if self.pos >= self.data.len() {
            return Err(());
        }
        self.pos += 1;
        Ok(map)
    }

    fn skip_value(&mut self) -> Result<(), ()> {
        let &b = self.data.get(self.pos).ok_or(())?;
        match b {
            b'i' => {
                let _ = self.decode_int()?;
                Ok(())
            }
            b'l' => {
                self.pos += 1;
                while self.pos < self.data.len() && self.data[self.pos] != b'e' {
                    self.skip_value()?;
                }
                if self.pos >= self.data.len() {
                    return Err(());
                }
                self.pos += 1;
                Ok(())
            }
            b'd' => {
                self.pos += 1;
                while self.pos < self.data.len() && self.data[self.pos] != b'e' {
                    let _ = self.decode_bytes()?;
                    self.skip_value()?;
                }
                if self.pos >= self.data.len() {
                    return Err(());
                }
                self.pos += 1;
                Ok(())
            }
            b'0'..=b'9' => {
                let _ = self.decode_bytes()?;
                Ok(())
            }
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_file_torrent_and_skips_pieces() {
        let bencode =
            b"d4:infod6:lengthi1048576e4:name10:ubuntu.iso6:pieces20:01234567890123456789ee";
        let preview = parse_torrent_preview(bencode).expect("valid torrent");
        assert_eq!(preview.name, "ubuntu.iso");
        assert_eq!(preview.total_file_count, 1);
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].size, 1_048_576);
    }

    #[test]
    fn parses_multi_file_and_skips_bep47_padding() {
        let bencode = b"d4:infod5:filesld6:lengthi500e4:pathl3:dir5:a.txteed4:attr1:p6:lengthi12e4:pathl4:.pad2:12eed6:lengthi700e4:pathl5:b.mkveee4:name6:MyPackee";
        let preview = parse_torrent_preview(bencode).expect("valid multi-file");
        assert_eq!(preview.name, "MyPack");
        assert_eq!(preview.total_file_count, 3);
        assert_eq!(preview.files.len(), 2);
        assert_eq!(preview.files[0].id, 0);
        assert_eq!(preview.files[1].id, 2);
        assert_eq!(preview.total_size(), 1200);
    }
}
