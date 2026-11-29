//! The install receipt: everything an install created, so uninstalling and moving are exact.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Program files (a folder in {programs})
    Program,
    /// VST3 / CLAP bundles
    Plugin,
    /// .desktop files, Start menu and desktop shortcuts
    Shortcut,
    /// Windows registry keys (the "Apps & features" entry)
    Registry,
    /// The product's own settings
    Settings,
    /// The user's files (patches, presets)
    UserData,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    /// A path, or for Registry the key (e.g. HKCU\Software\…)
    pub path: String,
    pub component: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub product: String,
    /// The release tag
    pub version: String,
    pub platform: String,
    pub components: Vec<String>,
    /// Release files it came from
    pub assets: Vec<String>,
    /// Seconds since 1970
    pub installed_at: u64,
    pub entries: Vec<Entry>,
    /// Taken over from an install made without JXMP Center: single-file components stay where they were
    /// (component → the file), and their own menu entries are left alone on updates
    #[serde(default)]
    pub adopted: BTreeMap<String, PathBuf>,
    /// Folders chosen at install time: component → folder (instead of the default places)
    #[serde(default)]
    pub locations: BTreeMap<String, PathBuf>,
}

impl Receipt {
    pub fn file(dir: &Path, product: &str) -> PathBuf {
        dir.join(format!("{product}.json"))
    }

    pub fn load(dir: &Path, product: &str) -> Option<Receipt> {
        let s = fs::read_to_string(Self::file(dir, product)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn load_all(dir: &Path) -> Vec<Receipt> {
        let mut out: Vec<Receipt> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
            .collect();
        out.sort_by(|a: &Receipt, b| a.product.cmp(&b.product));
        out
    }

    /// Written to a temporary file first, so a crash never leaves half a receipt
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = Self::file(dir, &self.product);
        let tmp = path.with_extension("json.tmp");
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, s).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn delete(dir: &Path, product: &str) {
        let _ = fs::remove_file(Self::file(dir, product));
    }

    /// Adds entries, keeping each path once
    pub fn add(&mut self, entries: Vec<Entry>) {
        for e in entries {
            if !self.entries.iter().any(|x| x.path == e.path && x.kind == e.kind) {
                self.entries.push(e);
            }
        }
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
