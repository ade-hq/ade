//! A client that is only introduced, so that `claude auth status` is never the first run of its build
//! in a folder (accounts.md 1.5, rule 11).
//!
//! There the status would renew a sign-in that has run out, end after 8.5 s and lose it. A client that
//! is introduced and kept saves the renewal, and the status beside it asks for none.
//!
//! That client is the server of Claude Code's own tools. It is no session: it runs no hook of an
//! organisation, a person or a project, opens no server of theirs and asks for no turn. The core holds
//! its input and never calls a tool.

use std::{path::Path, time::Instant};

use ade_platform::LaunchSpec;
use serde_json::Value;

use super::{
    claude_key::{self, Settings},
    claude_usage, detection,
    launch::apply_environment,
    whole_run::{self, After, Input, Run, Turn},
};
use crate::{
    store::AccountRecord,
    supervisor::{Service, now, timestamp},
    wire::accounts::{
        AccountClient, AccountSignIn, CheckedSettings, SettingsReason, SignInSource, SignInState,
    },
};

const ARGS: [&str; 2] = ["mcp", "serve"];

/// The first line of the Model Context Protocol.
const REQUEST: &[u8] = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","#,
    r#""capabilities":{},"clientInfo":{"name":"ade","version":"1"}}}"#,
    "\n"
)
.as_bytes();

/// Whether the client has answered, whatever it said.
fn answered(output: &[u8]) -> bool {
    let whole = output.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    output[..whole]
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .any(|answer| answer["jsonrpc"] == "2.0" && answer["id"] == 1)
}

impl Service {
    /// The settings file because of which a check of `row` that ended with `checked` has asked nobody.
    pub(super) fn settings_in_the_way(
        &self,
        row: &AccountRecord,
        checked: &AccountSignIn,
    ) -> Option<CheckedSettings> {
        if row.account.client != AccountClient::ClaudeCode {
            return None;
        }
        let env = self.platform.shells.base_environment(false).ok()?.env;
        let (file, reason) = match claude_key::settings(row.canonical.as_path(), None, &env) {
            Settings::Key(method, file) if checked.method.as_deref() == Some(method) => {
                let reason = if method == claude_key::COMMAND {
                    SettingsReason::NamesKeyCommand
                } else {
                    SettingsReason::NamesKey
                };
                (file, reason)
            }
            Settings::Unreadable(file) if checked.checked_at == row.account.sign_in.checked_at => {
                (file, SettingsReason::Unreadable)
            }
            _ => return None,
        };
        Some(CheckedSettings {
            path: file.to_string_lossy().into_owned(),
            reason,
        })
    }

    /// What the settings alone say of the sign-in, without any client: a key, or that nobody knows.
    /// `None`: they are all readable and name no key, so a client can be asked.
    pub(super) fn told_by_settings(
        &self,
        row: &AccountRecord,
        cwd: Option<&Path>,
    ) -> Option<Option<AccountSignIn>> {
        let Ok(base) = self.platform.shells.base_environment(false) else {
            return Some(None);
        };
        match claude_key::settings(row.canonical.as_path(), cwd, &base.env) {
            Settings::Key(method, _) => Some(Some(by_key(method))),
            Settings::Unreadable(_) => {
                self.trace("account.claude_settings_unreadable");
                Some(None)
            }
            Settings::NoKey => None,
        }
    }

    /// The sign-in that `claude auth status` reports for the home of `row`, in `cwd` or in the home
    /// itself, asked beside a client that is only introduced. Nothing is stored. No client is ever cut
    /// off, since it can be renewing the sign-in. `None`: one of the two gave no answer in time, or the
    /// introduced one could not start or left before the other had answered. Then nothing is asked
    /// without it. Both share one bound, so an account keeps a start waiting no longer than a single
    /// question would.
    ///
    /// Settings that name a key answer without any client. Beside settings that are there and cannot be
    /// read none is started either, since it could run a command that they name.
    pub(super) fn claude_status(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
    ) -> Option<AccountSignIn> {
        if let Some(told) = self.told_by_settings(row, cwd) {
            return told;
        }
        self.claude_status_in_turn(row, show_who, cwd, turn, None)
    }

    /// Ask only who pays, within the caller's press. Unverifiable settings are a refusal,
    /// while a client whose status does not answer leaves the payer unanswered.
    pub(super) fn claude_status_for_press(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        until: Instant,
    ) -> Result<Option<AccountSignIn>, ()> {
        let until = until.min(Instant::now() + self.accounts.vendor_timeout);
        if Instant::now() >= until {
            return Ok(None);
        }
        let Some(turn) = self.accounts.folders.enter(row.canonical.as_path(), until) else {
            return Ok(None);
        };
        if self.told_by_settings(row, Some(cwd)).is_some() {
            return Err(());
        }
        Ok(self.claude_status_in_turn(row, false, Some(cwd), turn, Some(until)))
    }

    fn claude_status_in_turn(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
        press_deadline: Option<Instant>,
    ) -> Option<AccountSignIn> {
        if press_deadline.is_some_and(|until| Instant::now() >= until) {
            return None;
        }
        let until = press_deadline.unwrap_or_else(|| Instant::now() + self.accounts.vendor_timeout);
        let turn = if turn.beside() {
            turn
        } else {
            match self.introduce_claude(row, turn, until, press_deadline) {
                // There is no client to ask, and the status says so.
                Err(turn) => turn,
                Ok(introduced) => introduced?,
            }
        };
        if press_deadline.is_some_and(|until| Instant::now() >= until) {
            return None;
        }
        self.claude_status_until(row, show_who, cwd, turn, until)
    }

    /// The turn beside the introduced client. `Err`: Claude Code is not installed. Whatever else keeps
    /// it from being introduced gives no answer, since the status could then lose the sign-in.
    fn introduce_claude(
        &self,
        row: &AccountRecord,
        turn: Turn,
        until: Instant,
        press_deadline: Option<Instant>,
    ) -> Result<Option<Turn>, Turn> {
        let Some(spec) = self.claude_introduction(row) else {
            if self.claude_missing() {
                return Err(turn);
            }
            self.trace("account.claude_introduction_impossible");
            return Ok(None);
        };
        let run = whole_run::run(
            &self.platform,
            &spec,
            Some(Input {
                frame: REQUEST,
                sent: None,
                look: Box::new(|output, _| answered(output).then_some(After::CanRenew(None))),
                introduces: true,
                follow: None,
            }),
            claude_usage::OUTPUT_BYTES,
            turn,
            until,
            |_| {},
        );
        Ok(match run {
            Run::Held(..) => match press_deadline {
                Some(until) => self.accounts.folders.enter(row.canonical.as_path(), until),
                None => self.claude_turn(row),
            }
            .filter(Turn::beside),
            Run::Ended(..) => {
                self.trace("account.claude_introduction_ended");
                None
            }
            Run::GoesOn => None,
        })
    }

    /// The client, in no folder of a project.
    fn claude_introduction(&self, row: &AccountRecord) -> Option<LaunchSpec> {
        self.check_account_home(row).ok()?;
        let mut env = self.platform.shells.base_environment(false).ok()?.env;
        let program = detection::program(&self.platform, AccountClient::ClaudeCode, &env)?;
        claude_usage::quiet(&mut env);
        apply_environment(&mut env, row);
        let cwd = self.platform.paths.empty_dir().ok()?;
        self.check_account_home(row).ok()?;
        Some(LaunchSpec {
            program,
            args: ARGS.map(Into::into).to_vec(),
            cwd,
            env,
            tag: format!("account.claude_introduction:{}", uuid::Uuid::now_v7()),
            sandbox: None,
        })
    }
}

/// As the status names it.
fn by_key(method: &str) -> AccountSignIn {
    AccountSignIn {
        state: SignInState::SignedIn,
        source: SignInSource::VendorStatus,
        method: Some(method.into()),
        identity: None,
        plan: None,
        expires_at: None,
        checked_at: Some(timestamp(now())),
    }
}

#[cfg(test)]
mod tests {
    use super::answered;

    #[test]
    fn a_client_has_answered_with_a_whole_line_of_its_own() {
        let answer = br#"{"result":{"capabilities":{}},"jsonrpc":"2.0","id":1}"#;
        assert!(!answered(b""));
        assert!(!answered(answer), "half a line");
        let notice = b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\"}\n";
        assert!(!answered(notice));
        assert!(!answered(b"another shape\n"));
        let mut said = notice.to_vec();
        said.extend(answer);
        said.push(b'\n');
        assert!(answered(&said));
    }
}
