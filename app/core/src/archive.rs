//! Unpacking release archives (.tar.xz, .zip) and checking downloads.

use crate::log::{Level, Log};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// sha256 of a file as lowercase hex
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Unpacks `file` into the (new, empty) folder `dest`. Entries that would land outside `dest` are refused.
pub fn extract(file: &Path, dest: &Path, log: Log) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let name = file.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        let f = File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let mut ar = tar::Archive::new(xz2::read::XzDecoder::new(f));
        ar.set_preserve_permissions(true);
        let entries = ar.entries().map_err(|e| format!("archive: {e}"))?;
        for entry in entries {
            let mut entry = entry.map_err(|e| format!("archive: {e}"))?;
            let path = entry.path().map_err(|e| format!("archive: {e}"))?.into_owned();
            // unpack_in refuses paths that leave dest
            let ok = entry.unpack_in(dest).map_err(|e| format!("{}: {e}", path.display()))?;
            if !ok {
                log(Level::Warn, &format!("skipped {} (outside the archive folder)", path.display()));
            } else if entry.header().entry_type().is_file() {
                log(Level::Detail, &format!("unpacked {}", path.display()));
            }
        }
        Ok(())
    } else if name.ends_with(".zip") {
        let f = File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("zip: {e}"))?;
        for i in 0..zip.len() {
            let mut z = zip.by_index(i).map_err(|e| format!("zip: {e}"))?;
            let Some(rel) = z.enclosed_name() else {
                log(Level::Warn, &format!("skipped {} (outside the archive folder)", z.name()));
                continue;
            };
            let out = dest.join(&rel);
            if z.is_dir() {
                fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
                continue;
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            let mut w = File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            io::copy(&mut z, &mut w).map_err(|e| format!("{}: {e}", out.display()))?;
            #[cfg(unix)]
            if let Some(mode) = z.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o7777));
            }
            log(Level::Detail, &format!("unpacked {}", rel.display()));
        }
        Ok(())
    } else {
        // not an archive (an AppImage, an installer): the file itself is the item
        let target = dest.join(file.file_name().unwrap_or_default());
        fs::copy(file, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        Ok(())
    }
}
