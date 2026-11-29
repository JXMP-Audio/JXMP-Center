//! Where things go: the folders the user can choose and the system's own folders.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Places {
    // chosen in the app
    pub programs: PathBuf,
    pub vst3: PathBuf,
    pub clap: PathBuf,
    // the system's
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub documents: PathBuf,
    /// Linux: ~/.local/share/applications (.desktop files)
    pub applications: PathBuf,
    /// Windows: the user's Start menu Programs folder
    pub start_menu: PathBuf,
    pub desktop: PathBuf,
}

impl Places {
    /// The defaults for this computer
    pub fn defaults() -> Places {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let config = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
        let data = dirs::data_dir().unwrap_or_else(|| home.join(".local/share"));
        let documents = dirs::document_dir().unwrap_or_else(|| home.join("Documents"));
        let desktop = dirs::desktop_dir().unwrap_or_else(|| home.join("Desktop"));
        if cfg!(windows) {
            let program_files = std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
            let common = std::env::var_os("CommonProgramFiles")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"));
            Places {
                programs: program_files.join("JXMP Audio"),
                vst3: common.join("VST3"),
                clap: common.join("CLAP"),
                start_menu: data.join(r"Microsoft\Windows\Start Menu\Programs"),
                applications: PathBuf::new(),
                home,
                config,
                data,
                documents,
                desktop,
            }
        } else {
            Places {
                // a user's programs (no root needed); /opt can be chosen only if it is writable
                programs: data.join("JXMP Audio"),
                vst3: home.join(".vst3"),
                clap: home.join(".clap"),
                applications: data.join("applications"),
                start_menu: PathBuf::new(),
                home,
                config,
                data,
                documents,
                desktop,
            }
        }
    }

    /// Replaces {programs} {vst3} {clap} {home} {config} {data} {documents} {product} in a catalog path
    pub fn expand(&self, s: &str, product: &str) -> PathBuf {
        let mut out = s.to_string();
        for (k, v) in [
            ("programs", &self.programs),
            ("vst3", &self.vst3),
            ("clap", &self.clap),
            ("home", &self.home),
            ("config", &self.config),
            ("data", &self.data),
            ("documents", &self.documents),
        ] {
            out = out.replace(&format!("{{{k}}}"), &v.to_string_lossy());
        }
        out = out.replace("{product}", product);
        // the catalog writes one separator style per platform; normalise to this system's
        if cfg!(windows) {
            PathBuf::from(out.replace('/', "\\"))
        } else {
            PathBuf::from(out.replace('\\', "/"))
        }
    }

    /// Folders that must never be deleted themselves (only things inside them)
    pub fn protected(&self) -> Vec<&Path> {
        [
            &self.programs,
            &self.vst3,
            &self.clap,
            &self.home,
            &self.config,
            &self.data,
            &self.documents,
            &self.applications,
            &self.start_menu,
            &self.desktop,
        ]
        .into_iter()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.as_path())
        .collect()
    }
}
