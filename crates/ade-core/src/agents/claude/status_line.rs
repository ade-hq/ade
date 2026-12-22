//! The command of the status line ADE registers for Claude Code (adapters.md 4.1).
//!
//! Claude Code takes the status line as one string that a shell runs: no `args`, no exec form.
//! On Windows the shell is Git Bash or PowerShell, and a quoted path with a space starts in only
//! one of them (ADE-414). So ADE names the forwarder in the first of these ways that works, by what
//! the launch knows, never by guessing which shell Claude Code will pick:
//!
//! 1. the bare launcher name, `ade-hook.exe`, when this launch puts `<data>/bin` first on the PATH
//!    of the child (`cli_environment`) and the launcher is there;
//! 2. the path with forward slashes and no quotes, when it is plain (below);
//! 3. the 8.3 short path, when the volume has one and it is plain;
//! 4. none: the owner's own status line stays, the hooks still work, and the account's limit
//!    reads unknown for the session, never zero.
//!
//! A plain path has only ASCII letters and digits and `: / . _ - ~`: no space and nothing a shell
//! reads as an operator, so it needs no quotes in either shell.
//!
//! Linux and macOS keep the quoted string they always had.

use std::{ffi::OsStr, io, path::Path};

use ade_platform::{
    Environment, HostOs, Platform, Stage, host_os, quote_hook_argument_for, short_path,
};
use serde_json::json;

use super::LaunchPlan;
use crate::{homes::service::ensure_stable_launcher, wire::agents::AccountClient};

/// The launcher's stem under `<data>/bin/`. Codex's hook entries name `<data>/bin/ade-hook`
/// with no extension (homes.md 3.2); this launcher is the one with the extension Windows needs
/// to find a program by name.
const HOOK_LAUNCHER: &str = "ade-hook";
const WINDOWS_LAUNCHER: &str = "ade-hook.exe";
const TAIL: &str = "--ade-hook claude_statusline";

/// What a launch knows about the ways to name the forwarder in the status line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// The file name of a launcher in `<data>/bin` that this launch starts by that name alone: it
    /// is there, and `<data>/bin` is first on the child's PATH.
    pub bare_name: Option<String>,
    /// The 8.3 short form of the forwarder's path.
    pub short_path: Option<String>,
}

/// The command `settings` writes before a launch has looked at anything: on Windows the first
/// choice, the bare name, and elsewhere the quoted path. `LaunchPlan::choose_status_line` settles
/// it once the launch's environment is final.
pub(super) fn first_choice(os: HostOs, forwarder: &str) -> String {
    let name = if os == HostOs::Windows {
        WINDOWS_LAUNCHER.to_owned()
    } else {
        quote_hook_argument_for(os, forwarder)
    };
    format!("{name} {TAIL}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Linux and macOS: the quoted forwarder path.
    Quoted,
    BareName,
    ForwardSlashes,
    ShortPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StatusLine {
    Command {
        command: String,
        way: Way,
    },
    /// No name works in either shell: ADE registers no status line.
    OwnerKept,
}

impl StatusLine {
    fn stage(&self) -> &'static str {
        match self {
            Self::Command {
                way: Way::Quoted, ..
            } => "adapter.claude.statusline_quoted",
            Self::Command {
                way: Way::BareName, ..
            } => "adapter.claude.statusline_bare_name",
            Self::Command {
                way: Way::ForwardSlashes,
                ..
            } => "adapter.claude.statusline_forward_slashes",
            Self::Command {
                way: Way::ShortPath,
                ..
            } => "adapter.claude.statusline_short_path",
            Self::OwnerKept => "adapter.claude.statusline_owner_kept",
        }
    }
}

fn plain(path: &str) -> bool {
    !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-' | '~'))
}

fn forward(path: &str) -> String {
    path.replace('\\', "/")
}

/// The status line command for `forwarder` on `os`, from what the launch knows.
pub(super) fn status_line(os: HostOs, forwarder: &str, facts: &Facts) -> StatusLine {
    let command = |name: &str, way| StatusLine::Command {
        command: format!("{name} {TAIL}"),
        way,
    };
    if os != HostOs::Windows {
        return command(&quote_hook_argument_for(os, forwarder), Way::Quoted);
    }
    if let Some(name) = facts.bare_name.as_deref().filter(|name| plain(name)) {
        return command(name, Way::BareName);
    }
    let slashes = forward(forwarder);
    if plain(&slashes) {
        return command(&slashes, Way::ForwardSlashes);
    }
    if let Some(short) = facts
        .short_path
        .as_deref()
        .map(forward)
        .filter(|p| plain(p))
    {
        return command(&short, Way::ShortPath);
    }
    StatusLine::OwnerKept
}

/// Makes `<data>/bin/ade-hook.exe` (Windows; `ade-hook` elsewhere) the current core binary, the
/// way `ade-memory`'s launcher is made (`ade_memory::launcher`), and returns its file name. On
/// Windows that is a copy, so no administrator right is needed. It is the copy Codex's entries
/// name without the extension, kept current by the same function (`ensure_stable_launcher`): a
/// copy of an older core is replaced, and one that a running status line holds open stays for
/// this launch, so a launch never fails for it while a program is there.
fn ensure_hook_launcher(data: &Path, core: &Path) -> io::Result<String> {
    let name = ade_memory::launcher::exe_file_name(HOOK_LAUNCHER);
    ensure_stable_launcher(data, core, &name)?;
    Ok(name)
}

fn gather(platform: &Platform, forwarder: &Path, env: &Environment) -> Facts {
    let data = &platform.paths.dirs().data;
    let bin = data.join("bin");
    // `cli_environment` puts `bin` first; read what the child will really get.
    let first = env
        .get(OsStr::new("PATH"))
        .and_then(|path| std::env::split_paths(path).next());
    let bare_name = (first.as_ref() == Some(&bin))
        .then(|| ensure_hook_launcher(data, forwarder).ok())
        .flatten();
    Facts {
        bare_name,
        short_path: short_path(forwarder).and_then(|path| path.to_str().map(str::to_owned)),
    }
}

impl LaunchPlan {
    /// Settles the status line command of a Claude Code launch on Windows, once the child's
    /// environment is final and before the settings file is written. `env` is that environment.
    /// Elsewhere the quoted string `settings` wrote stays.
    pub(crate) fn choose_status_line(&mut self, platform: &Platform, env: &Environment) {
        if host_os() != HostOs::Windows
            || self.generation.binding.client != AccountClient::ClaudeCode
        {
            return;
        }
        let Ok(forwarder) = std::env::current_exe() else {
            return;
        };
        let Some(text) = forwarder.to_str() else {
            return;
        };
        let facts = gather(platform, &forwarder, env);
        let choice = status_line(HostOs::Windows, text, &facts);
        platform
            .trace
            .emit(&self.spec.tag, None, Stage::Core(choice.stage()));
        if let Some(settings) = self.settings.as_mut() {
            apply(settings, choice);
        }
    }
}

/// Puts the choice into the launch overlay: the command of the `statusLine` entry `settings`
/// wrote (which keeps the owner's `padding` and `refreshInterval`), or no `statusLine` at all.
fn apply(settings: &mut serde_json::Value, choice: StatusLine) {
    match choice {
        StatusLine::Command { command, .. } => {
            if settings.get("statusLine").is_some() {
                settings["statusLine"]["command"] = json!(command);
            }
        }
        StatusLine::OwnerKept => {
            if let Some(settings) = settings.as_object_mut() {
                settings.remove("statusLine");
            }
        }
    }
}

#[cfg(test)]
mod tests;
