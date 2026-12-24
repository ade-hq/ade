//! Every line that tells agents how to work (strictness.md 5).

use crate::wire::{control::ControlSet, tasks::TaskPurpose};

// At every step and without one: an order is lost on its way from role to role in every project.

const ALL: &str = "Do all that was asked, in its wider reading, and add no limits of your own. Object in one line, once, and go on. What the person has said yes to is not asked again.
If your client or your model refuses a step, write that to whoever gave you the work at once, and go on with the rest.";

const NARROWER: &str =
    "Where the task is narrower than these words, follow the words for your part and say so.";
const LEFT_OUT: &str = "What you leave out goes into the return: --not-done \"<what>: <why>\" for each thing, else --all-done.";
/// How a brief ends its line with the ready return.
pub(crate) const RETURN: &str =
    "--all-done, or --not-done \"<what>: <why>\" for each thing left out";
/// Before each thing that was left out, wherever it is shown to an agent.
pub(crate) const NOT_DONE: &str = "Not done: ";

const GIVE: &str = "Give a task the person's exact words (--words) and add no condition to them. A new yes goes there too, at once.";
const ANSWER: &str = "Begin your answer to the person with what was not done, word for word as ade task show prints it: \"Not done: <what>: <why>\". What you left out of an order yourself stands there too.";
const LAST_MESSAGE: &str =
    "Begin your last message with what you left out: \"Not done: <what>: <why>\".";
const COMPARE: &str = "Compare the change with the person's words. A part that is missing and not named as not done is a finding.";

/// Before a role's lines, when it was introduced as the project's only agent and is not that now.
/// Its session may still hold the introduction.
pub(crate) const HAS_A_TEAM: &str = "This project has a team now. What you were told earlier about being its only agent no longer holds.";

/// What a role gets with each of its launches.
pub(crate) fn launch(set: ControlSet) -> String {
    let own: &[&str] = match set {
        ControlSet::Pm => &[GIVE, ANSWER],
        ControlSet::Lead => &[GIVE],
        ControlSet::Agent => &[LAST_MESSAGE],
        ControlSet::Duty | ControlSet::Worker | ControlSet::Reviewer => &[],
    };
    lines([ALL].iter().chain(own))
}

/// What stands in the brief of a task, below the person's words and the note.
pub(crate) fn brief(purpose: TaskPurpose, words: bool) -> String {
    let own: &[&str] = match purpose {
        TaskPurpose::Review if words => &[COMPARE],
        TaskPurpose::Review => &[],
        TaskPurpose::Work => &[LEFT_OUT],
        TaskPurpose::Lead | TaskPurpose::Plan => &[LEFT_OUT, GIVE],
    };
    lines([ALL].iter().chain(own))
}

/// The person's own words in a brief. `above`: some were said of a task above this one. `rest`:
/// how many of them stand only in the task, and after which entry they are left out.
pub(crate) fn words(key: &str, entries: &[&str], above: bool, rest: usize) -> String {
    let whole = if above {
        ", for the whole order this task is a part of"
    } else {
        ""
    };
    let mut text = format!("The person's own words{whole}:");
    for (i, entry) in entries.iter().enumerate() {
        text.push_str(if i == 0 { " \"" } else { "\n\"" });
        text.push_str(entry);
        text.push('"');
        if i == 0 && rest > 0 {
            text.push_str(&format!(
                "\n({rest} more, said after these: ade task show {key})"
            ));
        }
    }
    format!("{text}\n{NARROWER}")
}

fn lines<'a>(lines: impl Iterator<Item = &'a &'a str>) -> String {
    lines.copied().collect::<Vec<_>>().join("\n")
}
