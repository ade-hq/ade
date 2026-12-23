//! The command of the status line ADE registers for Claude Code (adapters.md 4.1).
//!
//! Claude Code takes the status line as one string that a shell runs: no `args`, no exec form.
//! On Windows the shell is Git Bash or PowerShell, and a quoted path with a space starts in only
//! one of them (ADE-414). So ADE names the forwarder in the first of these ways that works, by
//! what the launch knows, never by guessing which shell Claude Code will pick (the plain
//! forward-slash path started in every shell in native run 51096173589, so it comes first):
//!
//! 1. the path with forward slashes and no quotes, when it is plain (below);
//! 2. the 8.3 short path, when Windows gives one that leads to the same file as the forwarder and
//!    is itself plain: it needs no PATH, and the launch checks it before it starts anything;
//! 3. the bare launcher name, `ade-hook.exe`, when this launch puts `<data>/bin` first on the
//!    PATH of the child (`cli_environment`) and the launcher is there. Known weakness: a PowerShell
//!    profile can replace PATH, and then the name finds nothing and the limit reading is missing
//!    without a sign. The launcher is made or refreshed only when this step is chosen;
//! 4. none: ADE registers no status line, so the owner's own stays; the hook entries are left as
//!    they are (that they run on Windows is not verified), and the account's limit has no reading
//!    for the session, never zero.
//!
//! A plain path has only ASCII letters and digits and `: / . _ - ~`: no space and nothing a shell
//! reads as an operator, so it needs no quotes in either shell.
//!
//! Linux and macOS keep the quoted string they always had.

use std::{ffi::OsStr, fs, io, path::Path};

use ade_platform::{
    Environment, HostOs, Platform, Stage, host_os, is_plain_hook_path as plain,
    quote_hook_argument_for, short_path,
};
use serde_json::json;

use super::LaunchPlan;
use crate::{
    homes::service::ensure_stable_launcher,
    wire::agents::{AccountClient, AdapterNote},
};

/// The launcher's stem under `<data>/bin/`. Windows needs the extension to find a program by name.
const HOOK_LAUNCHER: &str = "ade-hook";
const WINDOWS_LAUNCHER: &str = "ade-hook.exe";
const TAIL: &str = "--ade-hook claude_statusline";

/// What a launch knows about the ways to name the forwarder in the status line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// The 8.3 short form of the forwarder's path, once `verified_short_path` has found that it
    /// differs from the long path and leads to the same file.
    pub short_path: Option<String>,
    /// The file name of a launcher in `<data>/bin` that this launch starts by that name alone: it
    /// is there, and `<data>/bin` is first on the child's PATH.
    pub bare_name: Option<String>,
}

/// The command `settings` writes before a launch has looked at anything: on Windows the first
/// choice, the forward-slash path (the quoted path when that is not plain), and elsewhere the
/// quoted path. `LaunchPlan::choose_status_line` settles it once the launch's environment is
/// final.
pub(super) fn first_choice(os: HostOs, forwarder: &str) -> String {
    match status_line(os, forwarder, &Facts::default()) {
        StatusLine::Command { command, .. } => command,
        StatusLine::OwnerKept => format!("{} {TAIL}", quote_hook_argument_for(os, forwarder)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Linux and macOS: the quoted forwarder path.
    Quoted,
    ForwardSlashes,
    ShortPath,
    BareName,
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
                way: Way::ForwardSlashes,
                ..
            } => "adapter.claude.statusline_forward_slashes",
            Self::Command {
                way: Way::ShortPath,
                ..
            } => "adapter.claude.statusline_short_path",
            Self::Command {
                way: Way::BareName, ..
            } => "adapter.claude.statusline_bare_name",
            Self::OwnerKept => "adapter.claude.statusline_owner_kept",
        }
    }

    /// Why the role's limit has no reading in this session, for its tab (adapters.md 6.1).
    fn note(&self) -> Option<AdapterNote> {
        (*self == Self::OwnerKept).then_some(AdapterNote::StatuslineUnavailable)
    }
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
    if let Some(name) = facts.bare_name.as_deref().filter(|name| plain(name)) {
        return command(name, Way::BareName);
    }
    StatusLine::OwnerKept
}

/// Whether two spellings are one path: slashes either way, letter case ignored (Windows).
fn same_text(a: &str, b: &str) -> bool {
    forward(a).eq_ignore_ascii_case(&forward(b))
}

/// The short path Windows gave for `long`, when it can be used: it is not the long path again
/// (a volume that keeps no short names answers with the path as given, and that is no short path)
/// and it leads to the same file as `long`. The file is the same when both canonical paths are.
fn verified_short_path(long: &Path, short: Option<std::path::PathBuf>) -> Option<String> {
    let short = short?;
    let (short_text, long_text) = (short.to_str()?, long.to_str()?);
    if same_text(short_text, long_text) {
        return None;
    }
    (fs::canonicalize(&short).ok()? == fs::canonicalize(long).ok()?).then(|| short_text.to_owned())
}

/// Every program the status line command of `forwarder` can start with on Windows, in the order
/// of the ways above, for a reader that checks a registered entry (`ade-replay`). The bare name
/// is a spelling of the forwarder too: it names a copy of the core binary.
pub fn status_line_programs(forwarder: &str) -> Vec<String> {
    let mut programs = Vec::new();
    let slashes = forward(forwarder);
    if plain(&slashes) {
        programs.push(slashes);
    }
    if let Some(short) = verified_short_path(Path::new(forwarder), short_path(Path::new(forwarder)))
        .map(|short| forward(&short))
        .filter(|short| plain(short))
    {
        programs.push(short);
    }
    programs.push(WINDOWS_LAUNCHER.to_owned());
    programs
}

/// Makes `<data>/bin/ade-hook.exe` (Windows; `ade-hook` elsewhere) the current core binary, the
/// way `ade-memory`'s launcher is made (`ade_memory::launcher`), and returns its file name. On
/// Windows that is a copy, so no administrator right is needed. It is the copy Codex's
/// entries name too (homes.md 3.2), kept current by the same function (`ensure_stable_launcher`): a
/// copy of an older core is replaced, and one that a running status line holds open stays for
/// this launch, so a launch never fails for it while a program is there.
fn ensure_hook_launcher(data: &Path, core: &Path) -> io::Result<String> {
    let name = ade_memory::launcher::exe_file_name(HOOK_LAUNCHER);
    ensure_stable_launcher(data, core, &name)?;
    Ok(name)
}

/// What the launch knows. The launcher is made or refreshed only when the first two ways give
/// nothing, so a launch that does not name it does not touch it.
fn gather(platform: &Platform, forwarder: &Path, text: &str, env: &Environment) -> Facts {
    let mut facts = Facts {
        short_path: verified_short_path(forwarder, short_path(forwarder)),
        bare_name: None,
    };
    if status_line(HostOs::Windows, text, &facts) == StatusLine::OwnerKept {
        let data = &platform.paths.dirs().data;
        let bin = data.join("bin");
        // `cli_environment` puts `bin` first; read what the child will really get.
        let first = env
            .get(OsStr::new("PATH"))
            .and_then(|path| std::env::split_paths(path).next());
        facts.bare_name = (first.as_ref() == Some(&bin))
            .then(|| ensure_hook_launcher(data, forwarder).ok())
            .flatten();
    }
    facts
}

impl LaunchPlan {
    /// Settles the status line command of a Claude Code launch on Windows, once the child's
    /// environment is final and before the settings file is written. `env` is that environment.
    /// Elsewhere the quoted string `settings` wrote stays.
    ///
    /// Returns the note the choice adds to the binding. The launch is stored, or prepared for a
    /// handover, before its environment is final, so the caller adds the note there too.
    pub(crate) fn choose_status_line(
        &mut self,
        platform: &Platform,
        env: &Environment,
    ) -> Option<AdapterNote> {
        if host_os() != HostOs::Windows
            || self.generation.binding.client != AccountClient::ClaudeCode
        {
            return None;
        }
        let forwarder = std::env::current_exe().ok()?;
        let text = forwarder.to_str()?;
        let facts = gather(platform, &forwarder, text, env);
        let choice = status_line(HostOs::Windows, text, &facts);
        platform
            .trace
            .emit(&self.spec.tag, None, Stage::Core(choice.stage()));
        self.settle_status_line(choice)
    }

    fn settle_status_line(&mut self, choice: StatusLine) -> Option<AdapterNote> {
        let note = choice.note();
        self.generation.binding.notes.extend(note);
        if let Some(settings) = self.settings.as_mut() {
            apply(settings, choice);
        }
        note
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
