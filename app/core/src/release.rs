//! GitHub releases: what the API returns and which files of a release a product needs.

use crate::catalog::{Platform, Product};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    /// "sha256:<hex>" (GitHub fills this in for new uploads)
    #[serde(default)]
    pub digest: Option<String>,
}

impl Asset {
    pub fn sha256(&self) -> Option<&str> {
        self.digest.as_deref().and_then(|d| d.strip_prefix("sha256:"))
    }
}

/// The API URL of a repository's latest release
pub fn latest_url(repo: &str) -> String {
    format!("https://api.github.com/repos/{repo}/releases/latest")
}

pub fn list_url(repo: &str) -> String {
    format!("https://api.github.com/repos/{repo}/releases?per_page=10")
}

/// For each asset key the product's components need on this platform, the matching release asset
pub fn pick_assets(
    platform: &Platform,
    release: &Release,
    components: &[String],
) -> Result<BTreeMap<String, Asset>, String> {
    let patterns = platform.asset_patterns();
    let mut out = BTreeMap::new();
    for c in platform.components.iter().filter(|c| components.contains(&c.id)) {
        let key = c.asset_key().to_string();
        if out.contains_key(&key) {
            continue;
        }
        let pat = patterns
            .get(&key)
            .ok_or_else(|| format!("the catalog names no asset \"{key}\" for {}", c.id))?;
        let re = regex_lite::Regex::new(pat).map_err(|e| format!("asset pattern {pat}: {e}"))?;
        let a = release
            .assets
            .iter()
            .find(|a| re.is_match(&a.name))
            .ok_or_else(|| format!("release {} has no file matching {pat}", release.tag_name))?;
        out.insert(key, a.clone());
    }
    Ok(out)
}

/// The components installed by default: all that are not optional
pub fn default_components(platform: &Platform) -> Vec<String> {
    platform.components.iter().filter(|c| !c.optional).map(|c| c.id.clone()).collect()
}

/// Whether the product can be installed here at all
pub fn platform_of<'a>(product: &'a Product, platform: &str) -> Option<&'a Platform> {
    if product.status != "available" {
        return None;
    }
    product.platforms.get(platform)
}

/// Newest first by the date each was published. GitHub lists releases by when their tag was created, so a release
/// made from an older commit but published later (two builds the same day) would otherwise come second.
pub fn newest_first(list: &mut [Release]) {
    list.sort_by(|a, b| b.published_at.cmp(&a.published_at));
}
