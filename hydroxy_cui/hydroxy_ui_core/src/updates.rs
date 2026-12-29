use serde::Deserialize;

use crate::http_client::HttpDaemonClient;

pub const HYDROXY_GITLAB_TAGS_API_URL: &str =
    "https://gitlab.com/api/v4/projects/ForTheCommunity%2FHydroxy_Torrent/repository/tags";
pub const HYDROXY_GITHUB_TAGS_API_URL: &str =
    "https://api.github.com/repos/ForTheCommunity/Hydroxy_Torrent/tags";
pub const HYDROXY_GITLAB_CHANGELOG_URL: &str =
    "https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/raw/main/CHANGELOG.md?ref_type=heads";
pub const HYDROXY_GITHUB_CHANGELOG_URL: &str = "https://raw.githubusercontent.com/ForTheCommunity/Hydroxy_Torrent/refs/heads/main/CHANGELOG.md";
pub const HYDROXY_GITLAB_RELEASES_URL: &str =
    "https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/releases";
pub const HYDROXY_GITHUB_RELEASES_URL: &str =
    "https://github.com/ForTheCommunity/Hydroxy_Torrent/releases";
pub const HYDROXY_FLATHUB_URL: &str =
    "https://flathub.org/apps/io.gitlab.ForTheCommunity.hydroxy_torrent";
pub const HYDROXY_MATRIX_URL: &str = "https://matrix.to/#/#HydroxyTorrent:matrix.org";

pub fn current_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone)]
pub struct UpdateSource {
    pub title: &'static str,
    pub description: &'static str,
    pub link_url: &'static str,
}

#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub is_update_available: bool,
    pub changelog: String,
    pub sources: Vec<UpdateSource>,
}

#[derive(Deserialize)]
struct TagItem {
    name: String,
}

fn parse_version_tuple(raw: &str) -> Option<(u64, u64, u64, bool, u64)> {
    let trimmed = raw
        .trim()
        .trim_start_matches("pre-release-")
        .trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre_part) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let is_stable = pre_part.is_none();
    let pre_num = pre_part
        .and_then(|p| p.rsplit('.').next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0);
    Some((major, minor, patch, is_stable, pre_num))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_version_tuple(current), parse_version_tuple(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub async fn check_for_updates(current_version: &str) -> Result<UpdateCheckResult, String> {
    let client = HttpDaemonClient::plain_reqwest_client();
    let mut latest_tag: Option<String> = None;

    for url in [HYDROXY_GITLAB_TAGS_API_URL, HYDROXY_GITHUB_TAGS_API_URL] {
        if let Ok(resp) = client
            .get(url)
            .header("User-Agent", "HydroxyTorrent-Rune")
            .send()
            .await
            && resp.status().is_success()
            && let Ok(tags) = resp.json::<Vec<TagItem>>().await
        {
            for tag in tags {
                if parse_version_tuple(&tag.name).is_some() {
                    latest_tag = Some(tag.name);
                    break;
                }
            }
            if latest_tag.is_some() {
                break;
            }
        }
    }

    let latest = latest_tag.ok_or_else(|| "Unable to reach release servers.".to_string())?;
    let mut changelog = String::new();
    for url in [HYDROXY_GITLAB_CHANGELOG_URL, HYDROXY_GITHUB_CHANGELOG_URL] {
        if let Ok(resp) = client.get(url).send().await
            && resp.status().is_success()
            && let Ok(text) = resp.text().await
            && !text.trim().is_empty()
        {
            changelog = text;
            break;
        }
    }
    if changelog.is_empty() {
        changelog =
            "A new release of HydroxyTorrent is available with performance improvements and fixes."
                .to_string();
    }

    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        is_update_available: is_newer_version(current_version, &latest),
        latest_version: latest,
        changelog,
        sources: vec![
            UpdateSource {
                title: "GitLab Releases",
                description: "Download the latest release package from GitLab.",
                link_url: HYDROXY_GITLAB_RELEASES_URL,
            },
            UpdateSource {
                title: "GitHub Mirror Releases",
                description: "Download the latest release package from GitHub.",
                link_url: HYDROXY_GITHUB_RELEASES_URL,
            },
            UpdateSource {
                title: "Flathub (Linux Flatpak)",
                description: "Update via Flatpak / Flathub on Linux desktops.",
                link_url: HYDROXY_FLATHUB_URL,
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_prerelease_and_stable_versions() {
        assert!(is_newer_version("0.1.0-beta.5", "v0.1.0-beta.6"));
        assert!(is_newer_version("0.1.0-beta.5", "v0.1.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0-beta.9"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
    }
}
