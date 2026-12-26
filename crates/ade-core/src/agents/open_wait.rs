//! The wait that a team's role in the terminal of Claude Code, Qwen Code or Antigravity keeps open,
//! so that it hears its messages (docs/contracts/tasks.md 2.3 and 3.3).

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

/// What the core has to know of a client that begins a turn by itself when a background command of
/// the agent ends.
pub(crate) struct Wakes {
    /// It reports the begin of that turn like any other, so the begin tells the turns apart. One
    /// that does not gives each turn an id.
    pub(crate) reports_begin: bool,
    /// An answer to its `Stop` would silence every `Stop` hook of the person's own in that turn. So
    /// ADE answers none, and what begins a turn says that the role needs a wait.
    pub(crate) in_texts: bool,
    /// The agent gets `<` and `>` in the words of a hook as they are.
    keeps_brackets: bool,
}

/// `None`: nothing is known that would wake an agent there, so its roles keep no wait open.
pub(crate) fn wakes(client: AccountClient) -> Option<Wakes> {
    match client {
        AccountClient::ClaudeCode => Some(Wakes {
            reports_begin: true,
            in_texts: false,
            keeps_brackets: true,
        }),
        AccountClient::QwenCode => Some(Wakes {
            reports_begin: false,
            in_texts: false,
            keeps_brackets: false,
        }),
        AccountClient::Antigravity => Some(Wakes {
            reports_begin: true,
            in_texts: true,
            keeps_brackets: true,
        }),
        _ => None,
    }
}

/// The end of such a role's first message.
const LINES: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";

/// What the hook answers at a `Stop` without an open wait and without mail.
pub(crate) const REQUEST: &str = "You have no open wait, so you will not hear your messages. Start it now in the background: ade event wait";

/// The last line of what the wait brings with this many letters, for a client with `in_texts`.
pub(crate) fn again(letters: usize) -> String {
    let letters = match letters {
        1 => "This letter",
        _ => "These letters",
    };
    format!(
        "{letters} ended your wait. Before you end this turn, start it again in the background: ade event wait"
    )
}

/// What such a client is told with the begin of a turn without an open wait.
pub(crate) const BEGIN: &str = "You have no open wait, so you will not hear your messages. Before you end this turn, start it in the background: ade event wait";

/// The request with this many unread messages.
pub(crate) fn request(unread: u64, wakes: &Wakes) -> String {
    if unread == 0 {
        return REQUEST.into();
    }
    let mut read = read_mail(unread);
    if !wakes.keeps_brackets {
        read = read.replace("<id>", "ID");
    }
    format!("{read} Then start your wait in the background: ade event wait")
}

/// What an agent with this many unread messages is told: that they are there and how to read them,
/// and nothing of what they say.
pub(crate) fn read_mail(unread: u64) -> String {
    let read = match unread {
        1 => "You have 1 unread message. Read it: ade mail inbox. Confirm it".into(),
        _ => format!("You have {unread} unread messages. Read them: ade mail inbox. Confirm each"),
    };
    format!("{read}: ade mail ack <id>.")
}

/// The sets whose roles others in the team write to. The set `agent` is the single agent of a
/// project, which has no team.
pub(crate) fn hears_mail(set: ControlSet) -> bool {
    matches!(
        set,
        ControlSet::Pm
            | ControlSet::Lead
            | ControlSet::Worker
            | ControlSet::Reviewer
            | ControlSet::Duty
    )
}

/// Whether the role keeps a wait open. A dialogue is woken by the core instead (tasks.md 3.3).
pub(crate) fn keeps(role: &AdapterRole, managed: bool) -> bool {
    !managed
        && wakes(role.client).is_some()
        && role
            .control
            .as_ref()
            .is_some_and(|control| hears_mail(control.set))
}

/// The first message of such a role, with the lines at its end.
pub(crate) fn first_message(prompt: &str) -> String {
    let separator = if prompt.ends_with('\n') { "" } else { "\n" };
    format!("{prompt}{separator}{LINES}")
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
        .any(|command| !has_word(command, &["--task", "--no-mail"]))
}

/// Whether ADE's own wait in this command is for the role's mail alone. The agent then only
/// listens; a wait for a task or for checks is work of its own (tasks.md 2.4).
pub(super) fn listens(command: &str) -> bool {
    !has_word(command, &["--task", "--no-mail", "--ci"])
}

fn has_word(command: &str, words: &[&str]) -> bool {
    command
        .split_ascii_whitespace()
        .any(|word| words.contains(&word))
}
