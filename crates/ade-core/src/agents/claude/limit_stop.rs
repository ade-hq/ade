//! What proves that Claude Code stands at a usage limit (docs/contracts/accounts.md 5.2). It sends
//! no `idle_prompt` there, neither beside its open menu nor while it waits for the reset, so its own
//! stop and the status line after it have to show it. In adehq's dialogue it draws no status line:
//! there its stream names the used-up window.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Generation;
use crate::wire::{
    JsonObject,
    agents::{AdapterReportSource, AdapterState, ReportArgs},
};

/// A person who has just seen the stop can still press a key.
const QUIET_MS: i64 = if cfg!(test) { 1_000 } else { 10_000 };

/// A turn of the dialogue that the client gave up at a used-up window, by its own stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LimitRefusal {
    pub(crate) resets_at: i64,
    /// When the turn ended.
    pub(crate) at: i64,
}

/// When the window that this `rate_limit_info` calls used up resets, in milliseconds. The outer
/// `status` is `rejected` for every refusal with the status 429, so only the window's own entry
/// proves it. A limit of one model has no such entry, and with extra usage the turn goes on.
pub(crate) fn used_up_until(info: &Value) -> Option<i64> {
    const WINDOWS: [&str; 2] = ["five_hour", "seven_day"];
    let reset = |name: &str| {
        let window = &info["unifiedWindows"][name];
        (window["status"] == "rejected")
            .then(|| window["resetsAt"].as_i64()?.checked_mul(1000))
            .flatten()
    };
    let claim = info["rateLimitType"]
        .as_str()
        .filter(|claim| WINDOWS.contains(claim))?;
    if info["status"] != "rejected" || info["isUsingOverage"] == true {
        return None;
    }
    reset(claim)?;
    WINDOWS.into_iter().filter_map(reset).max()
}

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

/// The turn that a prompt began while the limit stood.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TurnAfterLimit {
    prompt: Option<String>,
}

impl TurnAfterLimit {
    /// Claude Code names the prompt in every hook of a turn since 2.1.196, and adehq hooks no older
    /// one (`MIN_VERSION`). A report that was too long for the forwarder comes as its name alone. It
    /// can be of the turn before or of a subagent, so it says nothing of this turn.
    fn is_named(&self, prompt: Option<&str>) -> bool {
        prompt.is_some() && self.prompt.as_deref() == prompt
    }
}

/// The most recent own Claude turn that could replace a full account reading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VendorQuotaTurn {
    prompt: String,
    began_at: i64,
    finished: bool,
    pending: Option<VendorQuotaSample>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VendorQuotaSample {
    pub(crate) rates: JsonObject,
    pub(crate) at: i64,
}

impl Generation {
    /// Only a named prompt and its successful Stop can corroborate a line of this turn.
    pub(crate) fn observe_vendor_turn(
        &mut self,
        report: &ReportArgs,
        previous: &Self,
        at: i64,
    ) -> Option<(VendorQuotaSample, i64)> {
        if self.binding.session.id != previous.binding.session.id {
            self.vendor_quota_turn = None;
        }
        let prompt = report.payload.get("prompt_id").and_then(Value::as_str);
        let own = report.payload.get("agent_id").is_none_or(Value::is_null);
        if report.source == AdapterReportSource::ClaudeHook {
            match report.event.as_deref() {
                Some("UserPromptSubmit") if own => {
                    let joins = crate::agents::client_began(report)
                        && matches!(
                            previous.binding.state,
                            AdapterState::Running | AdapterState::WaitingApproval
                        );
                    if !joins {
                        self.vendor_quota_turn = prompt.map(|prompt| VendorQuotaTurn {
                            prompt: prompt.to_owned(),
                            began_at: at,
                            finished: false,
                            pending: None,
                        });
                    }
                }
                Some("StopFailure" | "Interrupt") if own => {
                    if self
                        .vendor_quota_turn
                        .as_ref()
                        .is_some_and(|turn| prompt.is_none_or(|prompt| prompt == turn.prompt))
                    {
                        self.vendor_quota_turn = None;
                    }
                    if self.binding.state == AdapterState::AtLimit {
                        self.vendor_quota_confirmed_at = None;
                    }
                }
                Some("Stop") if own => {
                    let turn = self.vendor_quota_turn.as_mut()?;
                    if prompt == Some(turn.prompt.as_str()) {
                        turn.finished = true;
                        return turn.pending.take().map(|sample| (sample, turn.began_at));
                    }
                }
                _ => {}
            }
        } else if report.source == AdapterReportSource::ClaudeStatusline && own {
            let turn = self.vendor_quota_turn.as_mut()?;
            if prompt == Some(turn.prompt.as_str()) {
                let rates = report.payload.get("rate_limits")?.as_object()?;
                let sample = VendorQuotaSample {
                    rates: rates.clone(),
                    at,
                };
                if turn.finished {
                    return Some((sample, turn.began_at));
                }
                turn.pending = Some(sample);
            }
        }
        None
    }

    /// The limit of the session is over once the model has answered a turn that began after it. The
    /// prompt alone proves nothing, since it can meet the same limit again. Work that the turn cut by
    /// the limit left behind can still report a tool, and its `Stop` can come late, before the next
    /// prompt or after it. So an answer counts only for the turn that this prompt began, and only from
    /// the session's own agent: the client names the prompt it is processing, which may be the new one
    /// for a tool of an agent that the old turn started. A prompt that was lost or came without its id,
    /// an answer that did, or a turn that opens with a long subagent so keeps the limit for longer,
    /// which is the lesser harm: the other way an agent at its limit would be brought back.
    pub(super) fn answered_after_limit(&mut self, report: &ReportArgs, at: i64) {
        use AdapterState::{Running, WaitingApproval};
        let said = |name: &str| report.payload.get(name).and_then(Value::as_str);
        let prompt = said("prompt_id");
        let event = report.event.as_deref();
        if event == Some("UserPromptSubmit") {
            // A notice that joins a running turn begins none.
            let joins = crate::agents::client_began(report)
                && matches!(self.binding.state, Running | WaitingApproval);
            if self.binding.limit.is_some() && !joins {
                let prompt = prompt.map(str::to_owned);
                self.turn_after_limit = Some(TurnAfterLimit { prompt });
            }
            return;
        }
        if !(self.turn_after_limit.as_ref()).is_some_and(|turn| turn.is_named(prompt)) {
            return;
        }
        match event {
            Some("StopFailure" | "Interrupt") => self.turn_after_limit = None,
            Some("PostToolUse" | "PermissionRequest" | "Stop") if said("agent_id").is_none() => {
                self.turn_after_limit = None;
                self.over_before = self.limit_reset(at);
                self.binding.limit = None;
            }
            _ => {}
        }
    }

    /// The dialogue's stream and the hooks come by two ways, so either can be here first.
    pub(crate) fn refused_at_limit(&mut self, refusal: LimitRefusal, at: i64) {
        // A turn that has begun since says for itself how it ends.
        if self
            .last_prompt_submit
            .is_some_and(|submit| submit <= refusal.at)
        {
            self.limit_refusal = Some(refusal);
            self.proves_refusal(at);
        }
    }

    pub(super) fn proves_refusal(&mut self, at: i64) {
        let resets_at = (self.limit_refusal.as_ref())
            .map(|refusal| refusal.resets_at)
            .filter(|reset| *reset > at);
        if let (Some(stop), Some(resets_at)) = (&mut self.limit_stop, resets_at) {
            stop.read_at.get_or_insert(at);
            self.at_usage_limit(resets_at, at);
        }
    }

    /// Whether the session has stood at its limit long enough to be moved; `None` without the
    /// proof that it stands there at all.
    pub fn stood_at_limit(&self, last_write: Option<i64>, at: i64) -> Option<bool> {
        let read_at = self.limit_stop.as_ref()?.read_at?;
        let since = last_write.map_or(read_at, |input| input.max(read_at));
        Some(at.saturating_sub(since) >= QUIET_MS)
    }

    /// Whether the person has chosen at this stop what becomes of the session. `typed` is their
    /// last key press: a cancelled wait for the reset is reported by nothing else.
    pub fn person_chose_at_limit(&self, typed: Option<i64>) -> bool {
        self.limit_stop
            .as_ref()
            .is_some_and(|stop| stop.menu_closed || typed.is_some_and(|typed| typed >= stop.at))
    }
}
