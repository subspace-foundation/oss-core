//! `oss-npc check <pack dir> [--map x.lvl] [--json]`: checks an NPC pack folder.
//! `oss-npc run <input.json>`: runs `run_npc` on a JSON input and prints its result.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use oss_npc::{CheckContext, Severity, check_report, parse_pack};

const USAGE: &str = "usage: oss-npc check <pack dir> [--map x.lvl] [--json]
       oss-npc run <input.json>

Checks the NPC pack in <pack dir> (the folder that holds server/): its NPC,
places, rewards, loot, spawner and quest files. With --map, place names are
also checked against the map's regions. --json prints the whole report.

run reads a run_npc input (the pack's files, players, spawns, script and
ticks, as the npc page's conformance vectors write it) and prints the event
log and the NPCs' final state as JSON.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("oss-npc: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut it = args.iter();
    match it.next().map(String::as_str) {
        Some("check") => {}
        Some("run") => {
            let path = it.next().ok_or(USAGE)?;
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let inp: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
            let out = oss_npc::run_npc_json(&inp)?;
            println!("{out}");
            return Ok(ExitCode::SUCCESS);
        }
        Some("-h" | "--help") | None => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        Some(other) => return Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
    let (mut dir, mut map, mut json) = (None, None, false);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--map" => map = Some(PathBuf::from(it.next().ok_or("--map needs a file")?)),
            "--json" => json = true,
            _ if dir.is_none() => dir = Some(PathBuf::from(a)),
            _ => return Err(format!("unexpected argument {a:?}\n\n{USAGE}")),
        }
    }
    let dir = dir.ok_or(USAGE)?;
    let mut files = Vec::new();
    read_dir(&dir, &dir.join("server"), &mut files)?;
    let mut cx = CheckContext::default();
    if let Some(map) = map {
        cx.regions = Some(map_regions(&map)?);
    }
    let pack = parse_pack(files);
    pack.within_limits().map_err(|p| p.message)?;
    let report = check_report(&pack, &cx);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report.to_json()).unwrap_or_default()
        );
    } else {
        for p in &report.problems {
            let file = p.file.as_deref().unwrap_or("(input)");
            let sev = match p.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            println!("{sev}: {file}: {} [{}]", p.message, p.code);
        }
        let errors = report
            .problems
            .iter()
            .filter(|p| p.severity == Severity::Error)
            .count();
        println!(
            "{} NPCs, {} quests; {} errors, {} warnings",
            report.npcs.len(),
            report.quests.len(),
            errors,
            report.problems.len() - errors
        );
    }
    Ok(if report.valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Every file under `dir`, by its pack path (relative to `root`, with `/`).
fn read_dir(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in entries {
        let path = e.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            read_dir(root, &path, out)?;
        } else {
            let rel = path.strip_prefix(root).map_err(|e| e.to_string())?;
            let mut name = Vec::new();
            for c in rel.components() {
                let c = c.as_os_str().to_str();
                name.push(c.ok_or_else(|| format!("{}: the name is not UTF-8", path.display()))?);
            }
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("{}: the file is not UTF-8 text", path.display()))?;
            out.push((name.join("/"), text));
        }
    }
    Ok(())
}

fn map_regions(path: &Path) -> Result<BTreeSet<String>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let level =
        oss_formats::lvl::Level::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(level
        .metadata
        .iter()
        .flat_map(|m| m.regions())
        .filter_map(|r| r.name().map(String::from))
        .collect())
}
