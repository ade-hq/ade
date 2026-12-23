//! The wait that a lead or PM in Claude Code's terminal keeps open, so that it hears its messages
//! (docs/contracts/tasks.md 2.3 and 3.3).

use serde_json::Value;

use super::turn_end::only_event_wait;
use crate::{
    notifications::Language,
    wire::{
        JsonObject,
        agents::{AccountClient, AdapterRole},
        control::ControlSet,
    },
};

/// The end of such a role's first message.
const LINES: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought.\nStart it again before you end your turn.";

/// What the hook answers at a `Stop` without an open wait.
pub(crate) const REQUEST: &str = "You have no open wait, so you will not hear your messages. Start it now in the background: ade event wait";

/// The sets whose roles others write to at any time.
pub(crate) fn standing_set(set: ControlSet) -> bool {
    matches!(set, ControlSet::Pm | ControlSet::Lead)
}

/// Whether the role keeps a wait open. A dialogue is woken by the core instead (tasks.md 3.3).
pub(crate) fn keeps(role: &AdapterRole, managed: bool) -> bool {
    !managed
        && role.client == AccountClient::ClaudeCode
        && role
            .control
            .as_ref()
            .is_some_and(|control| standing_set(control.set))
}

/// The first message of such a role, with the lines at its end.
pub(crate) fn first_message(prompt: &str) -> String {
    format!("{}\n{LINES}", prompt.trim_end_matches('\n'))
}

/// The same for the line that sends a role on after a restart, in the line's own language.
pub(crate) fn addition(language: Language) -> &'static str {
    match language {
        Language::Russian => {
            "В любом случае держи открытым одно ожидание: запусти в фоне ade event wait, именно эту команду. Когда оно закончится, прочитай, что пришло, и запусти его снова до конца хода."
        }
        Language::English => {
            "In any case keep one wait open: run ade event wait in the background, exactly this command. When it ends, read what it brought, and start it again before you end your turn."
        }
    }
}

/// The command of a background task when it is ADE's own wait and still runs.
pub(super) fn own_wait(task: &Value) -> Option<&str> {
    task["command"].as_str().filter(|command| {
        task["type"] == "shell" && task["status"] == "running" && only_event_wait(command)
    })
}

/// Whether a `Stop` names a wait that takes the role's mail. One with `--task` or `--no-mail`
/// leaves the mailbox alone (tasks.md 4.2), so the role would not hear its messages.
pub(crate) fn named(stop: &JsonObject) -> bool {
    stop.get("background_tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(own_wait)
        .any(|command| {
            !command
                .split_ascii_whitespace()
                .any(|word| matches!(word, "--task" | "--no-mail"))
        })
}
