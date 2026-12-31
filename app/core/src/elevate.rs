//! Steps that need admin rights (Windows: VST3 into Common Files) run in a second copy of JXMP Center started
//! through UAC. Only those steps go there; everything else runs as the user.
//!
//! The job lies in a folder any program of the user can write to, so the helper trusts only what came on its command
//! line, which nobody can change once it runs: the checksum of the job. The job holds the checksums of the files to
//! install; what does not match after the copy is taken away again.

use crate::log::{Level, Log};
use crate::ops::{self, Op, Outcome};
use crate::places::Places;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HELPER_ARG: &str = "--run-plan";

#[derive(Serialize, Deserialize)]
struct Job {
    ops: Vec<Op>,
    places: Places,
    /// What must be at each installed path afterwards
    sums: BTreeMap<PathBuf, String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Report {
    outcome: Outcome,
    lines: Vec<(Level, String)>,
}

fn hex(d: impl AsRef<[u8]>) -> String {
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Checksum of a file, or of a folder with the names and contents of everything in it
fn tree_sum(p: &Path) -> io::Result<String> {
    fn add(p: &Path, name: &str, h: &mut Sha256) -> io::Result<()> {
        let dir = std::fs::metadata(p)?.is_dir();
        h.update([dir as u8]);
        h.update((name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        if dir {
            let mut all: Vec<_> = std::fs::read_dir(p)?.collect::<io::Result<_>>()?;
            all.sort_by_key(|e| e.file_name());
            h.update((all.len() as u64).to_le_bytes());
            for e in all {
                add(&e.path(), &e.file_name().to_string_lossy(), h)?;
            }
        } else {
            h.update(crate::archive::sha256_file(p)?.as_bytes());
        }
        Ok(())
    }
    let mut h = Sha256::new();
    add(p, "", &mut h)?;
    Ok(hex(h.finalize()))
}

/// A job written down for the helper, and the arguments to start it with
pub struct Launch {
    pub job: PathBuf,
    pub report: PathBuf,
    pub args: Vec<String>,
}

pub fn prepare(ops: Vec<Op>, places: &Places, work: &Path) -> Result<Launch, String> {
    let job = work.join("elevated-job.json");
    let report = work.join("elevated-report.json");
    let _ = std::fs::remove_file(&report);
    let mut sums = BTreeMap::new();
    for op in &ops {
        if let Op::Copy { from, to, .. } | Op::Move { from, to, .. } = op {
            // a missing source is reported by the step itself
            if let Ok(sum) = tree_sum(from) {
                sums.insert(to.clone(), sum);
            }
        }
    }
    let text = serde_json::to_string(&Job { ops, places: places.clone(), sums }).map_err(|e| e.to_string())?;
    std::fs::write(&job, &text).map_err(|e| format!("{}: {e}", job.display()))?;
    let args = vec![
        HELPER_ARG.to_string(),
        job.to_string_lossy().into_owned(),
        report.to_string_lossy().into_owned(),
        hex(Sha256::digest(text.as_bytes())),
    ];
    Ok(Launch { job, report, args })
}

/// Runs `ops` elevated and replays the helper's console lines into `log`
pub fn run_elevated(exe: &Path, ops: Vec<Op>, places: &Places, work: &Path, log: Log) -> Outcome {
    let fail = |msg: String, log: Log| {
        log(Level::Error, &msg);
        Outcome { errors: vec![msg], ..Default::default() }
    };
    let Launch { job, report, args } = match prepare(ops, places, work) {
        Ok(l) => l,
        Err(e) => return fail(e, log),
    };
    log(Level::Step, "Asking Windows for administrator rights (only for the VST3 folder)");
    // inside a PowerShell '…' string a ' is written '' (a user folder like C:\Users\O'Brien)
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let q = |p: &Path| format!("'{}'", esc(p));
    let script = format!(
        "$p=Start-Process -FilePath {} -ArgumentList @('{}', '\"{}\"', '\"{}\"', '{}') -Verb RunAs -Wait -PassThru -WindowStyle Hidden; exit $p.ExitCode",
        q(exe),
        HELPER_ARG,
        esc(&job),
        esc(&report),
        args[3]
    );
    let status = crate::system::hidden(Command::new("powershell").args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]))
    .status();
    if status.is_err() {
        return fail("could not start the administrator step".into(), log);
    }
    match std::fs::read_to_string(&report).ok().and_then(|s| serde_json::from_str::<Report>(&s).ok()) {
        Some(r) => {
            for (l, t) in &r.lines {
                log(*l, t);
            }
            r.outcome
        }
        None => fail("administrator rights were not given, nothing was written to the VST3 folder".into(), log),
    }
}

/// Call first thing in main(): when started as the elevated helper it does the job and returns the exit code
pub fn helper_main(args: &[String]) -> Option<i32> {
    if args.get(1).map(String::as_str) != Some(HELPER_ARG) {
        return None;
    }
    let [_, _, job, report, sum] = args else { return Some(2) };
    // read once: what is checked is what runs
    let Ok(text) = std::fs::read(job) else { return Some(2) };
    if hex(Sha256::digest(&text)) != *sum {
        return Some(3);
    }
    let Ok(job) = serde_json::from_slice::<Job>(&text) else { return Some(2) };
    let mut lines = vec![];
    let mut outcome = ops::execute(&job.ops, &job.places, false, &mut |l, t| lines.push((l, t.to_string())));
    for (to, want) in &job.sums {
        // a step that failed left nothing new there
        if !outcome.created.iter().any(|e| Path::new(&e.path) == to) || tree_sum(to).is_ok_and(|s| s == *want) {
            continue;
        }
        let _ = if to.is_dir() { std::fs::remove_dir_all(to) } else { std::fs::remove_file(to) };
        let msg = format!("{}: the files changed while they were being installed, taken away again", to.display());
        lines.push((Level::Error, msg.clone()));
        outcome.errors.push(msg);
        outcome.created.retain(|e| Path::new(&e.path) != to);
    }
    let code = if outcome.errors.is_empty() { 0 } else { 1 };
    let text = serde_json::to_string(&Report { outcome, lines }).unwrap_or_default();
    // only a new file: never through a link somebody left there
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(report) {
        let _ = f.write_all(text.as_bytes());
    }
    Some(code)
}
