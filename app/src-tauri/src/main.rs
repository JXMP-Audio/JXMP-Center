// JXMP Center: the window and the jobs. The core crate decides what to do; this file downloads, runs the
// jobs in the background and streams their console lines and progress to the UI as events.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use jxmp_center_core::catalog::{current_platform, Catalog, Product};
use jxmp_center_core::detect::{self, Detected};
use jxmp_center_core::diag::{self, Finding};
use jxmp_center_core::log::Level;
use jxmp_center_core::ops::{self, Op, Outcome};
use jxmp_center_core::places::Places;
use jxmp_center_core::plan::{self, Choice, Group, InstallInput};
use jxmp_center_core::receipt::{self, Receipt};
use jxmp_center_core::release::{self, Asset, Release};
use jxmp_center_core::{archive, elevate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const CATALOG_URL: &str = "https://raw.githubusercontent.com/JXMP-Audio/JXMP-Center/main/catalog/products.json";
/// Used when the catalog cannot be downloaded (no internet): the one this version was built with
const BUNDLED_CATALOG: &str = include_str!("../../../catalog/products.json");

// ---- settings and folders of JXMP Center itself

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// "cs" | "en" | "" (the system's)
    lang: String,
    programs: Option<PathBuf>,
    vst3: Option<PathBuf>,
    clap: Option<PathBuf>,
    check_on_start: bool,
    /// Linux: Windows VST3 folders inside Wine prefixes that get the Windows build of our plugins too
    wine_vst3: Vec<PathBuf>,
    /// "dark" | "light" | "" (the system's)
    theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { lang: String::new(), programs: None, vst3: None, clap: None, check_on_start: true, wine_vst3: vec![], theme: String::new() }
    }
}

fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("JXMP Center")
}
fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JXMP Center")
}
fn receipts_dir() -> PathBuf {
    data_dir().join("installed")
}
fn work_dir() -> PathBuf {
    data_dir().join("downloads")
}
fn log_file() -> PathBuf {
    data_dir().join("logs").join("center.log")
}

fn load_settings() -> Settings {
    fs::read_to_string(config_dir().join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn store_settings(s: &Settings) -> Result<(), String> {
    fs::create_dir_all(config_dir()).map_err(|e| e.to_string())?;
    fs::write(config_dir().join("settings.json"), serde_json::to_string_pretty(s).unwrap_or_default())
        .map_err(|e| e.to_string())
}

/// Windows: the folder JXMP Center was installed into (its installer writes uninstall.exe next to it).
/// "…\JXMP Audio\JXMP Center" gives "…\JXMP Audio"; a folder picked without that name is used as it is.
fn installed_programs_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if !dir.join("uninstall.exe").is_file() {
        return None;
    }
    let named = dir.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("JXMP Center")).unwrap_or(false);
    if !named {
        return Some(dir);
    }
    let parent = dir.parent()?.to_path_buf();
    // "D:\JXMP Center" or "C:\Program Files\JXMP Center": the products get their own "JXMP Audio" folder there,
    // never land loose on a drive root or in Program Files
    let is_root = parent.parent().is_none();
    let is_program_files = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"].iter().any(|v| {
        std::env::var_os(v).map(|p| PathBuf::from(p).as_path() == parent.as_path()).unwrap_or(false)
    });
    Some(if is_root || is_program_files { parent.join("JXMP Audio") } else { parent })
}

/// The defaults: the system's folders, programs next to JXMP Center itself when it was installed elsewhere
fn default_places() -> Places {
    let mut p = Places::defaults();
    if let Some(d) = installed_programs_dir() {
        p.programs = d;
    }
    p
}

fn places_for(s: &Settings) -> Places {
    let mut p = default_places();
    if let Some(x) = &s.programs {
        p.programs = x.clone();
    }
    if let Some(x) = &s.vst3 {
        p.vst3 = x.clone();
    }
    if let Some(x) = &s.clap {
        p.clap = x.clone();
    }
    p
}

fn lang(s: &Settings) -> String {
    if s.lang == "cs" || s.lang == "en" {
        return s.lang.clone();
    }
    // English until the user picks CZ (the switch in the header remembers it)
    "en".into()
}

// ---- shared state

struct Shared {
    http: reqwest::Client,
    catalog: Mutex<Option<Catalog>>,
    releases: Mutex<HashMap<String, (Instant, Vec<Release>)>>,
    /// The product (or "settings") a job is running for; one job at a time
    busy: Mutex<Option<String>>,
    findings: Mutex<Vec<Finding>>,
    /// Started as `--uninstall <id>` (Windows "Apps & features")
    start_uninstall: Option<String>,
}

#[derive(Clone, Serialize)]
struct LogEvent {
    job: String,
    level: Level,
    text: String,
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    job: String,
    file: String,
    done: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
struct DoneEvent {
    job: String,
    ok: bool,
    error: Option<String>,
}

/// A console that shows each line in the UI and keeps it in the log file
fn console(app: &AppHandle, job: &str) -> impl FnMut(Level, &str) + Send + 'static {
    let app = app.clone();
    let job = job.to_string();
    let path = log_file();
    if let Some(d) = path.parent() {
        let _ = fs::create_dir_all(d);
    }
    // keep the file small: start over past 2 MB
    if fs::metadata(&path).map(|m| m.len() > 2 << 20).unwrap_or(false) {
        let _ = fs::remove_file(&path);
    }
    move |level, text| {
        let _ = app.emit("log", LogEvent { job: job.clone(), level, text: text.to_string() });
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{} [{job}] {level:?}: {text}", receipt::now());
        }
    }
}

fn tr<'a>(lang: &str, cs: &'a str, en: &'a str) -> &'a str {
    if lang == "cs" { cs } else { en }
}

// ---- network

async fn get_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    http.get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())
}

async fn fetch_catalog(state: &Shared, refresh: bool) -> Catalog {
    if !refresh {
        if let Some(c) = state.catalog.lock().unwrap().clone() {
            return c;
        }
    }
    let c = match get_text(&state.http, CATALOG_URL).await.and_then(|t| Catalog::parse(&t)) {
        Ok(c) => c,
        Err(_) => Catalog::parse(BUNDLED_CATALOG).expect("bundled catalog"),
    };
    *state.catalog.lock().unwrap() = Some(c.clone());
    c
}

async fn fetch_releases(state: &Shared, repo: &str, refresh: bool) -> Result<Vec<Release>, String> {
    if !refresh {
        if let Some((t, r)) = state.releases.lock().unwrap().get(repo) {
            if t.elapsed() < Duration::from_secs(600) {
                return Ok(r.clone());
            }
        }
    }
    let text = get_text(&state.http, &release::list_url(repo)).await?;
    let mut list: Vec<Release> = serde_json::from_str(&text).map_err(|e| format!("GitHub: {e}"))?;
    list.retain(|r| !r.draft);
    release::newest_first(&mut list);
    state.releases.lock().unwrap().insert(repo.to_string(), (Instant::now(), list.clone()));
    Ok(list)
}

fn latest(list: &[Release]) -> Option<&Release> {
    list.iter().find(|r| !r.prerelease && !r.draft)
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_048_576.0)
}

/// Downloads with progress events and checks the sha256 GitHub publishes
async fn download(app: &AppHandle, http: &reqwest::Client, job: &str, a: &Asset, to: &Path, log: &mut (dyn FnMut(Level, &str) + Send)) -> Result<(), String> {
    log(Level::Step, &format!("Downloading {} ({})", a.name, mb(a.size)));
    log(Level::Detail, &a.browser_download_url);
    let mut resp = http
        .get(&a.browser_download_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{}: {e}", a.name))?;
    let total = resp.content_length().unwrap_or(a.size);
    let mut f = fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let (mut done, started, mut shown) = (0u64, Instant::now(), Instant::now());
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{}: {e}", a.name))? {
        f.write_all(&chunk).map_err(|e| format!("{}: {e}", to.display()))?;
        done += chunk.len() as u64;
        if shown.elapsed() > Duration::from_millis(150) || done == total {
            shown = Instant::now();
            let _ = app.emit("progress", ProgressEvent { job: job.into(), file: a.name.clone(), done, total });
        }
    }
    drop(f);
    let secs = started.elapsed().as_secs_f64().max(0.001);
    log(Level::Detail, &format!("{} in {:.1} s ({}/s)", mb(done), secs, mb((done as f64 / secs) as u64)));
    if let Some(want) = a.sha256() {
        let path = to.to_path_buf();
        let got = tauri::async_runtime::spawn_blocking(move || archive::sha256_file(&path))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        if got != want.to_lowercase() {
            return Err(format!("{}: the checksum does not match, the download is damaged", a.name));
        }
        log(Level::Ok, &format!("checksum OK (sha256 {}…)", &got[..12]));
    }
    Ok(())
}

// ---- jobs

/// Runs a plan: steps that need admin rights through UAC (Windows), the rest as the user
fn run_plan(ops: Vec<Op>, places: &Places, keep_going: bool, log: &mut dyn FnMut(Level, &str)) -> Outcome {
    let (user, admin) = ops::split_admin(ops);
    let mut out = Outcome::default();
    if !admin.is_empty() {
        if cfg!(windows) {
            let exe = std::env::current_exe().unwrap_or_default();
            let _ = fs::create_dir_all(work_dir());
            out = elevate::run_elevated(&exe, admin, places, &work_dir(), log);
            if !out.errors.is_empty() && !keep_going {
                return out;
            }
        } else {
            for op in &admin {
                let e = format!("no permission to write: {}", op.describe());
                log(Level::Error, &e);
                out.errors.push(e);
            }
            if !keep_going {
                return out;
            }
        }
    }
    let o = ops::execute(&user, places, keep_going, log);
    out.created.extend(o.created);
    out.removed.extend(o.removed);
    out.errors.extend(o.errors);
    out
}

/// Replacing or deleting a program while it runs breaks it (StudioWine: also Cubase started from it)
fn check_not_running(r: &Receipt, name: &str, lang: &str) -> Result<(), String> {
    let mut paths: Vec<PathBuf> = r
        .entries
        .iter()
        .filter(|e| e.kind == receipt::Kind::Program)
        .map(|e| PathBuf::from(&e.path))
        .collect();
    paths.extend(r.adopted.values().cloned());
    match detect::in_use(&paths) {
        Some(p) => Err(format!(
            "{name} {} ({p}). {}",
            tr(lang, "právě běží", "is running"),
            tr(lang, "Zavřete ho (a programy spuštěné z něj, např. Cubase) a zkuste to znovu.", "Close it (and programs started from it, e.g. Cubase) and try again.")
        )),
        None => Ok(()),
    }
}

struct Busy<'a>(&'a Shared);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap() = None;
    }
}

fn claim<'a>(state: &'a Shared, job: &str) -> Result<Busy<'a>, String> {
    let mut b = state.busy.lock().unwrap();
    if let Some(other) = b.as_ref() {
        return Err(format!("busy with {other}"));
    }
    *b = Some(job.to_string());
    Ok(Busy(state))
}

fn finish(app: &AppHandle, job: &str, r: Result<(), String>) {
    let _ = app.emit("done", DoneEvent { job: job.into(), ok: r.is_ok(), error: r.err() });
}

fn product_of(c: &Catalog, id: &str) -> Result<Product, String> {
    c.product(id).cloned().ok_or_else(|| format!("unknown product {id}"))
}

async fn install_job(app: &AppHandle, state: &Shared, id: &str, components: Vec<String>, locations: BTreeMap<String, PathBuf>) -> Result<(), String> {
    let settings = load_settings();
    let lang = lang(&settings);
    let places = places_for(&settings);
    let mut log = console(app, id);
    let catalog = fetch_catalog(state, false).await;
    let product = product_of(&catalog, id)?;
    let pname = current_platform();
    let platform = release::platform_of(&product, pname)
        .ok_or_else(|| tr(&lang, "Tento produkt pro tento systém zatím není", "Not available for this system yet").to_string())?
        .clone();
    log(Level::Step, &format!("{} {}", tr(&lang, "Hledám nejnovější verzi", "Looking for the newest version of"), product.name));
    let list = fetch_releases(state, &product.repo, true).await?;
    let rel = latest(&list).ok_or("no release")?.clone();
    log(Level::Ok, &format!("{} {}", tr(&lang, "Verze", "Version"), rel.tag_name));
    let assets = release::pick_assets(&platform, &rel, &components)?;
    if let Some(prev) = Receipt::load(&receipts_dir(), id) {
        check_not_running(&prev, &product.name, &lang)?;
    }

    let work = work_dir().join(format!("{id}-{}", receipt::now()));
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = async {
        let mut downloaded = BTreeMap::new();
        for (key, a) in &assets {
            let to = work.join(&a.name);
            download(app, &state.http, id, a, &to, &mut log).await?;
            downloaded.insert(key.clone(), to);
        }

        // icons given as URLs (a missing icon only leaves the menu entry with a generic one)
        let mut icons = BTreeMap::new();
        for sc in platform.shortcuts.iter().filter(|s| components.iter().any(|c| c == s.component())) {
            if let Some(url) = plan::icon_url(sc) {
                if icons.contains_key(url) {
                    continue;
                }
                let to = work.join(format!("icon-{}", icons.len()));
                let got = async {
                    let bytes = state.http.get(url).send().await.and_then(|r| r.error_for_status())
                        .map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
                    fs::write(&to, &bytes).map_err(|e| e.to_string())
                }.await;
                match got {
                    Ok(()) => { log(Level::Detail, &format!("icon {url}")); icons.insert(url.to_string(), to); }
                    Err(e) => log(Level::Warn, &format!("icon {url}: {e}")),
                }
            }
        }

        // Linux: the Windows VST3 into Wine prefixes too
        let wine: Vec<PathBuf> = settings.wine_vst3.iter().filter(|d| d.is_dir()).cloned().collect();
        let wine_platform = product.platforms.get("windows").filter(|w| {
            pname == "linux" && components.iter().any(|c| c == "vst3") && w.components.iter().any(|c| c.id == "vst3")
        });
        let mut wine_assets = BTreeMap::new();
        if let (Some(w), false) = (wine_platform, wine.is_empty()) {
            for (key, a) in release::pick_assets(w, &rel, &["vst3".to_string()])? {
                let to = work.join(&a.name);
                download(app, &state.http, id, &a, &to, &mut log).await?;
                wine_assets.insert(key, to);
            }
        }

        let previous = Receipt::load(&receipts_dir(), id);
        let center_exe = std::env::current_exe().ok();
        let work2 = work.clone();
        let (product2, platform2, comps2, tag) = (product.clone(), platform.clone(), components.clone(), rel.tag_name.clone());
        let names: Vec<String> = assets.values().map(|a| a.name.clone()).collect();
        let wine_platform = wine_platform.cloned();
        let lang2 = lang.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
            let lang = lang2;
            log(Level::Step, tr(&lang, "Rozbaluji", "Unpacking"));
            let mut unpacked = BTreeMap::new();
            for (key, f) in &downloaded {
                let dir = work2.join("unpacked").join(key);
                archive::extract(f, &dir, &mut log)?;
                unpacked.insert(key.clone(), dir);
            }
            let input = InstallInput {
                product: &product2,
                platform_name: pname,
                platform: &platform2,
                places: &places,
                components: &comps2,
                unpacked: &unpacked,
                downloaded: &downloaded,
                version: &tag,
                center_exe: center_exe.as_deref(),
                lang: &lang,
                previous: previous.as_ref(),
                locations: &locations,
                icons: &icons,
            };
            let plan = plan::plan_install(&input)?;
            let chosen = plan::chosen_locations(&input);
            log(Level::Step, &format!("{} ({} {})", tr(&lang, "Instaluji", "Installing"), plan.len(), tr(&lang, "kroků", "steps")));
            let out = run_plan(plan, &places, false, &mut log);

            let mut r = Receipt {
                product: product2.id.clone(),
                version: tag.clone(),
                platform: pname.into(),
                components: comps2.clone(),
                assets: names,
                installed_at: receipt::now(),
                entries: vec![],
                adopted: BTreeMap::new(),
                locations: chosen,
            };
            if let Some(p) = &previous {
                // a taken-over program stays where it was, with its own menu entries
                r.adopted = p.adopted.iter().filter(|(c, _)| comps2.contains(c)).map(|(c, f)| (c.clone(), f.clone())).collect();
                r.add(p.entries.iter().filter(|e| e.kind == receipt::Kind::Shortcut && r.adopted.contains_key(&e.component)).cloned().collect());
            }
            if !out.errors.is_empty() {
                // keep what the old receipt had and is still there, so nothing is lost for uninstalling
                if let Some(p) = &previous {
                    r.version = p.version.clone();
                    r.add(p.entries.iter().filter(|e| !out.removed.contains(&e.path)).cloned().collect());
                }
            }
            r.add(out.created);
            // saved now too: a failing Wine step below must not lose what was just installed
            r.save(&receipts_dir())?;

            let mut errors = out.errors;
            if let (Some(w), true) = (&wine_platform, errors.is_empty()) {
                let mut wun = BTreeMap::new();
                for (key, f) in &wine_assets {
                    let dir = work2.join("unpacked-wine").join(key);
                    archive::extract(f, &dir, &mut log)?;
                    wun.insert(key.clone(), dir);
                }
                for dir in &wine {
                    log(Level::Step, &format!("Wine: {}", dir.display()));
                    let mut wp = places.clone();
                    wp.vst3 = dir.clone();
                    let vst3 = vec!["vst3".to_string()];
                    let wi = InstallInput {
                        product: &product2,
                        platform_name: "windows",
                        platform: w,
                        places: &wp,
                        components: &vst3,
                        unpacked: &wun,
                        downloaded: &wine_assets,
                        version: &tag,
                        center_exe: None,
                        lang: &lang,
                        previous: None,
                        locations: &BTreeMap::new(),
                        icons: &BTreeMap::new(),
                    };
                    let copies: Vec<Op> = plan::plan_install(&wi)?
                        .into_iter()
                        .filter_map(|o| match o {
                            Op::Copy { from, to, kind, .. } => Some(Op::Copy { from, to, kind, component: "wine-vst3".into() }),
                            _ => None,
                        })
                        .collect();
                    let o = ops::execute(&copies, &wp, false, &mut log);
                    r.add(o.created);
                    errors.extend(o.errors);
                }
            }
            r.save(&receipts_dir())?;
            if errors.is_empty() {
                log(Level::Ok, &format!("{} {} {}", product2.name, tag, tr(&lang, "je nainstalovaný", "is installed")));
                Ok(())
            } else {
                Err(errors.join("; "))
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }
    .await;
    let _ = fs::remove_dir_all(&work);
    result
}

async fn uninstall_job(app: &AppHandle, state: &Shared, id: &str, choice: Choice) -> Result<(), String> {
    let settings = load_settings();
    let lang = lang(&settings);
    let places = places_for(&settings);
    let mut log = console(app, id);
    let catalog = fetch_catalog(state, false).await;
    let product = product_of(&catalog, id)?;
    let r = Receipt::load(&receipts_dir(), id).ok_or_else(|| format!("{} is not installed", product.name))?;
    check_not_running(&r, &product.name, &lang)?;
    tauri::async_runtime::spawn_blocking(move || {
        log(Level::Step, &format!("{} {}", tr(&lang, "Odinstalovávám", "Uninstalling"), product.name));
        let plan = plan::plan_uninstall(&r, &product, &places, choice);
        let out = run_plan(plan, &places, true, &mut log);
        let mut left = r.clone();
        left.entries.retain(|e| !out.removed.contains(&e.path));
        // a part removed on its own (the app or the plugins): the receipt keeps only what is left
        left.components.retain(|c| {
            left.entries.iter().any(|e| &e.component == c && matches!(e.kind, receipt::Kind::Program | receipt::Kind::Plugin))
        });
        let keeps_product = left.entries.iter().any(|e| {
            matches!(e.kind, receipt::Kind::Program | receipt::Kind::Plugin) && Path::new(&e.path).exists()
        });
        if keeps_product {
            left.save(&receipts_dir())?;
        } else {
            Receipt::delete(&receipts_dir(), &r.product);
        }
        if out.errors.is_empty() {
            log(Level::Ok, &format!("{} {}", product.name, tr(&lang, "je odinstalovaný", "is uninstalled")));
            Ok(())
        } else {
            Err(out.errors.join("; "))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// New folders: installed products move along, shortcuts are written again
async fn settings_job(app: &AppHandle, state: &Shared, new: Settings) -> Result<(), String> {
    let old = load_settings();
    let (op, np) = (places_for(&old), places_for(&new));
    let lang = lang(&new);
    let mut log = console(app, "settings");
    let catalog = fetch_catalog(state, false).await;
    tauri::async_runtime::spawn_blocking(move || {
        let mut errors = vec![];
        // the new folders are the defaults from now on, even if moving something fails below
        store_settings(&new)?;
        if op != np {
            for r in Receipt::load_all(&receipts_dir()) {
                let moves = plan::plan_move(&r, &op, &np);
                if moves.is_empty() {
                    continue;
                }
                log(Level::Step, &format!("{} {}", tr(&lang, "Přesouvám", "Moving"), r.product));
                let out = run_plan(moves.clone(), &np, false, &mut log);
                if !out.errors.is_empty() {
                    // the receipt follows the files that did move, so uninstall and updates still find them
                    let done: Vec<Op> = moves
                        .iter()
                        .filter(|m| matches!(m, Op::Move { from, .. } if out.removed.contains(&from.to_string_lossy().into_owned())))
                        .cloned()
                        .collect();
                    if !done.is_empty() {
                        plan::moved_receipt(&r, &done).save(&receipts_dir())?;
                    }
                    errors.extend(out.errors);
                    continue;
                }
                let mut moved = plan::moved_receipt(&r, &moves);
                if let (Some(p), Some(pl)) = (catalog.product(&r.product), catalog.product(&r.product).and_then(|p| p.platforms.get(&r.platform))) {
                    let empty = BTreeMap::new();
                    let exe = std::env::current_exe().ok();
                    let input = InstallInput {
                        product: p,
                        platform_name: &r.platform,
                        platform: pl,
                        places: &np,
                        components: &r.components,
                        unpacked: &empty,
                        downloaded: &empty,
                        version: &r.version,
                        center_exe: exe.as_deref(),
                        lang: &lang,
                        // the receipt knows chosen folders and adopted files
                        previous: Some(&moved),
                        locations: &BTreeMap::new(),
                        icons: &BTreeMap::new(),
                    };
                    let links = plan::plan_links(&input);
                    let out = run_plan(links, &np, false, &mut log);
                    moved.add(out.created);
                    errors.extend(out.errors);
                }
                moved.save(&receipts_dir())?;
            }
        }
        log(Level::Ok, tr(&lang, "Nastavení uloženo", "Settings saved"));
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---- commands

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    version: String,
    platform: String,
    lang: String,
    settings: Settings,
    places: Places,
    defaults: Places,
    start_uninstall: Option<String>,
    log_file: String,
    /// The system's colour mode when it can be read (Windows registry); None = let the web view decide
    system_dark: Option<bool>,
}

#[tauri::command]
fn info(app: AppHandle, state: State<'_, Shared>) -> Info {
    let s = load_settings();
    Info {
        version: app.package_info().version.to_string(),
        platform: current_platform().into(),
        lang: lang(&s),
        places: places_for(&s),
        defaults: default_places(),
        settings: s,
        start_uninstall: state.start_uninstall.clone(),
        log_file: log_file().to_string_lossy().into_owned(),
        system_dark: system_dark(),
    }
}

/// Windows: "Choose your app mode" (AppsUseLightTheme). WebView2 does not always pass it on to
/// prefers-color-scheme, so the page asks for it and the window frame follows it too.
#[cfg(windows)]
fn system_dark() -> Option<bool> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .ok()?;
    let light: u32 = key.get_value("AppsUseLightTheme").ok()?;
    Some(light == 0)
}

#[cfg(not(windows))]
fn system_dark() -> Option<bool> {
    None
}

/// Dark / light window frame (title bar) and web view colour scheme, from the setting or the system.
fn apply_theme(app: &AppHandle, s: &Settings) {
    let theme = match s.theme.as_str() {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => system_dark().map(|d| if d { tauri::Theme::Dark } else { tauri::Theme::Light }),
    };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_theme(theme);
    }
}

#[tauri::command]
async fn catalog(state: State<'_, Shared>, refresh: bool) -> Result<Catalog, String> {
    Ok(fetch_catalog(&state, refresh).await)
}

#[tauri::command]
async fn releases(state: State<'_, Shared>, repo: String, refresh: bool) -> Result<Vec<Release>, String> {
    fetch_releases(&state, &repo, refresh).await
}

#[tauri::command]
fn installed() -> Vec<Receipt> {
    Receipt::load_all(&receipts_dir())
}

#[tauri::command]
async fn install(
    app: AppHandle,
    state: State<'_, Shared>,
    product: String,
    components: Vec<String>,
    locations: Option<BTreeMap<String, PathBuf>>,
) -> Result<(), String> {
    let _busy = claim(&state, &product)?;
    let r = install_job(&app, &state, &product, components, locations.unwrap_or_default()).await;
    if let Err(e) = &r {
        console(&app, &product)(Level::Error, e);
    }
    finish(&app, &product, r.clone());
    r
}

#[tauri::command]
async fn uninstall_groups(state: State<'_, Shared>, product: String) -> Result<Vec<Group>, String> {
    let s = load_settings();
    let catalog = fetch_catalog(&state, false).await;
    let p = product_of(&catalog, &product)?;
    let r = Receipt::load(&receipts_dir(), &product).ok_or("not installed")?;
    Ok(plan::uninstall_groups(&r, &p, &places_for(&s), &lang(&s)))
}

#[tauri::command]
async fn uninstall(app: AppHandle, state: State<'_, Shared>, product: String, choice: Choice) -> Result<(), String> {
    let _busy = claim(&state, &product)?;
    let r = uninstall_job(&app, &state, &product, choice).await;
    if let Err(e) = &r {
        console(&app, &product)(Level::Error, e);
    }
    finish(&app, &product, r.clone());
    r
}

#[tauri::command]
async fn save_settings(app: AppHandle, state: State<'_, Shared>, settings: Settings) -> Result<(), String> {
    let _busy = claim(&state, "settings")?;
    let theme_only = Settings { theme: settings.theme.clone(), ..Settings::default() };
    let r = settings_job(&app, &state, settings).await;
    if r.is_ok() {
        apply_theme(&app, &theme_only);
    }
    if let Err(e) = &r {
        console(&app, "settings")(Level::Error, e);
    }
    finish(&app, "settings", r.clone());
    r
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder()).await.ok()??;
    picked.into_path().ok().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
fn open_path(app: AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if !url.starts_with("https://") {
        return Err("only https links".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Starts an installed program
#[tauri::command]
async fn launch(state: State<'_, Shared>, product: String) -> Result<(), String> {
    let s = load_settings();
    let places = places_for(&s);
    let catalog = fetch_catalog(&state, false).await;
    let p = product_of(&catalog, &product)?;
    let r = Receipt::load(&receipts_dir(), &product).ok_or("not installed")?;
    let pl = p.platforms.get(&r.platform).ok_or("no platform")?;
    let empty = BTreeMap::new();
    let input = InstallInput {
        product: &p,
        platform_name: &r.platform,
        platform: pl,
        places: &places,
        components: &r.components,
        unpacked: &empty,
        downloaded: &empty,
        version: &r.version,
        center_exe: None,
        lang: "en",
        previous: Some(&r),
        locations: &empty,
        icons: &empty,
    };
    let target = pl
        .shortcuts
        .iter()
        .filter(|sc| r.components.iter().any(|c| c == sc.component()))
        .map(|sc| plan::shortcut_target(&input, sc))
        .find(|t| t.is_file())
        .ok_or("the program file is missing, try Diagnostics")?;
    let mut cmd = std::process::Command::new(&target);
    if let Some(d) = target.parent() {
        cmd.current_dir(d);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("{}: {e}", target.display()))
}

#[tauri::command]
async fn diagnose(state: State<'_, Shared>) -> Result<Vec<Finding>, String> {
    let s = load_settings();
    let places = places_for(&s);
    let catalog = fetch_catalog(&state, false).await;
    let receipts = Receipt::load_all(&receipts_dir());
    let other = diag::other_vst3_dirs(&places);
    let f = diag::diagnose(&catalog, &receipts, &places, current_platform(), &other);
    *state.findings.lock().unwrap() = f.clone();
    Ok(f)
}

#[tauri::command]
async fn fix(app: AppHandle, state: State<'_, Shared>, index: usize) -> Result<(), String> {
    let f = state.findings.lock().unwrap().get(index).cloned().ok_or("run the check again")?;
    let _busy = claim(&state, "diagnostics")?;
    let places = places_for(&load_settings());
    let mut log = console(&app, "diagnostics");
    let r = tauri::async_runtime::spawn_blocking(move || {
        let out = run_plan(f.fix, &places, true, &mut log);
        if out.errors.is_empty() { Ok(()) } else { Err(out.errors.join("; ")) }
    })
    .await
    .map_err(|e| e.to_string())?;
    finish(&app, "diagnostics", r.clone());
    r
}

/// VST3 folders of Wine prefixes on this computer (Cubase prefix, ~/.wine, StudioWine prefixes)
#[tauri::command]
fn find_wine_vst3() -> Vec<String> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut prefixes: Vec<PathBuf> = vec![home.join(".wine")];
    for base in [home.clone(), dirs::data_dir().unwrap_or_default().join("studiowine")] {
        for e in fs::read_dir(&base).into_iter().flatten().flatten() {
            prefixes.push(e.path());
            for sub in fs::read_dir(e.path()).into_iter().flatten().flatten() {
                if sub.path().join("drive_c").is_dir() {
                    prefixes.push(sub.path());
                }
            }
        }
    }
    let mut out: Vec<String> = prefixes
        .into_iter()
        .map(|p| p.join("drive_c/Program Files/Common Files/VST3"))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Products on this computer that JXMP Center did not install, with their version where a file matches a release
async fn detected(state: &Shared) -> Vec<Detected> {
    let catalog = fetch_catalog(state, false).await;
    let places = places_for(&load_settings());
    let found = detect::detect(&catalog, &Receipt::load_all(&receipts_dir()), &places, current_platform());
    let mut out = vec![];
    for mut d in found {
        if let (Some(file), Some(p)) = (d.adopted.values().next().cloned(), catalog.product(&d.product)) {
            if let Ok(list) = fetch_releases(state, &p.repo, false).await {
                d.version = tauri::async_runtime::spawn_blocking(move || detect::version_by_hash(&file, &list)).await.ok().flatten();
            }
        }
        out.push(d);
    }
    out
}

#[tauri::command]
async fn detect_installed(state: State<'_, Shared>) -> Result<Vec<Detected>, String> {
    Ok(detected(&state).await)
}

/// Takes a product found on the computer over where it is (updates and uninstall then work on it)
#[tauri::command]
async fn adopt(app: AppHandle, state: State<'_, Shared>, product: String) -> Result<(), String> {
    let d = detected(&state).await.into_iter().find(|d| d.product == product).ok_or("not found any more")?;
    let mut log = console(&app, &product);
    for e in &d.entries {
        log(Level::Detail, &format!("{:?}: {}", e.kind, e.path));
    }
    let r = d.into_receipt(current_platform());
    r.save(&receipts_dir())?;
    let lang = lang(&load_settings());
    let ver = if r.version.is_empty() { tr(&lang, "verze neznámá", "version unknown").to_string() } else { r.version.clone() };
    log(Level::Ok, &format!("{} {product}: {ver}", tr(&lang, "Převzato", "Taken over")));
    Ok(())
}

#[tauri::command]
fn debug_out(text: String) {
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("JXMP_CENTER_EVAL") {
        use std::io::Write;
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(format!("{path}.out")) {
            let _ = writeln!(f, "{text}");
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = text;
}

#[tauri::command]
fn read_log() -> String {
    fs::read_to_string(log_file()).unwrap_or_default()
}

#[derive(Serialize)]
struct SelfUpdate {
    version: String,
    notes: Option<String>,
}

#[tauri::command]
async fn self_update_check(app: AppHandle) -> Result<Option<SelfUpdate>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let u = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    Ok(u.map(|u| SelfUpdate { version: u.version.clone(), notes: u.body.clone() }))
}

#[tauri::command]
async fn self_update_install(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let mut log = console(&app, "center");
    let Some(u) = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())? else {
        return Ok(());
    };
    log(Level::Step, &format!("JXMP Center {}", u.version));
    let app2 = app.clone();
    let mut done = 0u64;
    u.download_and_install(
        move |n, total| {
            done += n as u64;
            let _ = app2.emit("progress", ProgressEvent { job: "center".into(), file: "JXMP Center".into(), done, total: total.unwrap_or(0) });
        },
        || {},
    )
    .await
    .map_err(|e| e.to_string())?;
    log(Level::Ok, "restarting");
    app.restart();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = elevate::helper_main(&args) {
        std::process::exit(code);
    }
    let start_uninstall = args.iter().position(|a| a == "--uninstall").and_then(|i| args.get(i + 1)).cloned();
    let http = reqwest::Client::builder()
        .user_agent(concat!("JXMP-Center/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("http client");
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Shared {
            http,
            catalog: Mutex::new(None),
            releases: Mutex::new(HashMap::new()),
            busy: Mutex::new(None),
            findings: Mutex::new(vec![]),
            start_uninstall,
        })
        .setup(|app| {
            // leftovers of an install that was interrupted
            let _ = fs::remove_dir_all(work_dir());
            apply_theme(app.handle(), &load_settings());
            // Debug builds only: JXMP_CENTER_EVAL=<file> runs the JavaScript written into that file in the window
            // (drives the UI in tests without touching the user's mouse); debug_out writes to <file>.out
            #[cfg(debug_assertions)]
            if let (Ok(path), Some(w)) = (std::env::var("JXMP_CENTER_EVAL"), app.get_webview_window("main")) {
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    if let Ok(js) = fs::read_to_string(&path) {
                        let _ = fs::remove_file(&path);
                        let _ = w.eval(&js);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            info,
            catalog,
            releases,
            installed,
            install,
            uninstall_groups,
            uninstall,
            save_settings,
            pick_folder,
            open_path,
            open_url,
            launch,
            diagnose,
            fix,
            find_wine_vst3,
            detect_installed,
            adopt,
            read_log,
            debug_out,
            self_update_check,
            self_update_install
        ])
        .run(tauri::generate_context!())
        .expect("JXMP Center could not start");
}
