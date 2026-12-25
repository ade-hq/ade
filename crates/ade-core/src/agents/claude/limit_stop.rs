//! What proves that Claude Code stands at a usage limit (docs/contracts/accounts.md 5.2). It sends
//! no `idle_prompt` there, neither beside its open menu nor while it waits for the reset, so its own
//! stop and the status line after it have to show it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Generation;
use crate::wire::JsonObject;

/// A person who has just seen the stop can still press a key.
const QUIET_MS: i64 = if cfg!(test) { 1_000 } else { 10_000 };

/// The last `StopFailure` at a limit. Any later hook but a mere notice ends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LimitStop {
    pub(crate) at: i64,
    /// The turn that failed. The status line of another turn does not prove this stop.
    prompt: String,
    /// Since when the status line shows a used-up window whose reset lies ahead.
    read_at: Option<i64>,
    /// A line of another turn came after that: the person closed the client's menu.
    menu_closed: bool,
}

impl LimitStop {
    /// A stop that does not name its turn proves nothing.
    pub(super) fn of(report: &JsonObject, at: i64) -> Option<Self> {
        let prompt = report.get("prompt_id").and_then(Value::as_str)?;
        Some(Self {
            at,
            prompt: prompt.to_owned(),
            read_at: None,
            menu_closed: false,
        })
    }

    pub(super) fn status_line(&mut self, prompt: Option<&str>, used_up: bool, at: i64) {
        let own = prompt == Some(self.prompt.as_str());
        if !used_up {
            self.read_at = None;
        } else if own {
            self.read_at.get_or_insert(at);
        }
        self.menu_closed |= !own && self.read_at.is_some();
    }
}

impl Generation {
    /// Whether the session has stood at its limit long enough to be moved; `None` without the
    /// proof that it stands there at all.
    pub fn stood_at_limit(&self, last_write: Option<i64>, at: i64) -> Option<bool> {
        let read_at = self.limit_stop.as_ref()?.read_at?;
        let since = last_write.map_or(read_at, |input| input.max(read_at));
        Some(at.saturating_sub(since) >= QUIET_MS).filter(|_| false)
    }

    /// Whether the person has chosen at this stop what becomes of the session. `typed` is their
    /// last key press: a cancelled wait for the reset is reported by nothing else.
    pub fn person_chose_at_limit(&self, typed: Option<i64>) -> bool {
        self.limit_stop
            .as_ref()
            .is_some_and(|stop| stop.menu_closed || typed.is_some_and(|typed| typed >= stop.at))
    }
}
