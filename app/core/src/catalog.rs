//! The product catalog (catalog/products.json in the JXMP-Center repository).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A text in both languages
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Text {
    #[serde(default)]
    pub cs: String,
    #[serde(default)]
    pub en: String,
}

impl Text {
    pub fn get(&self, lang: &str) -> &str {
        if lang == "cs" && !self.cs.is_empty() {
            &self.cs
        } else {
            &self.en
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub products: Vec<Product>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    pub id: String,
    pub name: String,
    /// program | plugin | tool
    pub kind: String,
    /// available | coming-soon
    pub status: String,
    pub repo: String,
    #[serde(default)]
    pub screenshot: Option<String>,
    #[serde(default)]
    pub description: Text,
    #[serde(default)]
    pub manual: Option<Manual>,
    #[serde(default)]
    pub platforms: BTreeMap<String, Platform>,
    #[serde(default)]
    pub user_data: BTreeMap<String, Vec<UserData>>,
    /// Old bundle or folder names of this product that should not be left around
    #[serde(default)]
    pub legacy: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manual {
    pub repo: String,
    pub branch: String,
    #[serde(default)]
    pub dir: String,
    pub index: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Platform {
    /// One release asset for all components (a regex on the asset name)
    #[serde(default)]
    pub asset: Option<String>,
    /// Or several, by key; a component names its key
    #[serde(default)]
    pub assets: BTreeMap<String, String>,
    /// The folder inside the archive that holds the items (empty = the archive's top level)
    #[serde(default)]
    pub root: String,
    pub components: Vec<Component>,
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
}

impl Platform {
    /// Asset key → regex, with a single `asset` filed under "main"
    pub fn asset_patterns(&self) -> BTreeMap<String, String> {
        let mut m = self.assets.clone();
        if let Some(a) = &self.asset {
            m.insert("main".into(), a.clone());
        }
        m
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Component {
    /// program | vst3 | clap | …
    pub id: String,
    /// Which asset holds it (default "main")
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub label: Text,
    /// Target folder, with placeholders
    pub to: String,
    /// Names inside the archive root to copy; "*" = everything; "$asset" = the downloaded file itself
    pub items: Vec<String>,
    /// For "$asset": the name it gets
    #[serde(default)]
    pub rename: Option<String>,
    /// Paths (relative to `to`, with * wildcards) that must be executable
    #[serde(default)]
    pub executable: Vec<String>,
}

impl Component {
    pub fn asset_key(&self) -> &str {
        self.asset.as_deref().unwrap_or("main")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub name: String,
    /// The component it belongs to (default "program")
    #[serde(default)]
    pub component: Option<String>,
    pub target: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub categories: Option<String>,
    #[serde(default)]
    pub comment: Text,
    /// Windows: a Start menu entry (default true) and a desktop shortcut
    #[serde(default)]
    pub start_menu: Option<bool>,
    #[serde(default)]
    pub desktop: bool,
}

impl Shortcut {
    pub fn component(&self) -> &str {
        self.component.as_deref().unwrap_or("program")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserData {
    /// settings | user
    pub kind: String,
    pub path: String,
    #[serde(default)]
    pub label: Text,
}

impl Catalog {
    pub fn parse(json: &str) -> Result<Catalog, String> {
        let c: Catalog = serde_json::from_str(json).map_err(|e| format!("catalog: {e}"))?;
        if c.schema != 1 {
            return Err(format!("catalog schema {} is newer than this app, please update JXMP Center", c.schema));
        }
        Ok(c)
    }

    pub fn product(&self, id: &str) -> Option<&Product> {
        self.products.iter().find(|p| p.id == id)
    }
}

/// "linux" or "windows" (the catalog's platform keys)
pub fn current_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}
