//! The shell VHS starts, replaced by asciinema recording that shell.
//!
//! VHS runs its shell (`bash`, `zsh`...) in ttyd by name, from `PATH`. For a
//! Tape run Hunt puts a directory first on `PATH` holding a link named after
//! the shell that points at the `hunt` binary itself. Started under that name
//! with [`ENV`] set, `hunt` does not parse its arguments: it execs
//! `asciinema rec` on the real shell, so the recording has the terminal's real
//! output (colors, cursor moves), and turns on the shell's OSC 133 command
//! marks. The video still comes from VHS.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Environment variable carrying [`Shim`] as JSON.
pub const ENV: &str = "HUNT_TAPE_SHIM";

/// Shells VHS can start.
pub const SHELLS: &[&str] = &[
    "bash",
    "zsh",
    "fish",
    "sh",
    "nu",
    "osh",
    "xonsh",
    "pwsh",
    "powershell",
];

/// Shells Hunt can mark commands in, so Tapes can have expectations.
pub const MARKED: &[&str] = &["bash", "zsh", "fish", "nu"];

/// The `.zshrc` of a recorded zsh: OSC 133 marks around every command.
/// `$?` in the first `precmd` is the command's exit status.
const ZSHRC: &str = r#"unset ZDOTDIR
__hunt_running() { printf '\e]133;C\a' }
__hunt_finished() { printf '\e]133;D;%s\a' "$?" }
preexec_functions+=(__hunt_running)
precmd_functions=(__hunt_finished $precmd_functions)
"#;

/// The same marks for fish. fish 4 also prints its own, which carry the
/// command line after the `C`; Hunt reads these.
const FISH: &str = r"function __hunt_running --on-event fish_preexec; printf '\e]133;C\a'; end
function __hunt_finished --on-event fish_postexec; printf '\e]133;D;%s\a' $status; end";

/// nushell prints the marks itself when told to.
const NU: &str = "$env.config.shell_integration.osc133 = true; ";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shim {
    /// Where asciinema writes the recording.
    pub cast: PathBuf,
    /// The real shell's path.
    pub shell: PathBuf,
    /// `PATH` without the shim directory, for the session.
    pub path: String,
    /// Command that runs asciinema.
    pub asciinema: Vec<String>,
    /// An empty directory, so the user's asciinema config does not apply.
    pub config_home: PathBuf,
    /// A directory for the recorded zsh's `.zshrc`.
    pub zdotdir: PathBuf,
}

/// When this process is the shim, execs asciinema and never returns
/// (`Some` only if that failed). `None` when it is plain `hunt`.
pub fn run_if_shim() -> Option<String> {
    let json = std::env::var(ENV).ok()?;
    let argv0 = std::env::args_os().next()?;
    let name = Path::new(&argv0).file_name()?.to_str()?.to_string();
    if !SHELLS.contains(&name.as_str()) {
        return None;
    }
    let shim: Shim = match serde_json::from_str(&json) {
        Ok(s) => s,
        Err(e) => return Some(format!("hunt: bad {ENV}: {e}")),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let err = shim.command(&name, &args).exec();
    Some(format!(
        "hunt: cannot start {}: {err}",
        shim.asciinema.join(" ")
    ))
}

impl Shim {
    /// Writes the files the recorded shell reads at start.
    pub fn prepare(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config_home)?;
        std::fs::create_dir_all(&self.zdotdir)?;
        std::fs::write(self.zdotdir.join(".zshrc"), ZSHRC)
    }

    /// The arguments VHS chose for the shell, plus what turns on the marks.
    fn args(&self, name: &str, args: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for a in args {
            match (name, a.as_str()) {
                // Hunt's own `.zshrc` must load; the system's must not.
                ("zsh", "--no-rcs") => out.push("--no-global-rcs".into()),
                ("nu", _) if out.last().is_some_and(|p| p == "--execute") => {
                    out.push(format!("{NU}{a}"));
                }
                _ => out.push(a.clone()),
            }
        }
        if name == "fish" {
            out.extend(["-C".into(), FISH.into()]);
        }
        out
    }

    fn command(&self, name: &str, args: &[String]) -> Command {
        // asciinema runs the session through `sh -c`, and a non-interactive
        // shell drops PS1 from its environment: pass the prompt VHS chose
        // (and the command marks) as assignments in front of the shell.
        let mut vars: Vec<(String, String)> = Vec::new();
        if let ("bash" | "osh", Ok(ps1)) = (name, std::env::var("PS1")) {
            vars.push(("PS1".into(), ps1));
        }
        if name == "bash" {
            vars.push(("PS0".into(), "\\e]133;C\\a".into()));
            vars.push((
                "PROMPT_COMMAND".into(),
                "printf '\\033]133;D;%s\\007' \"$?\"".into(),
            ));
        }
        if name == "zsh" {
            vars.push((
                "ZDOTDIR".into(),
                self.zdotdir.to_string_lossy().into_owned(),
            ));
        }
        vars.push(("PATH".into(), self.path.clone()));
        let mut line = String::new();
        for (k, v) in &vars {
            line.push_str(&format!("{k}={} ", quote(v)));
        }
        line.push_str("exec ");
        line.push_str(&quote(&self.shell.to_string_lossy()));
        for a in self.args(name, args) {
            line.push(' ');
            line.push_str(&quote(&a));
        }
        let mut cmd = Command::new(&self.asciinema[0]);
        cmd.args(&self.asciinema[1..])
            .args(["rec", "--quiet", "--overwrite", "--command"])
            .arg(line)
            .arg(&self.cast)
            .env_remove(ENV)
            .env_remove("ASCIINEMA_REC")
            .env_remove("ASCIINEMA_SESSION")
            .env("ASCIINEMA_CONFIG_HOME", &self.config_home);
        cmd
    }
}

/// Single-quotes `s` for `sh`.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote("it's"), "'it'\\''s'");
    }
}
