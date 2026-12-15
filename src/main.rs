#![forbid(unsafe_code)]
//! SigmaOS-boot — boot-phase tracking CLI.
//!
//! Commands:
//!   sigmaos-boot phases                  list known boot phases
//!   sigmaos-boot record <phase> [ms]     record a completed phase
//!   sigmaos-boot report [--log PATH]     summarize the boot log
//!   sigmaos-boot status [--log PATH]     show current boot state
//!
//! Log location: `--log PATH`, `$SIGMAOS_BOOT_LOG`, else
//! `$XDG_STATE_HOME/sigmaos/boot.log`. Each line is
//! `phase<TAB>duration_ms<TAB>unix_timestamp`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use sigmaos_boot::{BootPhase, BootState, BootTracker};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-boot: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-boot [--log PATH] <command>\n\
         \n\
         commands:\n\
         \x20 phases\n\
         \x20 record <phase> [duration-ms]\n\
         \x20 report\n\
         \x20 status";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn log_path(args: &[String]) -> Result<(PathBuf, Vec<String>), ExitCode> {
    let mut path = std::env::var("SIGMAOS_BOOT_LOG")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("XDG_STATE_HOME")
                .ok()
                .map(|d| PathBuf::from(d).join("sigmaos/boot.log"))
        })
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/state/sigmaos/boot.log"))
        })
        .unwrap_or_else(|| PathBuf::from("boot.log"));
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--log" {
            match it.next() {
                Some(p) => path = PathBuf::from(p),
                None => return Err(fail("--log requires a path")),
            }
        } else {
            rest.push(a.clone());
        }
    }
    Ok((path, rest))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parse the log into a tracker; malformed lines are skipped.
fn load_tracker(path: &std::path::Path) -> Result<BootTracker, String> {
    let mut tracker = BootTracker::new();
    tracker.start();
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(tracker),
        Err(e) => return Err(e.to_string()),
    };
    for line in text.lines() {
        let mut f = line.split('\t');
        let (Some(name), Some(ms), Some(_ts)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let (Some(phase), Ok(dur)) = (BootPhase::from_name(name), ms.parse::<u64>()) else {
            continue;
        };
        tracker.advance(phase, dur);
    }
    if tracker
        .phases()
        .last()
        .is_some_and(|(p, _)| *p == BootPhase::Target)
    {
        tracker.success();
    }
    Ok(tracker)
}

fn state_name(s: BootState) -> String {
    match s {
        BootState::Pending(p) => format!("pending:{}", p.name()),
        BootState::Running(p) => format!("running:{}", p.name()),
        BootState::Failed(p) => format!("failed:{}", p.name()),
        BootState::Success => "success".into(),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help();
    }
    let (path, rest) = match log_path(&args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let Some((cmd, cmd_args)) = rest.split_first() else {
        usage();
    };

    match cmd.as_str() {
        "phases" => {
            for p in [
                BootPhase::Firmware,
                BootPhase::Bootloader,
                BootPhase::Kernel,
                BootPhase::Init,
                BootPhase::Target,
            ] {
                println!("{}", p.name());
            }
            ExitCode::SUCCESS
        }
        "record" => {
            let name = match cmd_args.first() {
                Some(n) => n.as_str(),
                None => usage(),
            };
            let Some(phase) = BootPhase::from_name(name) else {
                return fail(format!("unknown phase: {name}"));
            };
            let dur = match cmd_args.get(1) {
                Some(d) => match d.parse::<u64>() {
                    Ok(v) => v,
                    Err(_) => return fail(format!("invalid duration: {d}")),
                },
                None => 0,
            };
            if let Some(parent) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return fail(format!("cannot create {}: {e}", parent.display()));
                }
            }
            let line = format!("{}\t{}\t{}\n", phase.name(), dur, now());
            match std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                Ok(mut f) => {
                    use std::io::Write;
                    if let Err(e) = f.write_all(line.as_bytes()) {
                        return fail(format!("cannot write {}: {e}", path.display()));
                    }
                }
                Err(e) => return fail(format!("cannot open {}: {e}", path.display())),
            }
            println!("recorded {} ({} ms)", phase.name(), dur);
            ExitCode::SUCCESS
        }
        "report" => match load_tracker(&path) {
            Ok(t) => {
                for (p, d) in t.phases() {
                    println!("{:<12} {:>8} ms", p.name(), d);
                }
                println!("{:<12} {:>8} ms", "total", t.total_duration_ms());
                println!("state: {}", state_name(t.state()));
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("cannot read {}: {e}", path.display())),
        },
        "status" => match load_tracker(&path) {
            Ok(t) => {
                println!("state: {}", state_name(t.state()));
                println!("phases recorded: {}", t.phases().len());
                println!("total: {} ms", t.total_duration_ms());
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("cannot read {}: {e}", path.display())),
        },
        _ => usage(),
    }
}
