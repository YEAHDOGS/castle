//! The box's inventory: everything about the machine Castle runs on. What it is (board,
//! processor, memory, every PCI and USB device), what is installed (every package, every
//! service, socket, timer and mount systemd knows), what is running (every process), its
//! disks, sensors, network interfaces, who signed in, and what is failing.
//!
//! Each report is a bash script compiled into this binary and fed to bash on its standard
//! input, exactly like the security audits (security.rs), so there is no script on disk
//! for anyone to swap. They only read. Run as the `castle` account, so a few things that
//! need root (memory sticks, serial numbers, SMART) are left out, and the system journal is
//! only read when that account may read it.

use serde::Serialize;

use crate::security;

struct Script {
    id: &'static str,
    label: &'static str,
    about: &'static str,
    script: &'static str,
}

macro_rules! report {
    ($id:literal, $label:literal, $about:literal) => {
        Script { id: $id, label: $label, about: $about, script: include_str!(concat!("../inventory/", $id, ".sh")) }
    };
}

const REPORTS: [Script; 10] = [
    report!("overview", "This machine", "What it is, what it runs and how it is doing"),
    report!("packages", "Packages", "Every installed package: version, why it is there, size and when it came"),
    report!("services", "Services", "Every service, socket, timer and mount: whether it starts with the box and what it is doing"),
    report!("processes", "Processes", "Everything running right now, busiest first"),
    report!("hardware", "Hardware", "The board, processor, memory and every PCI and USB device"),
    report!("disks", "Disks", "Every disk and partition, how full each is and how it is connected"),
    report!("network", "Network interfaces", "Every interface, its addresses, speed and traffic since start"),
    report!("sensors", "Temperatures", "Temperatures, fans and voltages the machine reports"),
    report!("logins", "Sign-ins", "Who is signed in now, and the sign-ins and restarts the system recorded"),
    report!("problems", "Problems", "Failed services, and errors logged since the box started"),
];

#[derive(Serialize)]
pub struct ReportInfo {
    id: &'static str,
    label: &'static str,
    about: &'static str,
}

#[derive(Serialize)]
pub struct ReportList {
    /// False where reports cannot run (not Linux, or no bash).
    available: bool,
    reason: &'static str,
    reports: Vec<ReportInfo>,
}

#[derive(Serialize)]
pub struct Report {
    id: &'static str,
    at: u64,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    /// True when the box runs without root, so some details are missing.
    limited: bool,
}

pub fn list() -> ReportList {
    let reason = security::scripts_unavailable();
    ReportList {
        available: reason.is_none(),
        reason: reason.unwrap_or(""),
        reports: REPORTS.iter().map(|r| ReportInfo { id: r.id, label: r.label, about: r.about }).collect(),
    }
}

pub fn run(id: &str) -> Result<Report, String> {
    let report = REPORTS.iter().find(|r| r.id == id).ok_or("no such report")?;
    if let Some(reason) = security::scripts_unavailable() {
        return Err(reason.into());
    }
    let (columns, rows, limited) = security::run_table_script(report.script)?;
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    Ok(Report { id: report.id, at, columns, rows, limited })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_report_is_a_read_only_table() {
        for report in &REPORTS {
            assert!(report.script.starts_with("#!/usr/bin/env bash"), "{} needs a bash shebang", report.id);
            assert!(report.script.contains("printf '"), "{} must print a header", report.id);
            for verb in [" rm -", "\nrm ", " mv -","systemctl start", "systemctl stop", "systemctl restart", "pacman -S", "pacman -R", "> /"] {
                assert!(!report.script.contains(verb), "{} must only read, but has {verb:?}", report.id);
            }
        }
        assert!(run("nope").is_err());
        assert_eq!(list().reports.len(), REPORTS.len());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_overview_names_the_machine() {
        if security::scripts_unavailable().is_some() {
            return;
        }
        let report = run("overview").unwrap();
        assert_eq!(report.columns, ["FIELD", "VALUE"]);
        assert!(report.rows.iter().any(|row| row[0] == "Name"));
    }
}
