//! Steps that need admin rights (Windows: VST3 into Common Files) run in a second copy of JXMP Center started
//! through UAC. Only those steps go there; everything else runs as the user.

use crate::log::{Level, Log};
use crate::ops::{self, Op, Outcome};
use crate::places::Places;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

pub const HELPER_ARG: &str = "--run-plan";

#[derive(Serialize, Deserialize)]
struct Job {
    ops: Vec<Op>,
    places: Places,
}

#[derive(Serialize, Deserialize, Default)]
struct Report {
    outcome: Outcome,
    lines: Vec<(Level, String)>,
}

/// Runs `ops` elevated and replays the helper's console lines into `log`
pub fn run_elevated(exe: &Path, ops: Vec<Op>, places: &Places, work: &Path, log: Log) -> Outcome {
    let job = work.join("elevated-job.json");
    let report = work.join("elevated-report.json");
    let _ = std::fs::remove_file(&report);
    let fail = |msg: String, log: Log| {
        log(Level::Error, &msg);
        Outcome { errors: vec![msg], ..Default::default() }
    };
    let text = match serde_json::to_string(&Job { ops, places: places.clone() }) {
        Ok(t) => t,
        Err(e) => return fail(e.to_string(), log),
    };
    if let Err(e) = std::fs::write(&job, text) {
        return fail(format!("{}: {e}", job.display()), log);
    }
    log(Level::Step, "Asking Windows for administrator rights (only for the VST3 folder)");
    // inside a PowerShell '…' string a ' is written '' (a user folder like C:\Users\O'Brien)
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let q = |p: &Path| format!("'{}'", esc(p));
    let script = format!(
        "$p=Start-Process -FilePath {} -ArgumentList @('{}', '\"{}\"', '\"{}\"') -Verb RunAs -Wait -PassThru -WindowStyle Hidden; exit $p.ExitCode",
        q(exe),
        HELPER_ARG,
        esc(&job),
        esc(&report)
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
    if args.get(1).map(String::as_str) != Some(HELPER_ARG) || args.len() < 4 {
        return None;
    }
    let job: Job = match std::fs::read_to_string(&args[2]).ok().and_then(|s| serde_json::from_str(&s).ok()) {
        Some(j) => j,
        None => return Some(2),
    };
    let mut lines = vec![];
    let outcome = ops::execute(&job.ops, &job.places, false, &mut |l, t| lines.push((l, t.to_string())));
    let code = if outcome.errors.is_empty() { 0 } else { 1 };
    let _ = std::fs::write(&args[3], serde_json::to_string(&Report { outcome, lines }).unwrap_or_default());
    Some(code)
}
