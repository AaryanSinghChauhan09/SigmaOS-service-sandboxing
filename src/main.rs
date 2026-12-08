#![forbid(unsafe_code)]
//! SigmaOS-service-sandboxing — sandboxing directives CLI.
//!
//! Commands:
//!   parse <file>       extract sandboxing directives from unit file
//!   score <file>       print hardening score
//!   live <unit>        read live values via systemctl show
//!   filter <value>     parse SystemCallFilter
//!
//! Env: SIGMAOS_SYSTEMCTL.

use std::process::ExitCode;

use service_sandboxing::{live_sandbox, parse_syscall_filter, parse_unit_sandbox, FilterKind};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-service-sandboxing: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-service-sandboxing <parse|score|live|filter> ...");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "parse" => {
            let Some(f) = args.get(1) else { return usage() };
            match std::fs::read_to_string(f) {
                Ok(text) => {
                    let sb = parse_unit_sandbox(&text);
                    for (k, v) in &sb.directives {
                        println!("{k}={v}");
                    }
                    println!("# {} directives", sb.count());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "score" => {
            let Some(f) = args.get(1) else { return usage() };
            match std::fs::read_to_string(f) {
                Ok(text) => {
                    let sb = parse_unit_sandbox(&text);
                    println!("{}", sb.score());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "live" => {
            let Some(u) = args.get(1) else { return usage() };
            match live_sandbox(u) {
                Ok(sb) => {
                    for (k, v) in &sb.directives {
                        println!("{k}={v}");
                    }
                    println!("# {} directives, score {}", sb.count(), sb.score());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "filter" => {
            let Some(v) = args.get(1) else { return usage() };
            let (kind, names) = parse_syscall_filter(v);
            println!(
                "kind: {}",
                match kind {
                    FilterKind::Allow => "allowlist",
                    FilterKind::Block => "blocklist",
                }
            );
            for n in names {
                println!("  {n}");
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
