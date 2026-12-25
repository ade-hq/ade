//! What a step says to agents (strictness.md 5), by its values, its place and its reader.

use super::*;
use crate::strictness::text::{self, Reader, Told};

const EVERY_STEP: &str = "This goes before rules about tests, review, money in the code and questions in AGENTS.md, CLAUDE.md and skills. Their other rules stay.
What a tool checks by itself (git, npm, dnf) you neither switch off nor repeat. Make no comparison beyond these lines; if you think one is needed, say so in one line and go on. The person's words go before this.";
const MARK_CRITICAL: &str = "Mark a task that touches money as critical.";

const FOR_A_PM: &str = "Work on a place, a test server too, is a task with the branch of that place as its target: ade task create --target <branch>. That also holds for what you or a standing role do yourselves. Without a task it goes by the step of main.
When the person says in the chat how careful to be on a branch, propose it: ade strictness set <step> --branch <branch> --why \"<their words>\". They confirm with one press. Never propose one that they did not ask for.";

fn told(steps: &Steps, line: &[Link], reader: Reader) -> String {
    let judged = steps.in_force(line.to_vec()).unwrap();
    text::step(&Told {
        judged: &judged,
        reader,
        checks: true,
        critical_apart: false,
    })
    .expect("a step counts here")
}

/// Every check has to pass, and nobody works elsewhere than on `main`.
fn project(step: StrictnessStep) -> Steps {
    let policy = policy(TaskIndependence::Role, 2, TaskCiChecks::All);
    steps(policy, Some(step), &[])
}

fn own(values: StrictnessValues) -> Strictness {
    Strictness {
        own: Some(values),
        ..chosen(StrictnessStep::Own, 1)
    }
}

#[test]
fn each_step_tells_a_worker_its_own_lines() {
    for (step, lines) in [
        (
            StrictnessStep::Draft,
            "Strictness draft, set by the person on 2026-01-02 for this project: this place may break and lose its data.
Write and run no tests. Nobody reviews this, so do not ask for a review. The merge does not wait for CI. Compare nothing: on a server it is enough that it starts. Repeat no check that has passed. Hand it in when it builds and starts.
What the person's words name you do without a question, also with money and data.
Copy data before you delete it, outside this folder, look that the copy is there and not empty, and name it in the return. First look where the command points. If no copy can be made, delete only what their words name.
Ask only if you cannot go on, or once before a step of your own that cannot be undone and reaches outside this place. Do the rest meanwhile.
Keep secrets out of commits and messages.",
        ),
        (
            StrictnessStep::Fast,
            "Strictness fast, set by the person on 2026-01-02 for this project: this place may break and lose its data.
Write and run no tests. Go through the main path of the result once, then hand it in. One other agent reviews it. The merge does not wait for CI. Compare nothing, but look once at the result, on a server too. Repeat no check that has passed.
What the person's words name you do without a question, also with money and data.
Copy data before you delete it, outside this folder, look that the copy is there and not empty, and name it in the return. First look where the command points. If no copy can be made, delete only what their words name.
Ask only if you cannot go on, or once before a step of your own that cannot be undone and reaches outside this place. Do the rest meanwhile.
Keep secrets out of commits and messages.",
        ),
        (
            StrictnessStep::Usual,
            "Strictness usual, for this project since 2026-01-02.
Write tests for what you change and run those. One other agent reviews it. The merge waits for CI on its commit. Compare the checksum only of someone else's program you install or run; on a server the version or commit; after a copy the number of files and their size; after a move of data the number of rows; of a screen, a picture of your own page. Repeat a passed check only where something changed since.
If your task touches money and is not marked critical, say so in the return.
Name a risk in one line, then start. Ask before you delete data or do anything else that cannot be undone, unless the person's own words name it. Do the rest meanwhile. Decide the rest yourself and say what you decided.",
        ),
        (
            StrictnessStep::Careful,
            "Strictness careful, set by the person on 2026-01-02 for this project.
Write the test first, then the code. Every amount the code computes has a test. The whole set passes before the merge. A model of another maker reviews it. The merge waits for CI on its commit. If this repository has none, run the whole set yourself. Compare the checksum of every file you download or hand over; on a server the version and the sums of the build's files; after a copy the sums; after a move of data the rows and the totals of money; of a screen, phone and computer, before and after. Repeat the passed checks once, on the final version.
For a large change send a short plan to whoever gave you the task, and meanwhile do the parts that no answer would change. Else name a risk in one line, then start. Ask before you delete data or do anything else that cannot be undone, unless the person's own words name it. Do the rest meanwhile.",
        ),
        (
            StrictnessStep::Maximum,
            "Strictness maximum, set by the person on 2026-01-02 for this project.
First write down what can go wrong with money, access and data, in rare cases too, and put it in your report for the reviewers.
Write the test first, then the code. Every amount and every risk you wrote down has a test. The whole set passes before the merge. Models of two makers review it separately, and again after the fixes. The merge waits for CI on its commit. If this repository has none, run the whole set yourself. Compare the checksum of every file you download or hand over; on a server the version and the sums of the build's files; after a copy the sums; after a move of data the rows and the totals of money; of a screen, phone and computer, before and after. And also: the signature of a file if it has one; a trial restore of a copy; every screen the change touches, with extreme data. One of the two reviewers looks at what is on the server, counts the moved data itself and repeats the passed checks once, on the final version. Ask before you delete data or do anything else that cannot be undone, unless the person's own words name it. Do the rest meanwhile.",
        ),
    ] {
        assert_eq!(
            told(&project(step), &[link(None, None)], Reader::Worker),
            format!("{lines}\n{EVERY_STEP}")
        );
    }
}

#[test]
fn a_step_of_its_own_speaks_by_its_values() {
    let mut steps = project(StrictnessStep::Own);
    let values = StrictnessValues {
        tests: StrictnessTests::Write,
        review: StrictnessReview::Session,
        rounds: 3,
        care: StrictnessCare::Look,
        ci: StrictnessCi::All,
    };
    steps.project = Some(own(values));
    let said = told(&steps, &[link(None, None)], Reader::Worker);
    assert!(
        said.starts_with(
            "Strictness of its own, set by the person on 2026-01-02 for this project: this place may break and lose its data.\nWrite tests for what you change. You need not run them. Go through the main path of the result once, then hand it in. One other agent reviews it. The merge waits for CI on its commit. If this repository has none, run the whole set yourself. Compare nothing, but look once"
        ),
        "{said}"
    );
    let said = told(&steps, &[link(None, None)], Reader::Reviewer);
    assert!(
        said.starts_with("The author worked at a step of its own. Its rule on tests: \"Write tests for what you change. You need not run them.\" Ask for no more than that.\n"),
        "{said}"
    );

    // Event: at `maximum` the person lets one reviewer be enough.
    steps.project = Some(own(StrictnessValues {
        tests: StrictnessTests::All,
        care: StrictnessCare::Full,
        ..values
    }));
    let said = told(&steps, &[link(None, None)], Reader::Worker);
    assert!(
        said.contains(
            "\nWrite tests for what you change. The whole set passes before the merge. One other"
        ),
        "{said}"
    );
    assert!(
        said.contains("extreme data. The reviewer looks at what is on the server"),
        "{said}"
    );
}

#[test]
fn the_first_line_names_the_place_whose_step_counts() {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Usual};
    let policy = policy(TaskIndependence::Role, 2, TaskCiChecks::All);
    let mut steps = steps(policy, Some(Careful), &[("try", Draft), ("bank", Maximum)]);
    let on_try = "Strictness draft, set by the person on 2026-01-02 for the branch try: this place may break and lose its data.";
    for (line, first) in [
        (vec![link(Some("try"), None)], on_try),
        (vec![link(Some("try"), None), link(None, None)], on_try),
        (
            vec![link(None, Some(Usual))],
            "Strictness usual, for this task since 2026-01-02.",
        ),
        (
            vec![link(None, Some(Fast)), link(None, None)],
            "Strictness fast, set by the person on 2026-01-02 for the task above this one: this place may break and lose its data.",
        ),
        // The part is merged into `main` and keeps the step of `bank`.
        (
            vec![link(Some("bank"), None), link(Some("main"), None)],
            "Strictness maximum, set by the person on 2026-01-02 for the branch bank.",
        ),
    ] {
        let said = told(&steps, &line, Reader::Worker);
        assert_eq!(said.lines().next(), Some(first), "{line:?}");
    }

    // Neither place is the stricter one in everything.
    steps.project = Some(own(StrictnessValues {
        tests: StrictnessTests::None,
        review: StrictnessReview::Several,
        rounds: 1,
        care: StrictnessCare::Ask,
        ci: StrictnessCi::Skip,
    }));
    steps.branches[0].1 = chosen(Usual, 2);
    let line = [link(None, None), link(Some("try"), None)];
    let said = told(&steps, &line, Reader::Worker);
    assert_eq!(
        said.lines().next(),
        Some(
            "Strictness of its own, the stricter of what holds for the task above this one and for the branch try."
        )
    );
}

#[test]
fn whoever_reads_it_hears_what_is_theirs() {
    use StrictnessStep::{Careful, Draft, Maximum, Usual};
    let here = [link(None, None)];
    for (step, asked) in [
        (
            Draft,
            "The author worked at draft. Ask for no tests and no extra guards.",
        ),
        (
            Usual,
            "The author worked at usual. Its rule on tests: \"Write tests for what you change and run those.\" Ask for no more than that.",
        ),
    ] {
        assert_eq!(
            told(&project(step), &here, Reader::Reviewer),
            format!("{asked}\n{EVERY_STEP}")
        );
    }

    let worker = told(&project(Careful), &here, Reader::Worker);
    let lead = format!("{worker}\n{MARK_CRITICAL}");
    assert_eq!(told(&project(Careful), &here, Reader::Lead), lead);
    assert_eq!(
        told(&project(Careful), &here, Reader::Pm),
        format!("{lead}\n{FOR_A_PM}")
    );

    // Nobody reviews the project's one agent or merges its work through adehq.
    let usual = told(&project(Usual), &here, Reader::Alone);
    assert!(
        usual.contains("since 2026-01-02.\nWrite tests for what you change and run those. Compare the checksum only"),
        "{usual}"
    );
    assert!(
        usual.contains("changed since.\nName a risk in one line"),
        "{usual}"
    );
    let maximum = told(&project(Maximum), &here, Reader::Alone);
    assert!(maximum.contains("put it in your report.\n"), "{maximum}");
    assert!(
        maximum.contains("extreme data. Look yourself at what is on the server"),
        "{maximum}"
    );
    assert!(!maximum.contains("reviewer"), "{maximum}");
}

#[test]
fn the_sentence_on_checks_follows_the_policy_and_the_origin() {
    use StrictnessStep::{Careful, Usual};
    const NOT: &str = "The merge does not wait for CI. Compare";
    const WAITS: &str = "The merge waits for CI on its commit. Compare";
    for (step, ci, checks, sentence) in [
        (Usual, TaskCiChecks::None, true, NOT),
        (Usual, TaskCiChecks::All, true, WAITS),
        (Usual, one_check(), true, WAITS),
        (
            Careful,
            TaskCiChecks::None,
            true,
            "The merge waits for CI on its commit. If this repository has none, run the whole set yourself. Compare",
        ),
        (
            Careful,
            TaskCiChecks::None,
            false,
            "No CI here that adehq can read: run the whole set yourself. Compare",
        ),
    ] {
        let steps = steps(policy(TaskIndependence::Role, 2, ci), Some(step), &[]);
        let judged = steps.in_force(vec![link(None, None)]).unwrap();
        let said = text::step(&Told {
            judged: &judged,
            reader: Reader::Worker,
            checks,
            critical_apart: false,
        });
        assert!(said.as_ref().unwrap().contains(sentence), "{said:?}");
    }
}

#[test]
fn without_a_step_nothing_is_said_of_one() {
    let steps = steps(
        policy(TaskIndependence::Role, 2, TaskCiChecks::All),
        None,
        &[("try", StrictnessStep::Draft)],
    );
    let judged = steps.in_force(vec![link(None, None)]).unwrap();
    for reader in [
        Reader::Pm,
        Reader::Lead,
        Reader::Worker,
        Reader::Reviewer,
        Reader::Alone,
    ] {
        let said = text::step(&Told {
            judged: &judged,
            reader,
            checks: true,
            critical_apart: true,
        });
        assert_eq!(said, None);
    }
}

/// Events: the person presses for a branch, for a project that had no step, and in its older
/// settings; a task moves elsewhere or becomes critical; a step is taken away.
#[test]
fn a_change_names_who_made_it_and_the_step_before() {
    use StrictnessStep::{Careful, Draft, Fast, Own, Usual};
    const PROJECT: Option<&str> = Some("this project");
    const TRY: Option<&str> = Some("the branch try");
    for (pressed, was, now, said) in [
        (
            TRY,
            Some(Fast),
            Draft,
            "The person changed how strict to work for the branch try: draft, was fast.",
        ),
        (
            PROJECT,
            None,
            Usual,
            "The person changed how strict to work for this project: usual.",
        ),
        (
            PROJECT,
            Some(Own),
            Own,
            "The person changed how strict to work for this project: a step of its own.",
        ),
        (
            None,
            Some(Own),
            Careful,
            "The step for your work has changed: careful, was a step of its own.",
        ),
        (
            None,
            Some(Usual),
            Usual,
            "The step for your work asks for something else now: usual.",
        ),
    ] {
        assert_eq!(
            text::changed(pressed, was, Some(now)),
            format!(
                "{said} It counts from now on, also for work you have begun. Do not redo what is finished, and stop waiting for what it no longer asks for."
            )
        );
    }
    for (pressed, was, said) in [
        (
            TRY,
            Draft,
            "The person took the step draft for the branch try away.",
        ),
        (
            PROJECT,
            Own,
            "The person removed the step of its own that was set for this project.",
        ),
        (
            TRY,
            Own,
            "The person removed the step of its own that was set for the branch try.",
        ),
        (
            None,
            Usual,
            "The step usual does not hold for your work any more.",
        ),
    ] {
        assert_eq!(
            text::changed(pressed, Some(was), None),
            format!(
                "{said} The project's own rules count again from now on, also for work you have begun."
            )
        );
    }
}
