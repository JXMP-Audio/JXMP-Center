//! Diagnostics: what is wrong with the installed products and how to fix it.

use crate::catalog::Catalog;
use crate::ops::{glob_match, writable, Op};
use crate::places::Places;
use crate::receipt::{Kind, Receipt};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    /// error | warn | info
    pub level: String,
    /// missing | legacy | not-executable | unmanaged | duplicate | not-writable (the UI words it)
    pub code: String,
    pub product: String,
    pub path: String,
    /// Steps that fix it (empty = nothing automatic; the UI may offer a reinstall)
    pub fix: Vec<Op>,
}

fn finding(level: &str, code: &str, product: &str, path: &Path, fix: Vec<Op>) -> Finding {
    Finding { level: level.into(), code: code.into(), product: product.into(), path: path.to_string_lossy().into_owned(), fix }
}

/// Other VST3 folders a host may also scan, where a second copy of our bundles would clash
pub fn other_vst3_dirs(places: &Places) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = if cfg!(windows) {
        let mut d = vec![];
        if let Some(c) = std::env::var_os("CommonProgramFiles") {
            d.push(PathBuf::from(c).join("VST3"));
        }
        if let Some(l) = dirs::data_local_dir() {
            d.push(l.join(r"Programs\Common\VST3"));
        }
        d
    } else {
        vec![places.home.join(".vst3"), PathBuf::from("/usr/lib/vst3"), PathBuf::from("/usr/local/lib/vst3")]
    };
    v.retain(|d| d != &places.vst3);
    v
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(true)
}

fn files_matching(item: &Path, pattern: &str) -> Vec<PathBuf> {
    fn walk(p: &Path, rel: String, pattern: &str, out: &mut Vec<PathBuf>) {
        if glob_match(pattern, &rel) && p.is_file() {
            out.push(p.to_path_buf());
        }
        if p.is_dir() {
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                walk(&e.path(), format!("{rel}/{}", e.file_name().to_string_lossy()), pattern, out);
            }
        }
    }
    let mut out = vec![];
    let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    walk(item, name, pattern, &mut out);
    out
}

pub fn diagnose(catalog: &Catalog, receipts: &[Receipt], places: &Places, platform: &str, other_vst3: &[PathBuf]) -> Vec<Finding> {
    let mut out = vec![];
    for dir in [&places.programs, &places.vst3] {
        if !writable(dir) {
            // Windows asks for admin rights when installing into Program Files or Common Files (the default
            // programs and VST3 folders), so that is only worth a note
            let level = if cfg!(windows) { "info" } else { "error" };
            out.push(finding(level, "not-writable", "", dir, vec![]));
        }
    }
    for p in &catalog.products {
        let receipt = receipts.iter().find(|r| r.product == p.id);
        let Some(pl) = p.platforms.get(platform) else { continue };
        if let Some(r) = receipt {
            for e in &r.entries {
                if matches!(e.kind, Kind::Program | Kind::Plugin | Kind::Shortcut) && !Path::new(&e.path).exists() {
                    out.push(finding("warn", "missing", &p.id, Path::new(&e.path), vec![]));
                }
            }
            if platform != "windows" {
                for c in pl.components.iter().filter(|c| r.components.contains(&c.id)) {
                    for e in r.entries.iter().filter(|e| e.component == c.id && Path::new(&e.path).exists()) {
                        for pat in &c.executable {
                            #[cfg(unix)]
                            for f in files_matching(Path::new(&e.path), pat) {
                                if !is_executable(&f) {
                                    out.push(finding(
                                        "warn",
                                        "not-executable",
                                        &p.id,
                                        &f,
                                        vec![Op::Executable { item: PathBuf::from(&e.path), pattern: pat.clone() }],
                                    ));
                                }
                            }
                            #[cfg(not(unix))]
                            let _ = (files_matching(Path::new(&e.path), pat), pat);
                        }
                    }
                }
            }
        }
        for l in &p.legacy {
            let path = places.expand(l, &p.id);
            if path.exists() {
                out.push(finding("warn", "legacy", &p.id, &path, vec![Op::Remove { path: path.clone(), kind: Kind::Plugin }]));
            }
        }
        // our bundles: installed by hand here, or a second copy in another VST3 folder
        let bundles: Vec<&String> = pl
            .components
            .iter()
            .filter(|c| c.to.starts_with("{vst3}"))
            .flat_map(|c| c.items.iter())
            .filter(|i| i.ends_with(".vst3"))
            .collect();
        for b in &bundles {
            let here = places.vst3.join(b);
            let recorded = receipt.is_some_and(|r| r.entries.iter().any(|e| Path::new(&e.path) == here));
            if here.exists() && !recorded {
                out.push(finding("info", "unmanaged", &p.id, &here, vec![]));
            }
            for d in other_vst3 {
                let there = d.join(b);
                if there.exists() {
                    let fix = if writable(d) { vec![Op::Remove { path: there.clone(), kind: Kind::Plugin }] } else { vec![] };
                    out.push(finding("warn", "duplicate", &p.id, &there, fix));
                }
            }
        }
    }
    out
}
