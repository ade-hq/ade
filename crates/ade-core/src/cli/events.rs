use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Client, Failure,
    args::Options,
    output::{field, items},
    tasks, terminals,
};
use crate::{
    agents::open_wait::hears_mail,
    wire::{common::PrincipalKind, control::ControlSet, tasks::WAIT_END_FEATURE},
};

pub(super) struct Wait {
    keys: Vec<String>,
    mail: bool,
    ci: Option<Value>,
    /// `None` when the caller gave none.
    timeout: Option<Duration>,
}

const TIMEOUT: Duration = Duration::from_secs(3_300);
/// So much later than its own end a wait may end without a word: the core only asked who pays.
const ASKING: Duration = Duration::from_secs(30);

impl Wait {
    /// How long the caller waits, `None` until an event. Each empty end costs a role that keeps a
    /// wait open a turn, so its wait for mail has no end of its own (tasks.md 4.2).
    fn lasts(&self, kind: PrincipalKind, set: Option<ControlSet>) -> Option<Duration> {
        let keeps = self.mail && kind == PrincipalKind::Role && set.is_some_and(hears_mail);
        self.timeout.or((!keeps).then_some(TIMEOUT))
    }

    pub(super) fn parse(words: &[&str], timeout: Option<String>) -> Result<Self, Failure> {
        let options = Options::parse_repeating(
            words,
            &["--ci", "--newer-than", "--attempt"],
            &["--handin", "--no-mail"],
            Some("--task"),
        )?;
        if !options.names.is_empty() {
            return Err(Failure::usage("Use --task KEY to watch a task"));
        }
        let timeout = timeout
            .map(|value| seconds(&value, "--timeout"))
            .transpose()?;
        let mail = !options.has("--no-mail") && options.repeated.is_empty();
        let ci = if let Some(head) = options.value("--ci") {
            let mut ci = json!({"kind":"ci","head":head});
            if options.has("--handin") {
                ci["checks"] = "handin".into();
            }
            if let Some(receipt) = options.value("--newer-than") {
                ci["newer_than"] = tasks::id(receipt, "--newer-than")?.into();
            }
            if let Some(attempt) = options.value("--attempt") {
                let parse = |value: &str| value.parse::<u64>().ok().filter(|value| *value > 0);
                let (run, number) = attempt
                    .split_once('/')
                    .and_then(|(run, number)| parse(run).zip(parse(number)))
                    .ok_or_else(|| {
                        Failure::usage("--attempt needs a run id and attempt number as RUN/N")
                    })?;
                ci["attempt"] = json!({"run_id":run,"attempt":number});
            }
            Some(ci)
        } else {
            if ["--handin", "--newer-than", "--attempt"]
                .iter()
                .any(|flag| options.has(flag))
            {
                return Err(Failure::usage("CI filters require --ci"));
            }
            None
        };
        if !mail && ci.is_none() && options.repeated.is_empty() {
            return Err(Failure::usage(
                "Specify a task or CI commit when using --no-mail",
            ));
        }
        Ok(Self {
            keys: options.repeated.into_iter().map(str::to_owned).collect(),
            mail,
            ci,
            timeout,
        })
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        json_output: bool,
    ) -> Result<ExitCode, Failure> {
        let mut conditions = Vec::new();
        if self.mail {
            conditions.push(json!({"kind":"mail"}));
        }
        for key in &self.keys {
            let task = tasks::get(client, project, Some(key)).await?;
            conditions.push(json!({"kind":"task","task_id":task["id"]}));
        }
        if let Some(mut ci) = self.ci.clone() {
            ci["project_id"] = project.into();
            conditions.push(ci);
        }
        let timeout = self.lasts(client.welcome.principal.kind, client.welcome.principal.set);
        let result = wait(client, conditions, timeout).await?;
        if json_output {
            println!("{result}");
        } else {
            match result["state"].as_str() {
                Some("timeout") => {
                    println!("deadline");
                    print_note(&result);
                }
                Some("replaced") => println!("replaced"),
                _ => print_events(client, &result).await,
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

pub(super) fn seconds(value: &str, flag: &str) -> Result<Duration, Failure> {
    value
        .parse::<u64>()
        .ok()
        .filter(|seconds| *seconds <= 86_400)
        .map(Duration::from_secs)
        .ok_or_else(|| Failure::usage(format!("{flag} needs 0 to 86400 whole seconds")))
}

/// Until when the next slice may reach the core, and how long it waits there.
fn slice(end: Option<Instant>, now: Instant, held: bool) -> (Instant, u32) {
    // Without an end each slice still has one for its new connections.
    let deadline = end
        .filter(|end| !held || now < *end)
        .unwrap_or_else(|| now + TIMEOUT);
    let remaining = deadline.saturating_duration_since(now);
    (deadline, remaining.as_millis().min(60_000) as u32)
}

/// In how many milliseconds the wait's own end comes, where it comes within this slice. The core may
/// have to ask who pays before it lets that end begin a turn.
fn own_end(end: Option<Instant>, now: Instant, wait_ms: u32) -> Option<u64> {
    let left = end?.saturating_duration_since(now).as_millis();
    (left <= u128::from(wait_ms)).then_some(left as u64)
}

/// Whether the wait goes on after a slice that brought nothing. Its own end does not come while the
/// core holds it back, but a single look is over at once. `asks`: the core knows of such an end and was
/// not told of this one, so a late answer to an earlier slice says nothing of it.
fn goes_on(slice: &Value, end: Option<Instant>, now: Instant, looks: bool, asks: bool) -> bool {
    slice["state"] == "timeout"
        && !looks
        && (slice["held"] == true || asks || end.is_none_or(|end| now < end))
}

/// The agent only looked, and would take it for an empty mailbox.
fn say_it_is_held(result: &mut Value) {
    result["note"] = "Something other than the plan may pay for your work now, so adehq keeps letters and events for you until a person lets you go on.".into();
}

/// The agent set this end itself, and may go by it.
fn say_it_ran_out(result: &mut Value, ago: Duration) {
    let at = crate::supervisor::now() - ago.as_millis() as i64;
    let mut text = format!(
        "The time that this wait was given ran out at {}. adehq held it back until now.",
        crate::supervisor::timestamp(at)
    );
    if let Some(note) = result["note"].as_str() {
        text = format!("{text}\n{note}");
    }
    result["note"] = text.into();
}

pub(super) async fn wait(
    client: &mut Client<'_>,
    conditions: Vec<Value>,
    timeout: Option<Duration>,
) -> Result<Value, Failure> {
    let end = timeout.map(|timeout| Instant::now() + timeout);
    let conditions = json!({"for": conditions});
    let looks = timeout.is_some_and(|timeout| timeout.is_zero());
    let mut held = false;
    loop {
        let now = Instant::now();
        let (deadline, wait_ms) = slice(end, now, held);
        let mut input = conditions.clone();
        // `ade` is replaced with an update, and the core goes on until its restart.
        let known = (client.welcome.features.iter()).any(|name| name == WAIT_END_FEATURE);
        let ends = own_end(end, now, wait_ms).filter(|_| known && !looks);
        if let Some(ms) = ends {
            input["ends_in_ms"] = ms.into();
        }
        let asks = known && end.is_some() && ends.is_none();
        // The end begins a turn of the agent, so while the core holds that back it does not come.
        let past_end = held && end != Some(deadline);
        match terminals::wait_slice(client, "event.wait", input, wait_ms, deadline).await {
            Ok(result) if goes_on(&result, end, Instant::now(), looks, asks) => {
                // Past its own end the next slice names that end, and only its answer is the last word.
                held = result["held"] == true || end.is_some_and(|end| Instant::now() >= end);
            }
            Ok(mut result) => {
                if result["held"] == true {
                    say_it_is_held(&mut result);
                }
                if let Some(end) = end.filter(|_| past_end) {
                    let ago = Instant::now() - end;
                    if ago > ASKING {
                        say_it_ran_out(&mut result, ago);
                    }
                }
                return Ok(result);
            }
            Err(error)
                if terminals::reconnectable(&error)
                    && end.is_some_and(|end| Instant::now() >= end) =>
            {
                return Ok(json!({"state":"timeout","met":[],"messages":[],
                    "now":crate::supervisor::timestamp(crate::supervisor::now())}));
            }
            Err(error) => return Err(error),
        }
    }
}

async fn print_events(client: &mut Client<'_>, result: &Value) {
    for met in items(result, "met").filter(|met| met["ci"].is_object()) {
        let ci = &met["ci"];
        for receipt in items(ci, "receipts") {
            println!(
                "ci {} {} {} run {} attempt {} receipt {}",
                field(ci, "head"),
                field(ci, "state"),
                field(receipt, "check"),
                receipt["run"]["id"],
                receipt["run"]["attempt"],
                field(receipt, "id")
            );
        }
    }
    for message in items(result, "messages") {
        let text = field(message, "text").replace(['\n', '\r'], " ");
        let notice = &message["notice"];
        if notice.is_null() {
            super::mail::print_owner_context(message);
            println!("mail {} {text}", field(message, "id"));
            continue;
        }
        let mut context = String::new();
        let mut returned_subject = None;
        if let Some(id) = message["task_id"].as_str()
            && let Ok(result) = client
                .call("task.get", json!({"task":{"task_id":id}}))
                .await
        {
            let task = &result["task"];
            context = field(task, "key").to_owned();
            if let Some(assignment) =
                items(task, "assignments").find(|item| item["id"] == notice["assignment_id"])
            {
                context.push_str(&format!(
                    " {} attempt {}",
                    field(assignment, "purpose"),
                    assignment["attempt"]
                ));
                let end = &assignment["end"];
                returned_subject = end["head"]
                    .as_str()
                    .or_else(|| end["report"]["report_id"].as_str())
                    .map(str::to_owned);
            }
        }
        let outcome = [
            notice["result"].as_str(),
            notice["subject"]["head"].as_str(),
            notice["subject"]["report_id"].as_str(),
            returned_subject.as_deref(),
            notice["receipt_id"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        println!("{} {context} {outcome} {text}", field(notice, "event"));
    }
    print_note(result);
}

fn print_note(result: &Value) {
    if let Some(note) = result["note"].as_str() {
        // An empty line, so that it does not read as the sender's words.
        println!("\n{note}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seconds that a role with `set` waits with `words`, `None` until an event.
    fn lasts(set: ControlSet, words: &[&str], timeout: Option<&str>) -> Option<u64> {
        let wait = Wait::parse(words, timeout.map(str::to_owned))
            .unwrap_or_else(|error| panic!("{}", error.error.message));
        let lasts = wait.lasts(PrincipalKind::Role, Some(set));
        lasts.map(|time| time.as_secs())
    }

    #[test]
    fn only_a_role_of_a_team_that_waits_for_its_mail_has_no_deadline() {
        for set in [
            ControlSet::Pm,
            ControlSet::Lead,
            ControlSet::Worker,
            ControlSet::Reviewer,
            ControlSet::Duty,
        ] {
            assert_eq!(lasts(set, &[], None), None);
            assert_eq!(lasts(set, &["--ci", "abc123"], None), None);
            // Its own `--timeout` counts, and a wait beside the main one ends as before.
            assert_eq!(lasts(set, &[], Some("5")), Some(5));
            assert_eq!(lasts(set, &["--task", "ALPHA-1"], None), Some(3_300));
            let side = ["--no-mail", "--ci", "abc123"];
            assert_eq!(lasts(set, &side, None), Some(3_300));
        }
        assert_eq!(lasts(ControlSet::Agent, &[], None), Some(3_300));
        let session = Wait::parse(&[], None).unwrap_or_else(|_| panic!("no words are a wait"));
        // A session from outside ends its wait too: nobody knows who reads it.
        assert_eq!(
            session.lasts(PrincipalKind::Cli, Some(ControlSet::Lead)),
            Some(TIMEOUT)
        );
    }

    /// Event: the wait has an end of its own, and the core holds its events back over that end. The
    /// command asks on in whole slices instead of ending or asking without a pause.
    #[test]
    fn a_held_wait_goes_on_past_its_own_end() {
        let now = Instant::now();
        let end = now + Duration::from_secs(5);
        assert_eq!(slice(Some(end), now, false), (end, 5_000));
        assert_eq!(slice(Some(end), now, true), (end, 5_000));
        assert_eq!(slice(Some(end), end, false), (end, 0));
        let past = slice(Some(end), end, true);
        assert_eq!(past, (end + TIMEOUT, 60_000), "past its own end");
        assert_eq!(slice(None, now, false), (now + TIMEOUT, 60_000));
    }

    /// Only the slice in which the command itself ends names that end, and each one after it.
    #[test]
    fn the_last_slice_of_a_wait_names_its_end() {
        let now = Instant::now();
        let end = now + Duration::from_secs(70);
        assert_eq!(own_end(Some(end), now, 60_000), None, "an earlier slice");
        let later = now + Duration::from_secs(60);
        assert_eq!(own_end(Some(end), later, 10_000), Some(10_000));
        assert_eq!(own_end(Some(end), end + TIMEOUT, 60_000), Some(0));
        assert_eq!(own_end(None, now, 60_000), None);
    }

    /// Event: an agent looks with `--timeout 0` while another payer is there. It hears that at once and
    /// does not wait, where a wait with an end goes on.
    #[test]
    fn a_single_look_is_over_at_once_and_says_what_is_held() {
        let now = Instant::now();
        let mut held = json!({"state": "timeout", "held": true});
        assert!(goes_on(&held, Some(now), now, false, false));
        assert!(
            !goes_on(&held, Some(now), now, true, false),
            "a look that waits"
        );
        say_it_is_held(&mut held);
        let note = held["note"].as_str().unwrap();
        assert!(note.contains("until a person lets you go on"), "{note}");

        let empty = json!({"state": "timeout"});
        let later = now + Duration::from_secs(5);
        assert!(goes_on(&empty, Some(later), now, false, false));
        assert!(!goes_on(&empty, Some(now), now, false, false));
        assert!(!goes_on(&json!({"state": "met"}), None, now, false, false));
    }

    /// Event: the answer to an earlier slice comes only after the wait's own end, and another payer came
    /// in between. The core was not told of that end, so the wait names it once more before it is over.
    #[test]
    fn a_late_answer_to_an_earlier_slice_does_not_end_the_wait() {
        let begun = Instant::now();
        let end = begun + Duration::from_secs(65);
        assert_eq!(own_end(Some(end), begun, 60_000), None, "an earlier slice");
        let late = end + Duration::from_secs(1);
        let empty = json!({"state": "timeout"});
        assert!(
            goes_on(&empty, Some(end), late, false, true),
            "ended without a word of the core"
        );
        let (_, wait_ms) = slice(Some(end), late, true);
        assert_eq!(own_end(Some(end), late, wait_ms), Some(0), "the last slice");
        assert!(!goes_on(&empty, Some(end), late, false, false));
        assert!(!goes_on(
            &json!({"state": "met"}),
            Some(end),
            late,
            false,
            true
        ));
    }

    #[test]
    fn a_wait_that_was_held_past_its_end_says_so_before_the_last_line() {
        let mut result = json!({"state": "met"});
        say_it_ran_out(&mut result, Duration::from_secs(60));
        let note = result["note"].as_str().unwrap();
        assert!(note.starts_with("The time that this wait was given ran out at 20"));
        assert!(note.ends_with("adehq held it back until now."));

        let mut result = json!({"state": "met", "note": "Start your wait again."});
        say_it_ran_out(&mut result, Duration::from_secs(60));
        let note = result["note"].as_str().unwrap();
        assert!(
            note.ends_with("until now.\nStart your wait again."),
            "{note}"
        );
    }
}
