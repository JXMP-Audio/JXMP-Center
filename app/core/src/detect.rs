//! Products installed without JXMP Center (by hand, an AppImage from the website): found, recognised by their
//! checksum where possible, and taken over where they are, so updates replace them in place.

use crate::catalog::{Catalog, Component};
use crate::places::Places;
use crate::receipt::{Entry, Kind, Receipt};
use crate::release::Release;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    pub product: String,
    pub components: Vec<String>,
    pub entries: Vec<Entry>,
    /// Single-file components found outside the usual place: component → the file
    pub adopted: BTreeMap<String, PathBuf>,
    /// Filled in by `version_by_hash` when a file matches a release
    pub version: Option<String>,
}

impl Detected {
    pub fn into_receipt(self, platform: &str) -> Receipt {
        Receipt {
            product: self.product,
            version: self.version.unwrap_or_default(),
            platform: platform.into(),
            components: self.components,
            assets: vec![],
            installed_at: crate::receipt::now(),
            entries: self.entries,
            adopted: self.adopted,
            locations: BTreeMap::new(),
        }
    }
}

/// Absolute paths in the Exec line of a .desktop file
fn exec_paths(desktop: &str) -> Vec<String> {
    desktop
        .lines()
        .filter_map(|l| l.strip_prefix("Exec="))
        .flat_map(|l| l.split_whitespace().map(|t| t.trim_matches('"').replace("\\\\", "\\").to_string()).collect::<Vec<_>>())
        .filter(|t| t.starts_with('/'))
        .collect()
}

fn desktop_files(places: &Places) -> Vec<(PathBuf, String)> {
    let mut v: Vec<(PathBuf, String)> = fs::read_dir(&places.applications)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
        .filter_map(|p| Some((p.clone(), fs::read_to_string(&p).ok()?)))
        .collect();
    v.sort();
    v
}

fn is_appimage(p: &Path) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("appimage")) && p.is_file()
}

/// A downloaded single file (an AppImage) of this product: referenced by a .desktop file or in the usual folders
fn find_single_file(id: &str, c: &Component, places: &Places, desktops: &[(PathBuf, String)]) -> Option<PathBuf> {
    let own = places.expand(&c.to, id).join(c.rename.clone().unwrap_or_default());
    if own.is_file() {
        return Some(own);
    }
    let named = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(id));
    for (_, text) in desktops {
        for p in exec_paths(text) {
            let p = PathBuf::from(p);
            if named(&p) && is_appimage(&p) {
                return Some(p);
            }
        }
    }
    for dir in [places.home.join("AppImages"), places.home.join("Applications"), places.home.join(".local/bin")] {
        let mut found: Vec<PathBuf> =
            fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| named(p) && is_appimage(p)).collect();
        found.sort();
        if let Some(f) = found.pop() {
            return Some(f);
        }
    }
    None
}

/// Products with no receipt that are on this computer anyway
pub fn detect(catalog: &Catalog, receipts: &[Receipt], places: &Places, platform: &str) -> Vec<Detected> {
    let desktops = desktop_files(places);
    let mut out = vec![];
    for p in catalog.products.iter().filter(|p| p.status == "available") {
        if receipts.iter().any(|r| r.product == p.id) {
            continue;
        }
        let Some(pl) = p.platforms.get(platform) else { continue };
        let mut d = Detected { product: p.id.clone(), components: vec![], entries: vec![], adopted: BTreeMap::new(), version: None };
        for c in &pl.components {
            let kind = if c.id == "program" { Kind::Program } else { Kind::Plugin };
            let mut paths = vec![];
            if c.items.iter().any(|i| i == "$asset") {
                if let Some(f) = find_single_file(&p.id, c, places, &desktops) {
                    if f.parent() != Some(places.expand(&c.to, &p.id).as_path()) {
                        d.adopted.insert(c.id.clone(), f.clone());
                    }
                    // its menu entries and file handlers go with it
                    let s = f.to_string_lossy().into_owned();
                    for (dp, text) in &desktops {
                        if exec_paths(text).iter().any(|x| x == &s) {
                            d.entries.push(Entry { kind: Kind::Shortcut, path: dp.to_string_lossy().into(), component: c.id.clone() });
                        }
                    }
                    paths.push(f);
                }
            } else if c.items.iter().all(|i| i != "*") {
                let to = places.expand(&c.to, &p.id);
                // plugins: each bundle; a program: its main file must be there
                let need: Vec<&String> = if kind == Kind::Plugin { c.items.iter().collect() } else { c.items.iter().take(1).collect() };
                if need.iter().all(|i| to.join(i).exists()) {
                    paths = if kind == Kind::Plugin { need.iter().map(|i| to.join(i)).collect() } else { c.items.iter().map(|i| to.join(i)).filter(|x| x.exists()).collect() };
                }
            } else {
                let to = places.expand(&c.to, &p.id);
                if to.is_dir() && fs::read_dir(&to).map(|mut x| x.next().is_some()).unwrap_or(false) {
                    paths = fs::read_dir(&to).into_iter().flatten().flatten().map(|e| e.path()).collect();
                }
            }
            if !paths.is_empty() {
                d.components.push(c.id.clone());
                for x in paths {
                    d.entries.push(Entry { kind, path: x.to_string_lossy().into(), component: c.id.clone() });
                }
            }
        }
        if !d.components.is_empty() {
            out.push(d);
        }
    }
    out
}

/// The release a file came from, by the sha256 GitHub publishes for each asset
pub fn version_by_hash(file: &Path, releases: &[Release]) -> Option<String> {
    let sum = crate::archive::sha256_file(file).ok()?;
    releases
        .iter()
        .find(|r| r.assets.iter().any(|a| a.sha256().is_some_and(|h| h.eq_ignore_ascii_case(&sum))))
        .map(|r| r.tag_name.clone())
}

/// A running process that uses one of these files or folders (Linux: its program, or the AppImage it came
/// from, which also covers programs it started, e.g. Cubase from StudioWine). Its name, or None.
pub fn in_use(paths: &[PathBuf]) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let me = std::process::id().to_string();
        for e in fs::read_dir("/proc").ok()?.flatten() {
            let pid = e.file_name().to_string_lossy().into_owned();
            if !pid.chars().all(|c| c.is_ascii_digit()) || pid == me {
                continue;
            }
            let exe = fs::read_link(e.path().join("exe")).ok();
            let env = fs::read(e.path().join("environ")).unwrap_or_default();
            let appimage = env
                .split(|b| *b == 0)
                .find_map(|kv| kv.strip_prefix(b"APPIMAGE=").map(|v| PathBuf::from(String::from_utf8_lossy(v).into_owned())));
            let hit = paths.iter().any(|p| {
                exe.as_ref().is_some_and(|x| x.starts_with(p)) || appimage.as_ref().is_some_and(|a| a == p)
            });
            if hit {
                let name = fs::read_to_string(e.path().join("comm")).unwrap_or_default();
                return Some(format!("{} ({pid})", name.trim()));
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = paths;
        None
    }
}
