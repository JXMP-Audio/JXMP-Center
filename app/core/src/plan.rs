//! Planning installs, updates, uninstalls and moves from the catalog and the receipt.

use crate::catalog::{Platform, Product};
use crate::ops::Op;
use crate::places::Places;
use crate::receipt::{Kind, Receipt};
use crate::system::{self, RegValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub struct InstallInput<'a> {
    pub product: &'a Product,
    /// "linux" | "windows"
    pub platform_name: &'a str,
    pub platform: &'a Platform,
    pub places: &'a Places,
    pub components: &'a [String],
    /// Asset key → the folder it was unpacked into
    pub unpacked: &'a BTreeMap<String, PathBuf>,
    /// Asset key → the downloaded file (for "$asset" items)
    pub downloaded: &'a BTreeMap<String, PathBuf>,
    pub version: &'a str,
    /// The JXMP Center program, for the Windows "Uninstall" entry
    pub center_exe: Option<&'a Path>,
    pub lang: &'a str,
    /// The receipt of the version installed now (an update replaces it)
    pub previous: Option<&'a Receipt>,
    /// Folders chosen for this install: component → folder (empty = the receipt's or the default places)
    pub locations: &'a BTreeMap<String, PathBuf>,
    /// Icon URL → the downloaded file (shortcuts whose icon is a URL)
    pub icons: &'a BTreeMap<String, PathBuf>,
}

/// A shortcut icon given as a URL (it is downloaded and installed next to the program)
pub fn icon_url(sc: &crate::catalog::Shortcut) -> Option<&str> {
    sc.icon.as_deref().filter(|x| x.starts_with("https://") || x.starts_with("http://"))
}

/// Where a URL icon is installed: in the folder of the shortcut's component, under the URL's file name.
/// Windows shortcuts take only .ico files.
pub fn icon_file(i: &InstallInput, sc: &crate::catalog::Shortcut) -> Option<PathBuf> {
    let url = icon_url(sc)?;
    let name = url.split(['?', '#']).next()?.rsplit('/').next().filter(|n| !n.is_empty())?;
    if i.platform_name == "windows" && !name.to_lowercase().ends_with(".ico") {
        return None;
    }
    let c = i.platform.components.iter().find(|c| c.id == sc.component())?;
    Some(component_dir(i, c).join(name))
}

/// Where a component goes: next to an adopted file, the folder chosen now, the folder chosen at the first
/// install, or the default place
pub fn component_dir(i: &InstallInput, c: &crate::catalog::Component) -> PathBuf {
    if let Some(dir) = i.previous.and_then(|p| p.adopted.get(&c.id)).and_then(|a| a.parent()) {
        return dir.to_path_buf();
    }
    if let Some(d) = i.locations.get(&c.id).or_else(|| i.previous.and_then(|p| p.locations.get(&c.id))) {
        return d.clone();
    }
    i.places.expand(&c.to, &i.product.id)
}

/// The file a shortcut starts, following the component to wherever it was installed
pub fn shortcut_target(i: &InstallInput, sc: &crate::catalog::Shortcut) -> PathBuf {
    let usual = i.places.expand(&sc.target, &i.product.id);
    if let Some(a) = i.previous.and_then(|p| p.adopted.get(sc.component())) {
        return a.clone();
    }
    match i.platform.components.iter().find(|c| c.id == sc.component()) {
        Some(c) => {
            let default_dir = i.places.expand(&c.to, &i.product.id);
            match usual.strip_prefix(&default_dir) {
                Ok(rest) => component_dir(i, c).join(rest),
                Err(_) => usual,
            }
        }
        None => usual,
    }
}

/// The folders this install puts each component in (kept in the receipt)
pub fn chosen_locations(i: &InstallInput) -> BTreeMap<String, PathBuf> {
    i.platform
        .components
        .iter()
        .filter(|c| i.components.contains(&c.id))
        .filter(|c| i.locations.contains_key(&c.id) || i.previous.is_some_and(|p| p.locations.contains_key(&c.id)))
        .map(|c| (c.id.clone(), component_dir(i, c)))
        .collect()
}

fn kind_of(component: &str) -> Kind {
    if component == "program" {
        Kind::Program
    } else {
        Kind::Plugin
    }
}

/// The steps that install the chosen components
pub fn plan_install(i: &InstallInput) -> Result<Vec<Op>, String> {
    let mut ops = vec![];
    let windows = i.platform_name == "windows";
    let id = &i.product.id;
    for c in i.platform.components.iter().filter(|c| i.components.contains(&c.id)) {
        let key = c.asset_key();
        let adopted = i.previous.and_then(|p| p.adopted.get(&c.id));
        let to = component_dir(i, c);
        let src_root = match i.unpacked.get(key) {
            Some(u) if i.platform.root.is_empty() => u.clone(),
            Some(u) => u.join(&i.platform.root),
            None => return Err(format!("{}: the file \"{key}\" was not downloaded", c.id)),
        };
        // (source, name it gets, name the catalog's patterns know it by)
        let mut items: Vec<(PathBuf, String, String)> = vec![];
        for it in &c.items {
            if it == "$asset" {
                let f = i.downloaded.get(key).ok_or_else(|| format!("{}: nothing downloaded", c.id))?;
                let usual = c
                    .rename
                    .clone()
                    .unwrap_or_else(|| f.file_name().unwrap_or_default().to_string_lossy().into_owned());
                let name = adopted.and_then(|a| a.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| usual.clone());
                items.push((f.clone(), name, usual));
            } else if it == "*" {
                let mut names: Vec<String> = fs::read_dir(&src_root)
                    .map_err(|e| format!("{}: {e}", src_root.display()))?
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                for n in names {
                    items.push((src_root.join(&n), n.clone(), n));
                }
            } else {
                let p = src_root.join(it);
                if !p.exists() {
                    return Err(format!("the release has no {it} (looked in {})", src_root.display()));
                }
                items.push((p, it.clone(), it.clone()));
            }
        }
        for (from, name, _) in &items {
            ops.push(Op::Copy { from: from.clone(), to: to.join(name), kind: kind_of(&c.id), component: c.id.clone() });
        }
        if !windows {
            for pat in &c.executable {
                // the pattern's first segment names the copied item (or is a wildcard)
                for (_, name, usual) in &items {
                    let mut parts = pat.splitn(2, '/');
                    let first = parts.next().unwrap_or("");
                    if crate::ops::glob_match(first, usual) {
                        // the pattern, with its first segment naming the file as it is called here
                        let pattern = match parts.next() {
                            Some(rest) => format!("{name}/{rest}"),
                            None => name.clone(),
                        };
                        ops.push(Op::Executable { item: to.join(name), pattern });
                    }
                }
            }
        }
    }

    // icons given as URLs, next to the program (not for an adopted program: it keeps its own menu entries)
    for sc in i.platform.shortcuts.iter().filter(|s| i.components.iter().any(|c| c == s.component())) {
        if i.previous.is_some_and(|p| p.adopted.contains_key(sc.component())) {
            continue;
        }
        if let (Some(url), Some(to)) = (icon_url(sc), icon_file(i, sc)) {
            if let Some(from) = i.icons.get(url) {
                ops.push(Op::Copy { from: from.clone(), to, kind: kind_of(sc.component()), component: sc.component().into() });
            }
        }
    }

    // old bundles of this product
    for l in &i.product.legacy {
        let p = i.places.expand(l, id);
        if p.exists() {
            ops.push(Op::Remove { path: p, kind: Kind::Plugin });
        }
    }

    ops.extend(plan_links(i));

    // an update: whatever the old version had and the new one does not
    if let Some(prev) = i.previous {
        let new_targets: Vec<String> = ops
            .iter()
            .filter_map(|o| o.target().map(|t| t.to_string_lossy().into_owned()))
            .chain(ops.iter().filter_map(|o| if let Op::RegSet { key, .. } = o { Some(key.clone()) } else { None }))
            .collect();
        for e in &prev.entries {
            if new_targets.contains(&e.path) {
                continue;
            }
            if e.kind == Kind::Shortcut && prev.adopted.contains_key(&e.component) {
                continue;
            }
            match e.kind {
                Kind::Program | Kind::Plugin | Kind::Shortcut => {
                    ops.push(Op::Remove { path: PathBuf::from(&e.path), kind: e.kind })
                }
                Kind::Registry => ops.push(Op::RegDelete { key: e.path.clone() }),
                _ => {}
            }
        }
    }
    Ok(ops)
}

/// Shortcuts and (Windows) the "Apps & features" entry. Also used after a move: they point at the new place.
/// Only `product`, `platform*`, `places`, `components`, `version`, `center_exe` and `lang` are read.
pub fn plan_links(i: &InstallInput) -> Vec<Op> {
    let mut ops = vec![];
    let windows = i.platform_name == "windows";
    let id = &i.product.id;
    // shortcuts
    // an adopted program keeps the menu entries it came with
    let adopted = |c: &str| i.previous.is_some_and(|p| p.adopted.contains_key(c));
    for sc in i.platform.shortcuts.iter().filter(|s| i.components.iter().any(|c| c == s.component()) && !adopted(s.component())) {
        let target = shortcut_target(i, sc);
        let icon = if icon_url(sc).is_some() {
            icon_file(i, sc).map(|p| p.to_string_lossy().into_owned())
        } else {
            sc.icon.as_ref().map(|x| {
                if x.contains('{') { i.places.expand(x, id).to_string_lossy().into_owned() } else { x.clone() }
            })
        };
        if windows {
            if sc.start_menu.unwrap_or(true) {
                let path = i.places.start_menu.join("JXMP Audio").join(format!("{}.lnk", sc.name));
                ops.push(Op::Lnk { path, target: target.clone(), icon: icon.clone(), component: sc.component().into() });
            }
            if sc.desktop {
                let path = i.places.desktop.join(format!("{}.lnk", sc.name));
                ops.push(Op::Lnk { path, target: target.clone(), icon: icon.clone(), component: sc.component().into() });
            }
        } else {
            let path = i.places.applications.join(format!("jxmp-{}-{}.desktop", id, system::slug(&sc.name)));
            let text = system::desktop_file(id, sc, &target, icon.as_deref(), i.lang);
            ops.push(Op::WriteFile { path, text, kind: Kind::Shortcut, component: sc.component().into() });
        }
    }

    // Windows: an entry in "Apps & features" whose Uninstall opens JXMP Center
    if windows {
        let location = i
            .platform
            .components
            .iter()
            .find(|c| c.id == "program" && i.components.contains(&c.id))
            .map(|c| component_dir(i, c))
            .unwrap_or_else(|| i.places.vst3.clone());
        let mut values = vec![
            RegValue { name: "DisplayName".into(), data: i.product.name.clone(), dword: false },
            RegValue { name: "DisplayVersion".into(), data: i.version.into(), dword: false },
            RegValue { name: "Publisher".into(), data: "JXMP Audio".into(), dword: false },
            RegValue { name: "InstallLocation".into(), data: location.to_string_lossy().into_owned(), dword: false },
            RegValue { name: "NoModify".into(), data: "1".into(), dword: true },
            RegValue { name: "NoRepair".into(), data: "1".into(), dword: true },
        ];
        if let Some(exe) = i.center_exe {
            values.push(RegValue {
                name: "UninstallString".into(),
                data: format!("\"{}\" --uninstall {id}", exe.display()),
                dword: false,
            });
            values.push(RegValue { name: "DisplayIcon".into(), data: exe.to_string_lossy().into_owned(), dword: false });
        }
        ops.push(Op::RegSet { key: system::uninstall_key(id), values, component: "program".into() });
    }

    ops
}

/// What the user ticked in the uninstall dialog
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub program: bool,
    pub plugins: bool,
    pub shortcuts: bool,
    pub registry: bool,
    pub settings: bool,
    pub user_data: bool,
}

impl Choice {
    pub fn all(&self, kind: Kind) -> bool {
        match kind {
            Kind::Program => self.program,
            Kind::Plugin => self.plugins,
            Kind::Shortcut => self.shortcuts,
            Kind::Registry => self.registry,
            Kind::Settings => self.settings,
            Kind::UserData => self.user_data,
        }
    }

    /// Everything except the user's own settings and files
    pub fn keep_user_data() -> Choice {
        Choice { program: true, plugins: true, shortcuts: true, registry: true, settings: false, user_data: false }
    }
}

/// One group in the uninstall dialog: what is there to delete
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub kind: Kind,
    /// Paths or registry keys that exist now
    pub items: Vec<String>,
    /// Labels from the catalog (user data)
    pub labels: Vec<String>,
}

fn user_data(product: &Product, platform: &str, places: &Places, lang: &str) -> Vec<(Kind, PathBuf, String)> {
    product
        .user_data
        .get(platform)
        .into_iter()
        .flatten()
        .map(|u| {
            let kind = if u.kind == "settings" { Kind::Settings } else { Kind::UserData };
            (kind, places.expand(&u.path, &product.id), u.label.get(lang).to_string())
        })
        .collect()
}

/// What an uninstall could delete, grouped for the dialog
pub fn uninstall_groups(receipt: &Receipt, product: &Product, places: &Places, lang: &str) -> Vec<Group> {
    let mut groups: BTreeMap<Kind, Group> = BTreeMap::new();
    for e in &receipt.entries {
        let present = if e.kind == Kind::Registry { true } else { Path::new(&e.path).exists() };
        if present {
            groups
                .entry(e.kind)
                .or_insert_with(|| Group { kind: e.kind, items: vec![], labels: vec![] })
                .items
                .push(e.path.clone());
        }
    }
    for (kind, path, label) in user_data(product, &receipt.platform, places, lang) {
        if path.exists() {
            let g = groups.entry(kind).or_insert_with(|| Group { kind, items: vec![], labels: vec![] });
            g.items.push(path.to_string_lossy().into_owned());
            g.labels.push(label);
        }
    }
    groups.into_values().collect()
}

/// The steps that uninstall what was chosen
pub fn plan_uninstall(receipt: &Receipt, product: &Product, places: &Places, choice: Choice) -> Vec<Op> {
    let mut ops = vec![];
    for e in &receipt.entries {
        if !choice.all(e.kind) {
            continue;
        }
        match e.kind {
            Kind::Registry => ops.push(Op::RegDelete { key: e.path.clone() }),
            k => ops.push(Op::Remove { path: PathBuf::from(&e.path), kind: k }),
        }
    }
    for (kind, path, _) in user_data(product, &receipt.platform, places, "en") {
        if choice.all(kind) {
            ops.push(Op::Remove { path, kind });
        }
    }
    // folders that were created for the product and are empty now
    let mut parents: Vec<PathBuf> = receipt
        .entries
        .iter()
        .filter(|e| choice.all(e.kind) && matches!(e.kind, Kind::Program | Kind::Shortcut))
        .filter(|e| !receipt.adopted.contains_key(&e.component))
        .filter_map(|e| Path::new(&e.path).parent().map(Path::to_path_buf))
        .collect();
    parents.sort();
    parents.dedup();
    for p in parents {
        if !places.protected().contains(&p.as_path()) {
            ops.push(Op::RemoveIfEmpty { path: p });
        }
    }
    ops
}

/// The steps that move an installed product after the user changed a folder: its files go along,
/// shortcuts and the registry entry are written again for the new place.
pub fn plan_move(receipt: &Receipt, old: &Places, new: &Places) -> Vec<Op> {
    let roots = [(&old.programs, &new.programs), (&old.vst3, &new.vst3), (&old.clap, &new.clap)];
    let mut ops = vec![];
    for e in &receipt.entries {
        if !matches!(e.kind, Kind::Program | Kind::Plugin) {
            continue;
        }
        let p = Path::new(&e.path);
        for (o, n) in roots {
            if o != n {
                if let Ok(rest) = p.strip_prefix(o) {
                    ops.push(Op::Move { from: p.to_path_buf(), to: n.join(rest), kind: e.kind, component: e.component.clone() });
                    break;
                }
            }
        }
    }
    ops
}

/// After a move: the old receipt with its paths moved, shortcuts and registry left out (they are planned anew).
/// The folders chosen at install time and adopted files go along, else shortcuts and updates would still
/// point at the old place.
pub fn moved_receipt(receipt: &Receipt, moves: &[Op]) -> Receipt {
    let mut r = receipt.clone();
    for m in moves {
        let Op::Move { from, to, component, .. } = m else { continue };
        for e in &mut r.entries {
            if Path::new(&e.path) == from.as_path() {
                e.path = to.to_string_lossy().into_owned();
            }
        }
        if let (Some(loc), Some(from_dir), Some(to_dir)) = (r.locations.get_mut(component), from.parent(), to.parent()) {
            if loc.as_path() == from_dir {
                *loc = to_dir.to_path_buf();
            }
        }
        if let Some(a) = r.adopted.get_mut(component) {
            if a == from {
                *a = to.clone();
            }
        }
    }
    r
}
