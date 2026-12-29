use std::cmp::Ordering;
use std::collections::BTreeMap;

use regex::RegexBuilder;

use crate::models::TorrentItem;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TorrentFilter {
    #[default]
    All,
    Status(String),
    Storage(String),
    StorageCategory {
        storage: String,
        category: String,
    },
}

impl TorrentFilter {
    pub fn from_key(raw: Option<&str>) -> Self {
        let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty() && *s != "all") else {
            return TorrentFilter::All;
        };
        if let Some(status) = s.strip_prefix("status:") {
            return TorrentFilter::Status(status.to_ascii_lowercase());
        }
        if let Some(rest) = s.strip_prefix("storage:") {
            if let Some((st, cat)) = rest.split_once("/category:") {
                return TorrentFilter::StorageCategory {
                    storage: st.trim().to_string(),
                    category: cat.trim().to_string(),
                };
            }
            return TorrentFilter::Storage(rest.trim().to_string());
        }
        TorrentFilter::All
    }

    pub fn to_key(&self) -> Option<String> {
        match self {
            TorrentFilter::All => None,
            TorrentFilter::Status(st) => Some(format!("status:{st}")),
            TorrentFilter::Storage(st) => Some(format!("storage:{st}")),
            TorrentFilter::StorageCategory { storage, category } => {
                Some(format!("storage:{storage}/category:{category}"))
            }
        }
    }

    pub fn matches(&self, t: &TorrentItem) -> bool {
        match self {
            TorrentFilter::All => true,
            TorrentFilter::Status(wanted) => {
                let st = t.status.to_ascii_lowercase();
                match wanted.as_str() {
                    "downloading" => st == "downloading" || st == "fetching_metadata",
                    "stalled" => st == "stalled",
                    "queued" => st == "queued",
                    "seeding" => st == "seeding",
                    "completed" => st == "completed" || st == "seeding",
                    "paused" => st == "paused" || st == "stopped",
                    "checking" => st == "checking",
                    other => st == other,
                }
            }
            TorrentFilter::Storage(st) => t.storage_key() == st,
            TorrentFilter::StorageCategory { storage, category } => {
                if t.storage_key() != storage {
                    return false;
                }
                let t_cat = t.category.trim();
                if category.is_empty() {
                    t_cat.is_empty()
                } else {
                    t_cat == category || t_cat.starts_with(&format!("{category}/"))
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusCounts {
    pub total: usize,
    pub downloading: usize,
    pub stalled: usize,
    pub queued: usize,
    pub seeding: usize,
    pub completed: usize,
    pub paused: usize,
    pub checking: usize,
}

pub fn count_statuses(torrents: &[TorrentItem]) -> StatusCounts {
    let mut c = StatusCounts {
        total: torrents.len(),
        ..Default::default()
    };
    for t in torrents {
        match t.status.to_ascii_lowercase().as_str() {
            "downloading" | "fetching_metadata" => c.downloading += 1,
            "stalled" => c.stalled += 1,
            "queued" => c.queued += 1,
            "seeding" => {
                c.seeding += 1;
                c.completed += 1;
            }
            "completed" => c.completed += 1,
            "paused" | "stopped" => c.paused += 1,
            "checking" => c.checking += 1,
            _ => {}
        }
    }
    c
}

#[derive(Debug, Clone)]
pub struct CategoryNode {
    pub name: String,
    pub full_path: String,
    pub count: usize,
    pub children: BTreeMap<String, CategoryNode>,
}

pub fn build_category_tree(
    known_categories: &[String],
    storage_torrents: &[&TorrentItem],
) -> BTreeMap<String, CategoryNode> {
    let mut root = BTreeMap::<String, CategoryNode>::new();

    fn ensure_path(root: &mut BTreeMap<String, CategoryNode>, path: &str) {
        let segs: Vec<&str> = path
            .split('/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if segs.is_empty() {
            return;
        }
        let mut cur = root;
        let mut acc = String::new();
        for seg in segs {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            let node = cur.entry(seg.to_string()).or_insert_with(|| CategoryNode {
                name: seg.to_string(),
                full_path: acc.clone(),
                count: 0,
                children: BTreeMap::new(),
            });
            cur = &mut node.children;
        }
    }

    for cat in known_categories {
        ensure_path(&mut root, cat);
    }
    for t in storage_torrents {
        let cat = t.category.trim();
        if !cat.is_empty() {
            ensure_path(&mut root, cat);
        }
    }

    for t in storage_torrents {
        let segs: Vec<&str> = t
            .category
            .trim()
            .split('/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let mut cur = &mut root;
        for seg in segs {
            if let Some(node) = cur.get_mut(seg) {
                node.count += 1;
                cur = &mut node.children;
            } else {
                break;
            }
        }
    }

    root
}

fn normalize_regex_pattern(input: &str) -> String {
    let p = input.trim();
    if p.starts_with('*') || p.starts_with('+') || p.starts_with('?') {
        format!(".{p}")
    } else {
        p.to_string()
    }
}

pub fn validate_search_regex(query: &str, is_regex: bool) -> bool {
    if !is_regex || query.trim().is_empty() {
        return true;
    }
    let pattern = normalize_regex_pattern(query);
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .is_ok()
}

pub fn filter_torrents<'a>(
    torrents: &'a [TorrentItem],
    filter: &TorrentFilter,
    search_query: &str,
    is_regex: bool,
) -> Vec<&'a TorrentItem> {
    let q = search_query.trim();
    let compiled_regex = if is_regex && !q.is_empty() {
        RegexBuilder::new(&normalize_regex_pattern(q))
            .case_insensitive(true)
            .build()
            .ok()
    } else {
        None
    };
    let lower_q = q.to_ascii_lowercase();

    torrents
        .iter()
        .filter(|t| filter.matches(t))
        .filter(|t| {
            if q.is_empty() {
                return true;
            }
            if is_regex {
                if let Some(ref re) = compiled_regex {
                    re.is_match(&t.name)
                        || re.is_match(&t.info_hash)
                        || re.is_match(&t.category)
                        || re.is_match(&t.storage)
                } else {
                    false
                }
            } else {
                t.name.to_ascii_lowercase().contains(&lower_q)
                    || t.info_hash.to_ascii_lowercase().contains(&lower_q)
                    || t.category.to_ascii_lowercase().contains(&lower_q)
                    || t.storage.to_ascii_lowercase().contains(&lower_q)
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnKey {
    Name,
    Storage,
    Category,
    Size,
    Progress,
    Status,
    Peers,
    DownSpeed,
    UpSpeed,
    Eta,
    Ratio,
    Downloaded,
    Uploaded,
    TotalPieces,
    CompletedPieces,
    InfoHash,
}

impl ColumnKey {
    pub const ALL_DEFAULT: [ColumnKey; 16] = [
        ColumnKey::Name,
        ColumnKey::Storage,
        ColumnKey::Category,
        ColumnKey::Size,
        ColumnKey::Progress,
        ColumnKey::Status,
        ColumnKey::Peers,
        ColumnKey::DownSpeed,
        ColumnKey::UpSpeed,
        ColumnKey::Eta,
        ColumnKey::Ratio,
        ColumnKey::Downloaded,
        ColumnKey::Uploaded,
        ColumnKey::TotalPieces,
        ColumnKey::CompletedPieces,
        ColumnKey::InfoHash,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColumnKey::Name => "Name",
            ColumnKey::Storage => "Storage",
            ColumnKey::Category => "Category",
            ColumnKey::Size => "Size",
            ColumnKey::Progress => "Progress",
            ColumnKey::Status => "Status",
            ColumnKey::Peers => "Peers",
            ColumnKey::DownSpeed => "Down Speed",
            ColumnKey::UpSpeed => "Up Speed",
            ColumnKey::Eta => "ETA",
            ColumnKey::Ratio => "Ratio",
            ColumnKey::Downloaded => "Downloaded",
            ColumnKey::Uploaded => "Uploaded",
            ColumnKey::TotalPieces => "Total Pieces",
            ColumnKey::CompletedPieces => "Completed Pieces",
            ColumnKey::InfoHash => "Info Hash",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            ColumnKey::Name => 240.0,
            ColumnKey::Storage => 100.0,
            ColumnKey::Category => 120.0,
            ColumnKey::Size => 95.0,
            ColumnKey::Progress => 140.0,
            ColumnKey::Status => 110.0,
            ColumnKey::Peers => 80.0,
            ColumnKey::DownSpeed => 110.0,
            ColumnKey::UpSpeed => 110.0,
            ColumnKey::Eta => 90.0,
            ColumnKey::Ratio => 80.0,
            ColumnKey::Downloaded => 110.0,
            ColumnKey::Uploaded => 110.0,
            ColumnKey::TotalPieces => 100.0,
            ColumnKey::CompletedPieces => 120.0,
            ColumnKey::InfoHash => 320.0,
        }
    }

    pub fn default_descending(self) -> bool {
        matches!(
            self,
            ColumnKey::DownSpeed
                | ColumnKey::UpSpeed
                | ColumnKey::Size
                | ColumnKey::Progress
                | ColumnKey::Downloaded
                | ColumnKey::Uploaded
                | ColumnKey::Peers
                | ColumnKey::Ratio
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SortState {
    pub column: Option<ColumnKey>,
    pub ascending: bool,
}

impl SortState {
    pub fn toggle(&mut self, col: ColumnKey) {
        if self.column == Some(col) {
            self.ascending = !self.ascending;
        } else {
            self.column = Some(col);
            self.ascending = !col.default_descending();
        }
    }
}

pub fn sort_torrents(items: &mut [&TorrentItem], sort: SortState) {
    let Some(col) = sort.column else {
        return;
    };
    items.sort_by(|a, b| {
        let ord = match col {
            ColumnKey::Name => a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase()),
            ColumnKey::Storage => a
                .storage_key()
                .to_ascii_lowercase()
                .cmp(&b.storage_key().to_ascii_lowercase()),
            ColumnKey::Category => a
                .category
                .to_ascii_lowercase()
                .cmp(&b.category.to_ascii_lowercase()),
            ColumnKey::Size => a.size.cmp(&b.size),
            ColumnKey::Progress => a
                .progress_clamped()
                .partial_cmp(&b.progress_clamped())
                .unwrap_or(Ordering::Equal),
            ColumnKey::Status => a
                .status
                .to_ascii_lowercase()
                .cmp(&b.status.to_ascii_lowercase()),
            ColumnKey::Peers => a.peers.cmp(&b.peers),
            ColumnKey::DownSpeed => a
                .download_speed
                .partial_cmp(&b.download_speed)
                .unwrap_or(Ordering::Equal),
            ColumnKey::UpSpeed => a
                .upload_speed
                .partial_cmp(&b.upload_speed)
                .unwrap_or(Ordering::Equal),
            ColumnKey::Eta => a.eta_seconds().cmp(&b.eta_seconds()),
            ColumnKey::Ratio => a.ratio().partial_cmp(&b.ratio()).unwrap_or(Ordering::Equal),
            ColumnKey::Downloaded => a.effective_downloaded().cmp(&b.effective_downloaded()),
            ColumnKey::Uploaded => a.uploaded.cmp(&b.uploaded),
            ColumnKey::TotalPieces => a.total_pieces.cmp(&b.total_pieces),
            ColumnKey::CompletedPieces => a.completed_pieces.cmp(&b.completed_pieces),
            ColumnKey::InfoHash => a.info_hash.cmp(&b.info_hash),
        };
        if sort.ascending { ord } else { ord.reverse() }
    });
}
