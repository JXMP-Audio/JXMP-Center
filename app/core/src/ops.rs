//! Install and uninstall work as a list of steps (a plan). Planning never touches the disk; `execute` does,
//! reports every step to the console and returns what it created for the receipt.

use crate::log::{Level, Log};
use crate::places::Places;
use crate::receipt::{Entry, Kind};
use crate::system::{self, RegValue};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Component as PathPart, Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Copies a file or folder, replacing what is there
    Copy { from: PathBuf, to: PathBuf, kind: Kind, component: String },
    /// Moves a file or folder (changing the install location)
    Move { from: PathBuf, to: PathBuf, kind: Kind, component: String },
    /// Makes files inside `item` matching `pattern` (relative to the item's folder, * wildcards) executable
    Executable { item: PathBuf, pattern: String },
    /// Writes a text file (a .desktop entry)
    WriteFile { path: PathBuf, text: String, kind: Kind, component: String },
    /// A Windows .lnk shortcut
    Lnk { path: PathBuf, target: PathBuf, icon: Option<String>, component: String },
    /// A Windows registry key with values
    RegSet { key: String, values: Vec<RegValue>, component: String },
    /// Deletes a file or folder
    Remove { path: PathBuf, kind: Kind },
    /// Deletes a folder if nothing is left in it
    RemoveIfEmpty { path: PathBuf },
    RegDelete { key: String },
}

impl Op {
    /// The path this step writes to (to decide whether it needs admin rights)
    pub fn target(&self) -> Option<&Path> {
        match self {
            Op::Copy { to, .. } | Op::Move { to, .. } => Some(to),
            Op::WriteFile { path, .. } | Op::Lnk { path, .. } => Some(path),
            Op::Remove { path, .. } | Op::RemoveIfEmpty { path } => Some(path),
            Op::Executable { item, .. } => Some(item),
            Op::RegSet { .. } | Op::RegDelete { .. } => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Op::Copy { to, .. } => format!("install {}", to.display()),
            Op::Move { from, to, .. } => format!("move {} → {}", from.display(), to.display()),
            Op::Executable { item, pattern } => format!("make executable {}/{pattern}", item.display()),
            Op::WriteFile { path, .. } => format!("write {}", path.display()),
            Op::Lnk { path, .. } => format!("shortcut {}", path.display()),
            Op::RegSet { key, .. } => format!("registry {key}"),
            Op::Remove { path, .. } => format!("delete {}", path.display()),
            Op::RemoveIfEmpty { path } => format!("delete the empty folder {}", path.display()),
            Op::RegDelete { key } => format!("delete registry {key}"),
        }
    }
}

/// Refuses to delete anything that is not clearly a product's own file: no relative paths, no shallow paths,
/// none of the chosen or system folders themselves and nothing that contains one of them.
pub fn safe_to_remove(path: &Path, places: &Places) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    if path.components().any(|c| matches!(c, PathPart::ParentDir)) {
        return Err(format!("{} contains ..", path.display()));
    }
    let depth = path.components().filter(|c| matches!(c, PathPart::Normal(_))).count();
    if depth < 2 {
        return Err(format!("{} is too close to the root", path.display()));
    }
    for p in places.protected() {
        if p.starts_with(path) {
            return Err(format!("{} holds {}", path.display(), p.display()));
        }
    }
    Ok(())
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn remove_any(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

fn copy_any(from: &Path, to: &Path, log: Log, count: &mut usize) -> io::Result<()> {
    let m = fs::symlink_metadata(from)?;
    if m.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_any(&e.path(), &to.join(e.file_name()), log, count)?;
        }
    } else if m.file_type().is_symlink() {
        let link = fs::read_link(from)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&link, to)?;
        #[cfg(not(unix))]
        fs::copy(from.parent().unwrap_or(Path::new(".")).join(link), to)?;
    } else {
        fs::copy(from, to)?;
        *count += 1;
        if *count % 200 == 0 {
            log(Level::Detail, &format!("… {count} files"));
        }
    }
    Ok(())
}

/// `*` matches within one path segment
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let ps: Vec<&str> = pattern.split('/').collect();
    let xs: Vec<&str> = path.split('/').collect();
    ps.len() == xs.len() && ps.iter().zip(xs.iter()).all(|(p, x)| seg_match(p.as_bytes(), x.as_bytes()))
}

fn seg_match(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') => (0..=s.len()).any(|i| seg_match(&p[1..], &s[i..])),
        Some(c) => s.first() == Some(c) && seg_match(&p[1..], &s[1..]),
    }
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>) {
    out.push((dir.to_path_buf(), rel.to_string()));
    if fs::symlink_metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            walk(&e.path(), &format!("{rel}/{name}"), out);
        }
    }
}

fn make_executable(item: &Path, pattern: &str, log: Log) -> Result<(), String> {
    let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut all = Vec::new();
    walk(item, &name, &mut all);
    for (p, rel) in all {
        if glob_match(pattern, &rel) && p.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&p).map_err(|e| e.to_string())?.permissions().mode();
                fs::set_permissions(&p, fs::Permissions::from_mode(mode | 0o755))
                    .map_err(|e| format!("{}: {e}", p.display()))?;
                log(Level::Detail, &format!("executable {}", p.display()));
            }
            #[cfg(not(unix))]
            let _ = &log;
        }
    }
    Ok(())
}

/// What one step did
pub struct Done {
    pub created: Vec<Entry>,
    /// Paths and keys that are gone now
    pub removed: Vec<String>,
}

/// Runs one step
pub fn run(op: &Op, places: &Places, log: Log) -> Result<Done, String> {
    let mut done = Done { created: vec![], removed: vec![] };
    let s = |p: &Path| p.to_string_lossy().into_owned();
    match op {
        Op::Copy { from, to, kind, component } => {
            log(Level::Step, &format!("Installing {}", to.display()));
            if exists(to) {
                safe_to_remove(to, places)?;
                remove_any(to).map_err(|e| format!("{}: {e}", to.display()))?;
                log(Level::Detail, &format!("replaced the old {}", to.display()));
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            let mut n = 0;
            copy_any(from, to, log, &mut n).map_err(|e| format!("{}: {e}", to.display()))?;
            log(Level::Detail, &format!("{n} files"));
            done.created.push(Entry { kind: *kind, path: s(to), component: component.clone() });
        }
        Op::Move { from, to, kind, component } => {
            log(Level::Step, &format!("Moving {} → {}", from.display(), to.display()));
            if exists(to) {
                safe_to_remove(to, places)?;
                remove_any(to).map_err(|e| format!("{}: {e}", to.display()))?;
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            if fs::rename(from, to).is_err() {
                // another drive: copy, then delete the original
                let mut n = 0;
                copy_any(from, to, log, &mut n).map_err(|e| format!("{}: {e}", to.display()))?;
                safe_to_remove(from, places)?;
                remove_any(from).map_err(|e| format!("{}: {e}", from.display()))?;
            }
            done.removed.push(s(from));
            done.created.push(Entry { kind: *kind, path: s(to), component: component.clone() });
        }
        Op::Executable { item, pattern } => make_executable(item, pattern, log)?,
        Op::WriteFile { path, text, kind, component } => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            log(Level::Detail, &format!("created {}", path.display()));
            done.created.push(Entry { kind: *kind, path: s(path), component: component.clone() });
        }
        Op::Lnk { path, target, icon, component } => {
            system::make_lnk(path, target, icon.as_deref())?;
            log(Level::Detail, &format!("created the shortcut {}", path.display()));
            done.created.push(Entry { kind: Kind::Shortcut, path: s(path), component: component.clone() });
        }
        Op::RegSet { key, values, component } => {
            system::reg_set(key, values)?;
            log(Level::Detail, &format!("registry {key}"));
            done.created.push(Entry { kind: Kind::Registry, path: key.clone(), component: component.clone() });
        }
        Op::Remove { path, .. } => {
            if exists(path) {
                safe_to_remove(path, places)?;
                remove_any(path).map_err(|e| format!("{}: {e}", path.display()))?;
                log(Level::Detail, &format!("deleted {}", path.display()));
            } else {
                log(Level::Detail, &format!("already gone: {}", path.display()));
            }
            done.removed.push(s(path));
        }
        Op::RemoveIfEmpty { path } => {
            if fs::read_dir(path).map(|mut d| d.next().is_none()).unwrap_or(false) {
                safe_to_remove(path, places)?;
                fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
                log(Level::Detail, &format!("deleted the empty folder {}", path.display()));
            }
        }
        Op::RegDelete { key } => {
            if system::reg_exists(key) {
                system::reg_delete(key)?;
                log(Level::Detail, &format!("deleted registry {key}"));
            }
            done.removed.push(key.clone());
        }
    }
    Ok(done)
}

/// The result of a whole plan
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Outcome {
    pub created: Vec<Entry>,
    pub removed: Vec<String>,
    pub errors: Vec<String>,
}

/// Runs a plan. `keep_going`: an uninstall goes on after an error, an install stops at the first one.
pub fn execute(ops: &[Op], places: &Places, keep_going: bool, log: Log) -> Outcome {
    let mut out = Outcome::default();
    for op in ops {
        match run(op, places, log) {
            Ok(d) => {
                out.created.extend(d.created);
                out.removed.extend(d.removed);
            }
            Err(e) => {
                log(Level::Error, &e);
                out.errors.push(e);
                if !keep_going {
                    break;
                }
            }
        }
    }
    out
}

/// Whether this program may write into `dir` (or the nearest existing folder above it)
pub fn writable(dir: &Path) -> bool {
    let mut d = dir;
    loop {
        if d.is_dir() {
            let probe = d.join(format!(".jxmp-center-probe-{}", std::process::id()));
            let ok = fs::write(&probe, b"").is_ok();
            let _ = fs::remove_file(&probe);
            return ok;
        }
        match d.parent() {
            Some(p) => d = p,
            None => return false,
        }
    }
}

/// Splits a plan into the steps this program can do and those that need admin rights (Windows: Common Files)
pub fn split_admin(ops: Vec<Op>) -> (Vec<Op>, Vec<Op>) {
    let mut user = vec![];
    let mut admin = vec![];
    let locked = |t: &Path| !writable(t.parent().unwrap_or(t)) || (exists(t) && !writable(t));
    for op in ops {
        // a move also deletes its source (moving out of Program Files needs admin rights too)
        let needs = op.target().is_some_and(locked) || matches!(&op, Op::Move { from, .. } if locked(from));
        if needs { admin.push(op) } else { user.push(op) }
    }
    (user, admin)
}
