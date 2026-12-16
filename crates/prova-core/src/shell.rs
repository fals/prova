//! The shell a suite's command runs in (ADR 0041 section 3).
//!
//! A pipe in a command string hides a failing exit: `go test ./... | tee log`
//! exits with `tee`'s status. prova keeps pipes honest for the command string
//! it is given, by running it with `pipefail`:
//!
//! | Shell available                                  | Runs as                        | Note |
//! |--------------------------------------------------|--------------------------------|------|
//! | `bash` on `PATH`                                 | `bash -o pipefail -c`          | none |
//! | no bash; `sh` accepts `set -o pipefail`          | `sh -c 'set -o pipefail; ...'` | none |
//! | no bash; `sh` refuses `set -o pipefail`          | `sh -c`                        | yes  |
//!
//! A pipe inside a script or a Makefile recipe is the script's own: it is not
//! reached from here (`prova adopt` finds those).

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// What the host offers, probed once per process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shells {
    /// An executable `bash` is on `PATH`.
    pub bash: bool,
    /// `sh -c 'set -o pipefail'` succeeds.
    pub sh_pipefail: bool,
}

/// The note said when pipes cannot be kept honest.
pub const NO_PIPEFAIL_NOTE: &str =
    "pipes in this command can hide a failing exit: install bash or remove the pipe";

/// A command line to spawn for a command string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellPlan {
    pub program: &'static str,
    pub args: Vec<String>,
    /// Said in the run's block when pipefail could not be applied.
    pub note: Option<&'static str>,
}

/// Which shell runs `script`, given what the host offers. Pure: the table
/// above, one row per case.
pub fn plan_with(script: &str, shells: Shells) -> ShellPlan {
    if shells.bash {
        return ShellPlan {
            program: "bash",
            args: vec!["-o".into(), "pipefail".into(), "-c".into(), script.into()],
            note: None,
        };
    }
    if shells.sh_pipefail {
        return ShellPlan {
            program: "sh",
            args: vec!["-c".into(), format!("set -o pipefail; {script}")],
            note: None,
        };
    }
    ShellPlan {
        program: "sh",
        args: vec!["-c".into(), script.into()],
        note: Some(NO_PIPEFAIL_NOTE),
    }
}

/// Whether an executable file named `program` is in a `PATH` directory.
pub fn on_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    // Executable by this user, as the shell's lookup checks it.
    std::env::split_paths(&path).any(|dir| {
        let p = dir.join(program);
        Path::new(&p).metadata().is_ok_and(|m| m.is_file())
            && rustix::fs::access(&p, rustix::fs::Access::EXEC_OK).is_ok()
    })
}

/// Probes the host: bash on `PATH`, else whether `sh` takes pipefail.
pub fn detect() -> Shells {
    static SHELLS: OnceLock<Shells> = OnceLock::new();
    *SHELLS.get_or_init(|| {
        let bash = on_path("bash");
        let sh_pipefail = !bash
            && Command::new("sh")
                .args(["-c", "set -o pipefail"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        Shells { bash, sh_pipefail }
    })
}

/// Which shell runs `script` on this host.
pub fn plan(script: &str) -> ShellPlan {
    plan_with(script, detect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row per case of the table: the pipefail shell matrix of ADR 0041.
    #[test]
    fn the_shell_follows_what_the_host_offers() {
        for (bash, sh_pipefail, program, first_arg, noted) in [
            (true, true, "bash", "-o", false),
            (true, false, "bash", "-o", false),
            (false, true, "sh", "-c", false),
            (false, false, "sh", "-c", true),
        ] {
            let p = plan_with("a | b", Shells { bash, sh_pipefail });
            assert_eq!(p.program, program, "bash={bash} sh_pipefail={sh_pipefail}");
            assert_eq!(p.args[0], first_arg);
            assert_eq!(p.note.is_some(), noted);
            assert!(p.args.last().unwrap().ends_with("a | b"));
        }
        let p = plan_with(
            "x",
            Shells {
                bash: false,
                sh_pipefail: true,
            },
        );
        assert_eq!(p.args[1], "set -o pipefail; x");
        let p = plan_with(
            "x",
            Shells {
                bash: false,
                sh_pipefail: false,
            },
        );
        assert_eq!(p.args[1], "x", "no pipefail to prepend");
    }
}
