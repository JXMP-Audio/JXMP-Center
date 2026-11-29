//! Talking to the system: Linux .desktop files, Windows shortcuts and registry.
//! The Windows parts use reg.exe and PowerShell, so this file builds (and is type-checked) on every platform.

use crate::catalog::Shortcut;
use std::path::Path;
use std::process::Command;

/// Quotes a value for the Exec key of a .desktop file
fn desktop_exec_quote(path: &str) -> String {
    let mut inner = String::new();
    for c in path.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            inner.push('\\');
        }
        inner.push(c);
    }
    // then the general string escaping of .desktop values doubles every backslash
    format!("\"{inner}\"").replace('\\', "\\\\")
}

fn desktop_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

/// The contents of a .desktop file for a shortcut
pub fn desktop_file(product: &str, sc: &Shortcut, target: &Path, icon: Option<&str>, lang: &str) -> String {
    let mut s = String::from("[Desktop Entry]\nType=Application\n");
    s += &format!("Name={}\n", desktop_value(&sc.name));
    let comment = sc.comment.get(lang);
    if !comment.is_empty() {
        s += &format!("Comment={}\n", desktop_value(comment));
    }
    s += &format!("Exec={} %F\n", desktop_exec_quote(&target.to_string_lossy()));
    if let Some(dir) = target.parent() {
        s += &format!("Path={}\n", desktop_value(&dir.to_string_lossy()));
    }
    if let Some(i) = icon {
        s += &format!("Icon={}\n", desktop_value(i));
    }
    s += &format!("Categories={}\n", sc.categories.as_deref().unwrap_or("AudioVideo;Audio;"));
    s += "Terminal=false\n";
    s += &format!("X-JXMP-Center={product}\n");
    s
}

/// A safe file name for a shortcut
pub fn slug(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' })
        .collect()
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Runs a command without a console window flashing up on Windows
pub fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = hidden(cmd).output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = String::from_utf8_lossy(&out.stdout);
        Err(format!("{what}: {}", if err.trim().is_empty() { msg.trim() } else { err.trim() }))
    }
}

/// The PowerShell that makes a Windows .lnk shortcut
pub fn lnk_script(lnk: &Path, target: &Path, icon: Option<&str>) -> String {
    let dir = target.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut({});$s.TargetPath={};$s.WorkingDirectory={};",
        ps_quote(&lnk.to_string_lossy()),
        ps_quote(&target.to_string_lossy()),
        ps_quote(&dir)
    );
    if let Some(i) = icon {
        s += &format!("$s.IconLocation={};", ps_quote(i));
    }
    s += "$s.Save()";
    s
}

pub fn make_lnk(lnk: &Path, target: &Path, icon: Option<&str>) -> Result<(), String> {
    if let Some(d) = lnk.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    run(
        Command::new("powershell").args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &lnk_script(lnk, target, icon),
        ]),
        "shortcut",
    )
}

/// A registry value: a string, or a number (REG_DWORD)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct RegValue {
    pub name: String,
    pub data: String,
    #[serde(default)]
    pub dword: bool,
}

/// reg.exe arguments that set one value
pub fn reg_add_args(key: &str, v: &RegValue) -> Vec<String> {
    vec![
        "add".into(),
        key.into(),
        "/v".into(),
        v.name.clone(),
        "/t".into(),
        if v.dword { "REG_DWORD" } else { "REG_SZ" }.into(),
        "/d".into(),
        v.data.clone(),
        "/f".into(),
    ]
}

pub fn reg_set(key: &str, values: &[RegValue]) -> Result<(), String> {
    for v in values {
        run(Command::new("reg").args(reg_add_args(key, v)), "registry")?;
    }
    Ok(())
}

pub fn reg_delete(key: &str) -> Result<(), String> {
    run(Command::new("reg").args(["delete", key, "/f"]), "registry")
}

pub fn reg_exists(key: &str) -> bool {
    hidden(Command::new("reg").args(["query", key])).output().map(|o| o.status.success()).unwrap_or(false)
}

/// The "Apps & features" key of a product (per user, needs no admin)
pub fn uninstall_key(product: &str) -> String {
    format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\JXMP-{product}")
}
