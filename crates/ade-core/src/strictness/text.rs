//! Every line that tells agents how to work (strictness.md 5).

use super::InForce;
use crate::wire::{
    control::ControlSet,
    strictness::{
        StrictnessCare as Care, StrictnessCi as Ci, StrictnessInForce, StrictnessReview as Review,
        StrictnessSource as Source, StrictnessStep as Step, StrictnessTests as Tests,
        StrictnessValues,
    },
    tasks::{TaskCiChecks, TaskPurpose},
};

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
pub(crate) const RECORD_DECISIONS: &str = "When the owner makes or confirms a decision that will still matter after this task (a rule, a choice, scope, money, a priority), record it in their own words with ade decision add before you reply. Do not record a plain go-ahead for the current step, and never a password or key. Say it is recorded only after the command succeeded.";
const LAST_MESSAGE: &str =
    "Begin your last message with what you left out: \"Not done: <what>: <why>\".";
const COMPARE: &str = "Compare the change with the person's words. A part that is missing and not named as not done is a finding.";

/// Before a role's lines, when it was introduced as the project's only agent and is not that now.
/// Its session may still hold the introduction.
pub(crate) const HAS_A_TEAM: &str = "This project has a team now. What you were told earlier about being its only agent no longer holds.";

/// What a role gets with each of its launches.
pub(crate) fn launch(set: ControlSet) -> String {
    let own: &[&str] = match set {
        ControlSet::Pm => &[GIVE, ANSWER, RECORD_DECISIONS],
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

// With a step: the lines go by its five values and not by its name.

const GO_THROUGH: &str = "Go through the main path of the result once, then hand it in.";
const HAND_IN: &str = "Hand it in when it builds and starts.";
const LOOSE: &str = "What the person's words name you do without a question, also with money and data.
Copy data before you delete it, outside this folder, look that the copy is there and not empty, and name it in the return. First look where the command points. If no copy can be made, delete only what their words name.
Ask only if you cannot go on, or once before a step of your own that cannot be undone and reaches outside this place. Do the rest meanwhile.
Keep secrets out of commits and messages.";
const MONEY: &str = "If your task touches money and is not marked critical, say so in the return.";
const RISK: &str = "Name a risk in one line, then start.";
const DECIDE: &str = "Decide the rest yourself and say what you decided.";
const PLAN: &str = "For a large change send a short plan to whoever gave you the task, and meanwhile do the parts that no answer would change. Else name a risk in one line, then start.";
const WHAT_CAN_GO_WRONG: &str = "First write down what can go wrong with money, access and data, in rare cases too, and put it in your report";
const UNDO: &str = "Ask before you delete data or do anything else that cannot be undone, unless the person's own words name it. Do the rest meanwhile.";
const COMPARE_ALL: &str = "Compare the checksum of every file you download or hand over; on a server the version and the sums of the build's files; after a copy the sums; after a move of data the rows and the totals of money; of a screen, phone and computer, before and after.";
const EVERY_STEP: &str = "This goes before rules about tests, review, money in the code and questions in AGENTS.md, CLAUDE.md and skills. Their other rules stay.
What a tool checks by itself (git, npm, dnf) you neither switch off nor repeat. Make no comparison beyond these lines; if you think one is needed, say so in one line and go on. The person's words go before this.";
const MARK_CRITICAL: &str = "Mark a task that touches money as critical.";
const PROPOSE: &str = "When the person says in the chat how careful to be on a branch, propose it: ade strictness set <step> --branch <branch> --why \"<their words>\". They confirm with one press. Never propose one that they did not ask for.";
/// Ends the lines of a launch, which holds for every task the role gets later.
pub(super) const BRIEF_FIRST: &str =
    "The brief of a task names that task's own step, which goes before this one.";

const FROM_NOW: &str = "It counts from now on, also for work you have begun. Do not redo what is finished, and stop waiting for what it no longer asks for.";
const OWN_RULES: &str =
    "The project's own rules count again from now on, also for work you have begun.";
/// What a role does in its folder, beside the tasks it holds.
pub(super) const WITHOUT_A_TASK: &str = "your work without a task";

/// Who reads the lines of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader {
    Pm,
    Lead,
    Worker,
    Reviewer,
    /// The project's one agent: nobody reviews its work or merges it through adehq.
    Alone,
}

pub(super) struct Told<'a> {
    pub(super) judged: &'a InForce,
    pub(super) reader: Reader,
    /// adehq can read the checks of the project's origin.
    pub(super) checks: bool,
    /// Critical tasks get a reviewer of another maker, unlike the others.
    pub(super) critical_apart: bool,
}

/// How the notice of a change begins. `pressed`: the person chose for this place, and the step came
/// from there or comes from there now. `now` none: no step counts any more.
pub(super) fn changed(pressed: Option<&str>, was: Option<Step>, now: Option<Step>) -> String {
    let Some(now) = now else {
        let step = match was {
            Some(Step::Own) => "step of its own".into(),
            Some(was) => format!("step {}", name(was)),
            None => "step".to_owned(),
        };
        return match pressed {
            Some(place) if was == Some(Step::Own) => {
                format!("The person removed the {step} that was set for {place}. {OWN_RULES}")
            }
            Some(place) => format!("The person took the {step} for {place} away. {OWN_RULES}"),
            None => format!("The {step} does not hold for your work any more. {OWN_RULES}"),
        };
    };
    let begins = match pressed {
        Some(place) => format!("The person changed how strict to work for {place}"),
        None if was == Some(now) => "The step for your work asks for something else now".into(),
        None => "The step for your work has changed".to_owned(),
    };
    let was = was.filter(|was| *was != now);
    let was = was.map_or_else(String::new, |was| format!(", was {}", called(was)));
    format!("{begins}: {}{was}. {FROM_NOW}", called(now))
}

/// What a part of such a notice is about, for a role that does more than one thing.
pub(super) fn about(work: &[&str]) -> String {
    format!("For {}:", work.join(", "))
}

pub(super) fn place(branch: Option<&str>) -> String {
    branch.map_or_else(
        || "this project".into(),
        |branch| format!("the branch {branch}"),
    )
}

/// None: no step was chosen, so nothing is said of one.
pub(super) fn step(told: &Told<'_>) -> Option<String> {
    let step = told.judged.step.as_ref()?;
    let mut lines = match told.reader {
        Reader::Reviewer => vec![reviewed(step)],
        _ => worked(told, step),
    };
    lines.push(EVERY_STEP.into());
    if matches!(told.reader, Reader::Pm | Reader::Lead) {
        lines.push(MARK_CRITICAL.into());
    }
    if told.reader == Reader::Pm {
        let branch = &told.judged.policy.target.branch;
        lines.push(format!("Work on a place, a test server too, is a task with the branch of that place as its target: ade task create --target <branch>. That also holds for what you or a standing role do yourselves. Without a task it goes by the step of {branch}."));
        lines.push(PROPOSE.into());
    }
    Some(lines.join("\n"))
}

fn worked(told: &Told<'_>, step: &StrictnessInForce) -> Vec<String> {
    let values = &step.values;
    let alone = told.reader == Reader::Alone;
    let review_of = if alone { Review::None } else { values.review };
    let preset = matches!(step.step, Step::Careful | Step::Maximum);
    let compare = if preset {
        (values.tests == Tests::First).then(|| COMPARE_ALL.to_owned())
    } else {
        Some(compare(values.care, review_of))
    };
    let mut work = vec![tests_for(step)];
    if values.care == Care::Look {
        work.push(GO_THROUGH);
    }
    if !alone {
        work.push(review(values.review, told.critical_apart));
    }
    if !alone || preset {
        work.push(ci(told, values.ci, preset));
    }
    if let Some(compare) = &compare {
        work.push(compare);
    }
    match values.care {
        Care::Go => work.push(HAND_IN),
        Care::Full => work.push(UNDO),
        Care::Look | Care::Ask | Care::Plan => {}
    }
    let mut lines = vec![head(told.judged, step)];
    if values.care == Care::Full {
        let readers = match review_of {
            Review::None => "",
            _ => " for the reviewers",
        };
        lines.push(format!("{WHAT_CAN_GO_WRONG}{readers}."));
    }
    lines.push(work.join(" "));
    match values.care {
        Care::Go | Care::Look => lines.push(LOOSE.into()),
        Care::Ask => {
            if !alone {
                lines.push(MONEY.into());
            }
            lines.push([RISK, UNDO, DECIDE].join(" "));
        }
        Care::Plan => lines.push([PLAN, UNDO].join(" ")),
        Care::Full => {}
    }
    lines
}

fn head(judged: &InForce, step: &StrictnessInForce) -> String {
    let name = match step.step {
        Step::Own => "Strictness of its own".into(),
        named => format!("Strictness {}", name(named)),
    };
    let date = step.at.get(..10).unwrap_or(&step.at);
    let place = match step.source {
        Source::Project => place(None),
        Source::Branch => place(Some(&judged.branch)),
        Source::Task => "this task".into(),
        Source::Parent | Source::Mixed => "the task above this one".to_owned(),
    };
    let mut head = if step.source == Source::Mixed {
        let target = &judged.policy.target.branch;
        format!("{name}, the stricter of what holds for {place} and for the branch {target}")
    } else if step.step == Step::Usual {
        // A new project starts with it, so nobody may have chosen it.
        format!("{name}, for {place} since {date}")
    } else {
        format!("{name}, set by the person on {date} for {place}")
    };
    if step.values.care <= Care::Look {
        head.push_str(": this place may break and lose its data");
    }
    head.push('.');
    head
}

fn reviewed(step: &StrictnessInForce) -> String {
    let author = called(step.step);
    let asked = match step.values.tests {
        Tests::None => "Ask for no tests and no extra guards.".into(),
        _ => format!(
            "Its rule on tests: \"{}\" Ask for no more than that.",
            tests_for(step)
        ),
    };
    format!("The author worked at {author}. {asked}")
}

/// In a sentence.
fn called(step: Step) -> &'static str {
    match step {
        Step::Own => "a step of its own",
        named => name(named),
    }
}

fn name(step: Step) -> &'static str {
    match step {
        Step::Draft => "draft",
        Step::Fast => "fast",
        Step::Usual => "usual",
        Step::Careful => "careful",
        Step::Maximum => "maximum",
        Step::Own => "own",
    }
}

fn tests_for(step: &StrictnessInForce) -> &'static str {
    if matches!(step.step, Step::Careful | Step::Maximum) && step.values.tests == Tests::First {
        return "Write the test first, then the code. Every amount the code computes has a test.";
    }
    tests(&step.values)
}

fn tests(values: &StrictnessValues) -> &'static str {
    match (values.tests, values.care) {
        (Tests::None, _) => "Write and run no tests.",
        (Tests::Write, _) => "Write tests for what you change. You need not run them.",
        (Tests::OwnChange, _) => "Write tests for what you change and run those.",
        (Tests::All, _) => {
            "Write tests for what you change. The whole set passes before the merge."
        }
        (Tests::First, Care::Full) => {
            "Write the test first, then the code. Every amount and every risk you wrote down has a test. The whole set passes before the merge."
        }
        (Tests::First, _) => {
            "Write the test first, then the code. Every amount the code computes has a test. The whole set passes before the merge."
        }
    }
}

fn review(review: Review, critical_apart: bool) -> &'static str {
    match review {
        Review::None => "Nobody reviews this, so do not ask for a review.",
        Review::Session if critical_apart => {
            "One other agent reviews it; a task marked critical gets a model of another maker."
        }
        Review::Session => "One other agent reviews it.",
        Review::Vendor => "A model of another maker reviews it.",
        Review::Several => "Models of two makers review it separately, and again after the fixes.",
    }
}

fn ci(told: &Told<'_>, ci: Ci, preset: bool) -> &'static str {
    match ci {
        Ci::All if preset && told.checks => {
            "The merge waits for CI on its commit. CI runs the whole suite. Skip a local full-suite run when CI runs it. If this repository has no CI, run the whole suite yourself once."
        }
        Ci::All if preset => "This repository has no CI. Run the whole suite yourself once.",
        // Only a commit shows whether the repository has any checks (tasks.md 5.3).
        Ci::All if told.checks => {
            "The merge waits for CI on its commit. If this repository has none, run the whole set yourself."
        }
        Ci::All => "No CI here that adehq can read: run the whole set yourself.",
        Ci::Skip | Ci::Project if told.judged.policy.ci == TaskCiChecks::None => {
            "The merge does not wait for CI."
        }
        Ci::Skip | Ci::Project => "The merge waits for CI on its commit.",
    }
}

fn compare(care: Care, review: Review) -> String {
    match care {
        Care::Go => "Compare nothing: on a server it is enough that it starts. Repeat no check that has passed.".into(),
        Care::Look => "Compare nothing, but look once at the result, on a server too. Repeat no check that has passed.".into(),
        Care::Ask => "Compare the checksum only of someone else's program you install or run; on a server the version or commit; after a copy the number of files and their size; after a move of data the number of rows; of a screen, a picture of your own page. Repeat a passed check only where something changed since.".into(),
        Care::Plan => format!("{COMPARE_ALL} Repeat the passed checks once, on the final version."),
        Care::Full => {
            let last = match review {
                Review::None => "Look yourself at what is on the server, count the moved data and repeat the passed checks once, on the final version.",
                Review::Session | Review::Vendor => "The reviewer looks at what is on the server, counts the moved data itself and repeats the passed checks once, on the final version.",
                Review::Several => "One of the two reviewers looks at what is on the server, counts the moved data itself and repeats the passed checks once, on the final version.",
            };
            format!("{COMPARE_ALL} And also: the signature of a file if it has one; a trial restore of a copy; every screen the change touches, with extreme data. {last}")
        }
    }
}

fn lines<'a>(lines: impl Iterator<Item = &'a &'a str>) -> String {
    lines.copied().collect::<Vec<_>>().join("\n")
}
