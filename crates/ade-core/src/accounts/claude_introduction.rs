//! A client that is only introduced, so that `claude auth status` is never the first run of its build
//! in a folder (accounts.md 1.5, rule 11).
//!
//! There the status would renew a sign-in that has run out, end after 8.5 s and lose it. A client that
//! is introduced and kept saves the renewal, and the status beside it asks for none.

use std::{path::Path, time::Instant};

use ade_platform::LaunchSpec;
use serde_json::Value;

use super::{
    claude_usage, detection,
    launch::apply_environment,
    whole_run::{self, After, Input, Run, Turn},
};
use crate::{
    store::AccountRecord,
    supervisor::Service,
    wire::accounts::{AccountClient, AccountSignIn},
};

/// It asks for no turn, and the client answers it from what it has.
const REQUEST: &[u8] = concat!(
    r#"{"type":"control_request","request_id":"ade-introduction","request":{"subtype":"initialize"}}"#,
    "\n"
)
.as_bytes();

/// Whether the client has answered, whatever it said.
fn answered(output: &[u8]) -> bool {
    let whole = output.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    output[..whole]
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .any(|event| event["type"] == "control_response")
}

impl Service {
    /// The sign-in that `claude auth status` reports for the home of `row`, in `cwd` or in the home
    /// itself, asked beside a client that is only introduced. Nothing is stored. No client is ever cut
    /// off, since it can be renewing the sign-in. `None`: one of the two gave no answer in time, or the
    /// introduced one left before the other had answered. Then nothing is asked without it.
    pub(super) fn claude_status(
        &self,
        row: &AccountRecord,
        show_who: bool,
        cwd: Option<&Path>,
        turn: Turn,
    ) -> Option<AccountSignIn> {
        let turn = if turn.beside() {
            turn
        } else {
            match self.introduce_claude(row, turn) {
                // There is no client to ask, and the status says so.
                Err(turn) => turn,
                Ok(introduced) => introduced?,
            }
        };
        self.claude_status_now(row, show_who, cwd, turn)
    }

    /// The turn beside the introduced client. `Err`: there is none that could start.
    fn introduce_claude(&self, row: &AccountRecord, turn: Turn) -> Result<Option<Turn>, Turn> {
        let Some(spec) = self.claude_introduction(row) else {
            return Err(turn);
        };
        let run = whole_run::run(
            &self.platform,
            &spec,
            Some(Input {
                frame: REQUEST,
                look: Box::new(|output, _| answered(output).then_some(After::CanRenew(None))),
                introduces: true,
                follow: None,
            }),
            claude_usage::OUTPUT_BYTES,
            turn,
            Instant::now() + self.accounts.vendor_timeout,
            |_| {},
        );
        Ok(match run {
            Run::Held(..) => self.claude_turn(row).filter(Turn::beside),
            Run::Ended(..) => {
                self.trace("account.claude_introduction_ended");
                None
            }
            Run::GoesOn => None,
        })
    }

    /// The client, with none of the settings and commands of a person or a project.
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
            args: claude_usage::SAFE_ARGS.map(Into::into).to_vec(),
            cwd,
            env,
            tag: format!("account.claude_introduction:{}", uuid::Uuid::now_v7()),
            sandbox: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::answered;

    #[test]
    fn a_client_has_answered_with_a_whole_line_of_its_own() {
        let answer = br#"{"type":"control_response","response":{"subtype":"success"}}"#;
        assert!(!answered(b""));
        assert!(!answered(answer), "half a line");
        assert!(!answered(b"{\"type\":\"system\"}\nanother shape\n"));
        let mut said = b"{\"type\":\"system\"}\n".to_vec();
        said.extend(answer);
        said.push(b'\n');
        assert!(answered(&said));
    }
}
