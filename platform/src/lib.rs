//! MukiraFlow platform layer.
//!
//! Milestone 1 contains read-only environment probing: it inspects the
//! session, permissions and devices that later milestones depend on, and
//! reports problems with actionable explanations. It never changes system
//! state. Input capture/injection backends arrive in Milestone 3.

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

mod parse;
mod report;

pub use report::*;

/// Probe the current environment.
pub fn probe() -> EnvironmentReport {
    let mut report = EnvironmentReport {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        hostname: hostname(),
        linux: None,
        windows: None,
        findings: Vec::new(),
    };
    #[cfg(target_os = "linux")]
    {
        let l = linux::probe();
        report.findings.extend(linux::findings(&l));
        report.linux = Some(l);
    }
    #[cfg(windows)]
    {
        let w = windows::probe();
        report.findings.extend(windows::findings(&w));
        report.windows = Some(w);
    }
    report
}

/// The machine's hostname, or `None` if it cannot be determined.
pub fn hostname() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty())
    }
    #[cfg(target_os = "linux")]
    {
        linux::hostname()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn probe_runs_and_serializes() {
        let r = super::probe();
        assert_eq!(r.os, std::env::consts::OS);
        #[cfg(target_os = "linux")]
        assert!(r.linux.is_some());
        #[cfg(windows)]
        assert!(r.windows.is_some());
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"findings\""));
    }
}
