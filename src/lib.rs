#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-service-sandboxing: systemd service sandboxing directives.
//!
//! Parses the [Service] sandboxing hardening directives from unit
//! files and computes a sandboxing score. Also reads live values via
//! `systemctl show`.
//!
//! Covered directives (systemd.exec(5)):
//!   NoNewPrivileges, PrivateTmp, PrivateDevices, PrivateUsers,
//!   PrivateNetwork, PrivateIPC, PrivateMounts, PrivatePIDs,
//!   ProtectSystem, ProtectHome, ProtectKernelTunables,
//!   ProtectKernelModules, ProtectKernelLogs, ProtectControlGroups,
//!   ProtectClock, ProtectHostname, ProtectProc, ProcSubset,
//!   RestrictAddressFamilies, RestrictNamespaces, RestrictRealtime,
//!   RestrictSUIDSGID, LockPersonality, MemoryDenyWriteExecute,
//!   RemoveIPC, SystemCallFilter, SystemCallArchitectures,
//!   CapabilityBoundingSet, AmbientCapabilities.
//!
//! Env: `SIGMAOS_SYSTEMCTL`.

use std::collections::BTreeSet;
use std::io;
use std::process::Command;

/// All sandboxing directives we recognize, in rough "importance" order.
pub const DIRECTIVES: &[&str] = &[
    "NoNewPrivileges",
    "PrivateTmp",
    "PrivateDevices",
    "PrivateUsers",
    "PrivateNetwork",
    "PrivateIPC",
    "PrivateMounts",
    "PrivatePIDs",
    "ProtectSystem",
    "ProtectHome",
    "ProtectKernelTunables",
    "ProtectKernelModules",
    "ProtectKernelLogs",
    "ProtectControlGroups",
    "ProtectClock",
    "ProtectHostname",
    "ProtectProc",
    "ProcSubset",
    "RestrictAddressFamilies",
    "RestrictNamespaces",
    "RestrictRealtime",
    "RestrictSUIDSGID",
    "LockPersonality",
    "MemoryDenyWriteExecute",
    "RemoveIPC",
    "SystemCallFilter",
    "SystemCallArchitectures",
    "CapabilityBoundingSet",
    "AmbientCapabilities",
];

/// Parsed sandboxing configuration.
#[derive(Debug, Clone, Default)]
pub struct Sandbox {
    /// directive → raw value (as written in unit file).
    pub directives: Vec<(String, String)>,
}

impl Sandbox {
    /// Get a directive value.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.directives
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    /// Whether a boolean-ish directive is enabled (yes/true/1).
    pub fn enabled(&self, key: &str) -> bool {
        matches!(self.get(key), Some("yes" | "true" | "1"))
    }
    /// Count of directives set.
    pub fn count(&self) -> usize {
        self.directives.len()
    }
    /// Rough hardening score: weighted count of protective settings.
    /// Higher = more sandboxed. Pure heuristic.
    pub fn score(&self) -> u32 {
        let mut s = 0u32;
        for (k, v) in &self.directives {
            let w = match k.as_str() {
                "NoNewPrivileges" | "PrivateUsers" | "PrivateNetwork" | "SystemCallFilter" => 3,
                "PrivateTmp"
                | "PrivateDevices"
                | "ProtectSystem"
                | "ProtectHome"
                | "ProtectKernelTunables"
                | "ProtectKernelModules"
                | "RestrictAddressFamilies"
                | "RestrictNamespaces" => 2,
                _ => 1,
            };
            // strictest values get full weight; "no"/"false" get 0
            if matches!(v.as_str(), "no" | "false" | "~" | "") {
                continue;
            }
            s += w;
        }
        s
    }
}

/// Parse [Service] section sandboxing directives from unit text.
/// Handles `\` continuations and `!` negation prefixes on values.
pub fn parse_unit_sandbox(text: &str) -> Sandbox {
    let mut sb = Sandbox::default();
    let mut in_service = false;
    let mut pending_key: Option<String> = None;
    let mut pending_val = String::new();

    let flush = |sb: &mut Sandbox, key: &mut Option<String>, val: &mut String| {
        if let Some(k) = key.take() {
            let v = val.trim().to_string();
            if !v.is_empty() {
                sb.directives.push((k, v));
            }
            val.clear();
        }
    };

    for raw in text.lines() {
        let line = raw.trim_end();
        let t = line.trim();
        if t.starts_with('[') {
            flush(&mut sb, &mut pending_key, &mut pending_val);
            in_service = t.starts_with("[Service]");
            continue;
        }
        if !in_service || t.starts_with('#') || t.starts_with(';') || t.is_empty() {
            continue;
        }
        // continuation: line ending in \ joins next
        if let Some(k) = pending_key.take() {
            pending_val.push(' ');
            pending_val.push_str(t.trim_end_matches('\\').trim());
            if !line.trim_end().ends_with('\\') {
                let v = pending_val.trim().to_string();
                pending_key = None;
                if !v.is_empty() {
                    sb.directives.push((k, v));
                }
                pending_val.clear();
            } else {
                pending_key = Some(k);
            }
            continue;
        }
        let Some(eq) = t.find('=') else { continue };
        let key = t[..eq].trim().to_string();
        let val = t[eq + 1..].trim().to_string();
        if !DIRECTIVES.contains(&key.as_str()) {
            continue;
        }
        if val.ends_with('\\') && !val.ends_with("\\\\") {
            pending_key = Some(key);
            pending_val = val.trim_end_matches('\\').trim().to_string();
        } else {
            sb.directives.push((key, val));
        }
    }
    flush(&mut sb, &mut pending_key, &mut pending_val);
    sb
}

/// Live sandbox values via `systemctl show` (property names are same).
pub fn live_sandbox(unit: &str) -> io::Result<Sandbox> {
    let props = DIRECTIVES.join(",");
    let bin = std::env::var("SIGMAOS_SYSTEMCTL").unwrap_or_else(|_| "systemctl".into());
    let out = Command::new(bin)
        .args(["show", unit, "-p", &props, "--no-pager"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!("systemctl show {unit} failed")));
    }
    let mut sb = Sandbox::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some(eq) = line.find('=') else { continue };
        let (k, v) = (&line[..eq], &line[eq + 1..]);
        if DIRECTIVES.contains(&k) && v != "[not set]" {
            sb.directives.push((k.to_string(), v.to_string()));
        }
    }
    Ok(sb)
}

/// Which syscall groups are blocked/allowed by SystemCallFilter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    /// @group names allowed (whitelist) — everything else blocked.
    Allow,
    /// @group names blocked (blacklist).
    Block,
}

/// Parse a SystemCallFilter value → (kind, names).
/// `~` prefix = blacklist. Names may be @groups or syscall names.
pub fn parse_syscall_filter(v: &str) -> (FilterKind, BTreeSet<String>) {
    let mut kind = FilterKind::Allow;
    let mut names = BTreeSet::new();
    for tok in v.split_whitespace() {
        if let Some(rest) = tok.strip_prefix('~') {
            kind = FilterKind::Block;
            names.insert(rest.trim_start_matches('~').to_string());
        } else {
            names.insert(tok.to_string());
        }
    }
    // systemd treats empty filter as "all blocked" for Allow kind
    (kind, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let text = "[Unit]\nDescription=x\n[Service]\nExecStart=/bin/true\nNoNewPrivileges=yes\nPrivateTmp=yes\nProtectSystem=strict\n";
        let sb = parse_unit_sandbox(text);
        assert_eq!(sb.get("NoNewPrivileges"), Some("yes"));
        assert_eq!(sb.get("PrivateTmp"), Some("yes"));
        assert_eq!(sb.get("ProtectSystem"), Some("strict"));
        assert_eq!(sb.count(), 3);
        assert!(sb.score() > 0);
    }

    #[test]
    fn parse_ignores_non_service() {
        let text = "[Service]\nNoNewPrivileges=yes\n[Unit]\nPrivateTmp=yes\n";
        let sb = parse_unit_sandbox(text);
        // PrivateTmp is in [Unit] — shouldn't be picked up (keys only in [Service])
        assert_eq!(sb.get("NoNewPrivileges"), Some("yes"));
        assert_eq!(sb.get("PrivateTmp"), None);
    }

    #[test]
    fn parse_continuation() {
        let text = "[Service]\nSystemCallFilter=@system-service \\\n  @network-io\n";
        let sb = parse_unit_sandbox(text);
        assert_eq!(
            sb.get("SystemCallFilter"),
            Some("@system-service @network-io")
        );
    }

    #[test]
    fn score_weights() {
        let mut sb = Sandbox::default();
        sb.directives.push(("NoNewPrivileges".into(), "yes".into()));
        sb.directives.push(("PrivateTmp".into(), "yes".into()));
        assert_eq!(sb.score(), 5); // 3 + 2
        sb.directives.push(("ProtectSystem".into(), "no".into()));
        assert_eq!(sb.score(), 5); // "no" contributes 0
    }

    #[test]
    fn syscall_filter() {
        let (k, names) = parse_syscall_filter("@system-service ~mount");
        assert_eq!(k, FilterKind::Block);
        assert!(names.contains("@system-service"));
        assert!(names.contains("mount"));
    }

    #[test]
    fn live_check() {
        if std::process::Command::new("systemctl")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        if let Ok(sb) = live_sandbox("dbus.service") {
            eprintln!(
                "dbus sandbox: {} directives score={}",
                sb.count(),
                sb.score()
            );
            for (k, v) in sb.directives.iter().take(5) {
                eprintln!("  {k}={v}");
            }
        }
    }
}
pub mod sandbox;
