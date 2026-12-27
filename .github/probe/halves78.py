"""The red halves of the join of group 78. Each half takes one protection out and runs the
cases that hold it: green with the protection, "0 passed; 1 failed" without it, and the panic of
the case's own thread says the text given for it. Any other panic proves nothing.

    python3 -I halves78.py check                 # every change applies exactly once; writes nothing
    python3 -I halves78.py run <group> <logs>    # needs a tree it may change and restore
"""

import json
import os
import pathlib
import re
import subprocess
import sys

CORE = "crates/ade-core/src/"
ACCOUNTS = CORE + "accounts/"
LIFECYCLE = CORE + "pty/lifecycle/"
MOVES = ACCOUNTS + "moves.rs"
QUESTION = ACCOUNTS + "claude_question.rs"
DEPARTURE = ACCOUNTS + "departure.rs"
BILLING = ACCOUNTS + "billing_route.rs"
SILENCE = LIFECYCLE + "managed_plan/silence.rs"
RECOVERY = LIFECYCLE + "roles/recovery.rs"
GATES = LIFECYCLE + "gates.rs"
DUTY = CORE + "supervisor/duty.rs"
STANDING = CORE + "agents/standing.rs"
PTY = CORE + "pty/standing.rs"
NOTICE = CORE + "notifications/waiting.rs"
ENDED = CORE + "tasks/ended.rs"
AFTER_RESET = (
    CORE
    + "ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/after_reset.rs"
)

TIMEOUT = "the selected Claude generation started: Timeout"
NO_LAUNCH = "assertion failed: core.launches.try_recv().is_err()"

HALVES = {}
GAPS = set()
TRACED = {}


class AllOf(tuple):
    """Every one of these texts has to be there."""

    def __new__(cls, *texts):
        return super().__new__(cls, texts)


def half(group, name, cases, edits=(), env=None, gap=False, trace=()):
    """cases: (end of the case's path, text its own panic has; several texts: any of them; "@file:line":
    the line of the assertion, where its message names nothing)."""
    assert name not in HALVES
    HALVES[name] = (group, cases, list(edits), env or {})
    if gap:
        GAPS.add(name)
    if trace:
        TRACED[name] = list(trace)


# ADE-986: one switch for each road; with RED=<name> the road goes as before the change. The
# switches and the pairs are the author's.
BASE = {
    "986": [
        (CORE + "lib.rs", "mod accounts;\n", 'mod accounts;\npub(crate) fn red(name: &str) -> bool {\n    std::env::var("RED").is_ok_and(|red| red == name)\n}\n'),
        (CORE + "supervisor/continuation.rs", "|| paid_elsewhere(self, &account, open.0, open.1).is_some())", '|| (!crate::red("line") && paid_elsewhere(self, &account, open.0, open.1).is_some()))'),
        (GATES, "&& super::moves::paid_elsewhere(service, account, session, cwd).is_none()", '&& (crate::red("command") || super::moves::paid_elsewhere(service, account, session, cwd).is_none())'),
        (LIFECYCLE + "roles_approval.rs", "match super::moves::paid_elsewhere(service, &account, None, cwd) {", 'match super::moves::paid_elsewhere(service, &account, None, cwd).filter(|_| !crate::red("start")) {'),
        (LIFECYCLE + "roles.rs", "&& super::moves::paid_elsewhere(service, &record, session, cwd)\n                                        .is_none()", '&& (crate::red("itself") || super::moves::paid_elsewhere(service, &record, session, cwd)\n                                        .is_none())'),
        (LIFECYCLE + "roles.rs", "before.is_some_and(|before| before.brought_back)", '!crate::red("handed") && before.is_some_and(|before| before.brought_back)'),
        (LIFECYCLE + "roles/window_close.rs", "generation.brought_back = true", 'generation.brought_back = !crate::red("mark")'),
        (LIFECYCLE + "queued_dispatch.rs", "if !super::managed_plan::is_person(principal)\n", 'if !crate::red("task") && !super::managed_plan::is_person(principal)\n'),
        (CORE + "pty/brought_back.rs", "if !adapter.brought_back || process.person_wrote() {", 'if crate::red("letters") || !adapter.brought_back || process.person_wrote() {'),
        (CORE + "agents/managed.rs", "&& !(self.transport.others_kept && turn.of_others())", '&& (crate::red("queue") || !(self.transport.others_kept && turn.of_others()))'),
        (BILLING, 'found.push(claude_config(home, "remote-settings.json"));', 'if !crate::red("server") { found.push(claude_config(home, "remote-settings.json")); }'),
        (BILLING, "fn in_file(kind: Kind, path: &Path) -> NoPlan {\n", 'fn in_file(kind: Kind, path: &Path) -> NoPlan {\n    let text = std::fs::read_to_string(path).unwrap_or_default();\n    if crate::red("leak_answer") {\n        return NoPlan::Named(PaidElsewhere { kind, path: Some(text), variable: None });\n    }\n    if crate::red("leak_file") {\n        std::fs::write(path.with_extension("log"), &text).unwrap();\n    }\n'),
        (MOVES, "        match shown.err()? {\n            NoPlan::Named(named) => Some(named),", '        if crate::red("leak_trace") {\n            let text = std::fs::read_to_string(row.canonical.as_path().join("settings.json"));\n            self.trace(Box::leak(text.unwrap_or_default().into_boxed_str()));\n        }\n        match shown.err()? {\n            NoPlan::Named(named) => Some(named),'),
        (BILLING, "|| selected_profile(&config).is_some_and(|profile| {", '|| selected_profile(&config).filter(|_| !crate::red("profile")).is_some_and(|profile| {'),
        (PTY, "let named = paid_elsewhere(service, &record, Some(&session), cwd.as_path());", 'let named = paid_elsewhere(service, &record, Some(&session), cwd.as_path()).filter(|_| !crate::red("row"));'),
    ]
}

RESET_LINE = "a_reset_writes_no_line_to_a_dialogue_where_the_settings_name_another_payer"
CODEX_LEAD = "a_lead_that_names_a_codex_account_waits_for_the_person_there_too"
NAMED_LEAD = "a_lead_that_names_an_account_waits_for_the_person_where_the_settings_name_another_payer"
SENT = ('["sent"]',)
APPROVAL = '"approval_required"'
for number, (switch, case, text) in enumerate(
    [
        ("line", "standing::restart::in_settings::" + RESET_LINE, '["sent"]'),
        ("row", "a_terminal_that_no_reset_sends_on_names_the_file_with_the_other_payer", "ProjectKey: no file is named: null"),
        ("line", "an_agent_that_came_back_gets_no_line_where_the_settings_name_another_payer_by_then", '["delivered"]'),
        ("handed", "a_session_that_was_only_brought_back_stays_so_over_a_restart_of_adehq", "left: false"),
        ("command", "a_ceiling_waits_for_no_command_where_the_settings_name_another_payer", "it waits for the command on Key"),
        ("command", "the_return_waits_for_no_command_where_the_settings_name_another_payer", "the return waits for the command: Timeout"),
        ("start", NAMED_LEAD, APPROVAL),
        ("start", CODEX_LEAD, APPROVAL),
        ("start", "a_leads_task_waits_for_the_persons_yes_where_the_settings_name_another_payer", NO_LAUNCH),
        ("task", "a_leads_task_starts_no_session_that_was_only_brought_back_where_another_payer_is_named", "it is to be restarted"),
        ("letters", "a_letter_begins_no_turn_there_until_the_person_writes", "a letter began a turn on Key"),
        ("letters", "a_letter_wakes_no_opencode_that_was_only_brought_back_on_a_stored_key", "adehq: unread mail"),
        ("queue", "what_others_queued_waits_and_what_the_person_queued_goes_out", "the lead's brief went out"),
        ("server", "standing::restart::in_settings::" + RESET_LINE, '["sent"]'),
        ("server", NAMED_LEAD, APPROVAL),
        ("itself", "a_task_at_a_limit_is_not_said_to_go_on_by_itself_where_the_settings_name_another_payer", '"by_itself": Bool(false)'),
        ("mark", "an_agent_of_a_reopened_window_is_only_brought_back_until_the_person_does_something_there", "nobody asked it"),
        ("profile", "the_codex_profile_that_is_selected_is_named_where_it_sets_another_payer", "left: Err(Unproven)"),
        ("leak_answer", CODEX_LEAD, "an answer tells it"),
        ("leak_file", CODEX_LEAD, "config.log tells it"),
        ("leak_answer", "standing::restart::in_settings::" + RESET_LINE, "an answer tells it"),
        ("leak_file", "standing::restart::in_settings::" + RESET_LINE, "settings.log tells it"),
        ("leak_trace", "standing::restart::in_settings::" + RESET_LINE, "the trace tells it"),
    ]
):
    half("986", f"986-{number + 1:02}-{switch}", [(case, text)], env={"RED": switch})

# ADE-987: the author's changes; "no-room-ends" stands for his run against main's product, which
# does not build on the joined head.
ROOM_NOTICE = "a_wait_after_room_says_room_and_not_a_reset"
UNTIL = "room_before_the_named_reset_is_never_told_as_the_reset"
ONCE = "room_is_gone_on_for_once_until_a_turn_ends_well"
DIALOGUE = "a_dialogue_gets_one_line_for_room_until_a_turn_ends_well"
CODEX = "a_done_codex_turn_lifts_the_mark_past_the_cut_one"
NO_UNTIL = (ENDED, "Some(reset) if !self.asked.by_room => Some(reset.at),", "Some(reset) if !self.asked.by_room || true => Some(reset.at),")
half("987", "987-no-notice", [(ROOM_NOTICE, "The limit has reset, but the agent did not go on: write to it")],
     [(NOTICE, "WaitReason::LimitReset if wait.by_room => Self::LimitRoom,", "WaitReason::LimitReset if wait.by_room && false => Self::LimitRoom,")])
half("987", "987-no-refused", [(ROOM_NOTICE, "The limit refused again, write to the agent")],
     [(NOTICE, "wait.obstacle == Some(RestartObstacle::LimitRefusedAgain) => {", "wait.obstacle == Some(RestartObstacle::LimitRefusedAgain) && false => {")])
half("987", "987-no-until",
     [(UNTIL, "named: true"),
      ("a_restart_of_adehq_tells_nobody_again_of_an_agent_that_stands_at_the_same_limit", '"at_limit"'),
      ("an_agent_that_a_person_starts_again_at_the_same_limit_is_told_next_after_its_reset", 'waiting for {"evidence":"adapter_state","reason":"at_limit","until"')],
     [NO_UNTIL])
start = "async fn room_before_the_named_reset_is_never_told_as_the_reset() {\n    for named in "
half("987", "987-no-until-undated", [(UNTIL, "named: false")],
     [NO_UNTIL, (AFTER_RESET, start + "[true, false] {", start + "[false] {")])
half("987", "987-no-mark",
     [(DIALOGUE, '["sent", "delivered", "already_sent"]'),
      ("a_used_up_window_and_later_room_give_one_go_more", "waiting for limit_refused_again: null"),
      (ONCE, "waiting for limit_refused_again: null")],
     [(PTY, "one.spent |= spent;", "one.spent |= spent && false;")])
half("987", "987-no-turn",
     [(DIALOGUE, "waiting for the decision about the line"), (CODEX, "nobody went on for room"), (ONCE, TIMEOUT)],
     [(PTY, "if ended.is_some_and(|end| end > at) {", "if ended.is_some_and(|end| end > at && false) {")])
half("987", "987-no-done-at", [(CODEX, "nobody went on for room")],
     [(PTY, ".and_then(|one| one.ended_well_at());", ".and_then(|one| one.read_through());")])
half("987", "987-no-room-ends",
     [("room_before_the_awaited_reset_ends_the_limit", "Some(1797000000002)"),
      ("room_in_the_accounts_own_answer_ends_a_limit_that_awaits_nothing",
      AllOf("!standing.look(Some(&after), LIMIT + 1)", "@agents/standing.rs:715"))],
     [(STANDING, "room.filter(|_| !named)", "room.filter(|_| !named && false)")])

# ADE-985: the author's changes and the cases' own words (runs 52043750923 and 52040520936).
ONLY_OTHER = "a_recovery_whose_only_other_account_was_left_waits_for_that_reset"
ENDS = "a_recovery_that_its_own_account_would_end_waits_for_the_left_one"
HOLD = "a_recovery_waits_past_the_reset_for_the_end_of_a_hold_on_the_left_account"
FAILBACK = "an_early_reset_gives_the_idle_failback_on_room_to_spare_a_quarter_of_an_hour_on"
half("985a", "985-no-before", [("a_hand_move_does_not_go_by_room_that_was_read_before_the_leave", '"left_on_limit"')],
     [(DEPARTURE, "(!reading.incomplete && !before)", "(!reading.incomplete && !(before && left.is_none()))")])
half("985a", "985-no-answered", [("a_hand_move_to_an_account_that_still_shows_no_room_says_that_it_was_checked", '"no_room"')],
     [(DEPARTURE, "Ok(row.limit_failure.is_none()", "Ok(since == i64::MAX && row.limit_failure.is_none()")])
half("985a", "985-no-press", [("a_hand_move_does_not_go_by_room_that_the_press_did_not_get", '"reading_unknown"')],
     [(MOVES, "By::Hand { since }\n", "By::Hand { since: None }\n")])
half("985a", "985-no-pass", [("a_recovery_passes_over_the_account_left_on_a_limit_for_another_with_room", '/third")')],
     [(RECOVERY, "excluded.extend(passed.into_iter().map(|(left, _)| left));", "drop(passed);")])
half("985a", "985-no-wait", [(ONLY_OTHER, "@account_plan.rs:1591"), (HOLD, "@account_plan.rs:1650"), (ENDS, "waiting for the recovery:")],
     [(RECOVERY, "first = first.into_iter().chain([(at, left)]).min();", "if at == i64::MIN {\n                        first = first.into_iter().chain([(at, left)]).min();\n                    }")])
half("985a", "985-no-signed-out", [("a_recovery_does_not_wait_for_a_left_account_that_nobody_is_signed_in_to", "@account_plan.rs:1606")],
     [(RECOVERY, "|| duty::signed_out(&db, &left).map_err(store_failure)?\n", "|| (duty::signed_out(&db, &left).map_err(store_failure)? && reset == i64::MIN)\n")])
half("985a", "985-no-hold", [(HOLD, "@account_plan.rs:1650")],
     [(RECOVERY, "held.map_or(reset, |hold| reset.max(hold.until))", "held.map_or(reset, |_| reset)")])
half("985a", "985-no-giveup", [(ENDS, "waiting for the recovery:")],
     [(RECOVERY, "if nobody && !matches!(", "if nobody && reset == i64::MIN && !matches!(")])
half("985b", "985-no-reading-wait", [("a_reboot_starts_nobody_on_an_account_that_never_gave_a_number", NO_LAUNCH)],
     [(RECOVERY, '_ => return replace(wait("reading", recorded_reset, recorded_reset.is_some())),', "_ => {}"),
      (RECOVERY, "LimitVerdict::Unknown => self.undated && service.undated_room(&account),", "LimitVerdict::Unknown => true,")])
half("985b", "985-no-failback", [(FAILBACK, "the idle failback started on the early reset")],
     [(GATES, "early.map_err(store_failure)\n", "early.map_err(store_failure).map(|early| early && reset == i64::MIN)\n")])
half("985b", "985-no-quarter", [(FAILBACK, "room right after the leave")],
     [(DEPARTURE, "left.saturating_add(EARLY_AFTER_MS)", "left.saturating_add(EARLY_AFTER_MS * 0)")])
half("985b", "985-no-kept", [("an_early_reset_of_the_left_account_lets_the_one_kept_try_go_there", "right: [1, 1, 1, 1]")],
     [(DUTY, "if bound.reset <= now() {\n        return Ok(false);", "if bound.reset != i64::MIN {\n        return Ok(false);")])
half("985b", "985-no-hand", [("claude_adapter:a_hand_move_to_the_account_left_on_a_limit_is_admitted_on_room_shown_now", "no_move_target")],
     [(DEPARTURE, "By::Hand { since } => return Ok(since.is_none_or(|since| read_at >= since)),", "By::Hand { since } => return Ok(since.is_some_and(|since| since == i64::MIN)),")])
half("985b", "985-no-metered", [("a_recovery_does_not_wait_for_a_left_account_whose_extra_charges_are_on", "@account_plan.rs:1621")],
     [(RECOVERY, "|| crate::accounts::moves::metered_refusal(&row).is_some()", "|| (crate::accounts::moves::metered_refusal(&row).is_some() && reset == i64::MIN)")])

# ADE-969, part two. First the author's own removals, which port as they are.
CARRIES = "a_token_carries_the_agents_own_session_on_and_brings_no_agent_there"
RESET_TOKEN = "a_reset_sends_an_agent_on_where_a_token_of_a_subscription_pays"
OWN_RULE = "_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}"
ASKING = [
    (ACCOUNTS + "sign_in.rs", "        let at = now();\n        let output = match self.claude_status_command(row, cwd) {",
     "        eprintln!(\"probe: Claude Code is asked who is signed in\");\n        let at = now();\n        let output = match self.claude_status_command(row, cwd) {"),
    (ACCOUNTS + "codex.rs", "    status_at(platform, row, cwd, timeout, at).filter(|answer| answer.state != SignInState::Unknown)\n",
     "    eprintln!(\"probe: Codex is asked who is signed in\");\n    status_at(platform, row, cwd, timeout, at).filter(|answer| answer.state != SignInState::Unknown)\n"),
]
NOBODY_THERE = "nobody was started there"
NOT_OWN = "_ if names_a_token(row, &live) => {}"
half("969a", "969-token-own",
     [(CARRIES, AllOf('"no_account"', "billing_unverified", "@tests.rs:639")), (RESET_TOKEN, TIMEOUT)],
     [(MOVES, OWN_RULE, "_ if row.account.id.is_empty() => {}")], trace=ASKING)
# The rule in route() alone; the half below takes it together with the one in payer_checked.
half("969a", "969-token-anyone-in-route",
     [("a_lead_starts_no_other_agent_where_a_token_pays_by_now", NOBODY_THERE),
      ("no_session_begins_after_a_stop_where_a_token_pays_by_now", NOBODY_THERE)],
     [(MOVES, OWN_RULE, NOT_OWN)], gap=True)
half("969a", "969-token-anyone",
     [("a_lead_starts_no_other_agent_where_a_token_pays_by_now", NOBODY_THERE),
      ("no_session_begins_after_a_stop_where_a_token_pays_by_now", NOBODY_THERE)],
     [(MOVES, OWN_RULE, NOT_OWN),
      (MOVES, "Some(live) if whose == Whose::AgentsOwn && names_a_token(row, &live) => Ok(()),", "Some(live) if names_a_token(row, &live) => Ok(()),")])
half("969a", "969-token-settings", [(CARRIES, '"no_account"'), (RESET_TOKEN, TIMEOUT)],
     [(BILLING, "!(token && *name == CLAUDE_TOKEN)", "!(token && name.is_empty())")])
half("969a", "969-old-reading", [("an_old_reading_beside_a_silent_client_is_asked_for_again", "waiting for the wait for the client")],
     [(SILENCE, "if !of_a_reserve && crate", "if of_a_reserve && crate")])
half("969a", "969-end-told", [("an_hour_of_silence_starts_nobody_and_is_told_once", "waiting for the end of the hour")],
     [(SILENCE, "Ok(over && !brings_a_try(skipped))", "Ok(over && skipped.is_empty())")])
half("969a", "969-after-the-hour", [("a_core_that_was_closed_for_longer_than_the_hour_starts_nobody_and_tells_it_once", "waiting for the end of the wait")],
     [(SILENCE, "at >= first.saturating_add(LAST_MS + TRY_MS)", "at < first")])
half("969a", "969-persons-word", [("a_persons_word_in_between_ends_the_questions", "assertion failed: !skipped(&team.core, &role.terminal).iter().any(waits)")],
     [(SILENCE, "if mark.stop.is_some() {", "if row.id.is_empty() && mark.stop.is_some() {")])
half("969a", "969-no-question", [("an_answer_within_the_hour_starts_the_stopped_agent_once", TIMEOUT)],
     [(SILENCE, "            skip.until = Some(timestamp(at.saturating_add(TRY_MS)));\n            asks.push(skip.account_id.clone());", "            stops = true;")])
half("969a", "969-reserve", [("a_reserve_that_ended_in_the_same_night_gets_its_try_before_the_hour_is_over", "the third account is tried and takes the agent")],
     [(LIFECYCLE + "managed_plan.rs", "silence::Due::Stops | silence::Due::Over if changed => {}", "silence::Due::Stops if changed => {}")])
half("969a", "969-organisation", [("on_a_plan_of_an_organisation_the_persons_word_on_extra_charges_decides", "the word, the question, an agent's press")],
     [(QUESTION, "Asked::Unable(..) | Asked::Said(Some(Said::Organisation), _) => return Ok(stored()),", "Asked::Unable(..) => return Ok(stored()),")])

# The ones the author showed only against older product files, which do not build on the joined
# head: here one narrow removal for each rule.
STANDS = "        self.route_stands(row, cwd, billing, whose)?;\n        let live = match row.account.client {"
UNASKED = [(MOVES, STANDS, "        if matches!(start, Start::Unpressed | Start::Automatic) {\n            return Ok(());\n        }\n" + STANDS)]
OWN_UNASKED = [(MOVES, STANDS, "        self.route_stands(row, cwd, billing, whose)?;\n        if start == Start::Unpressed && whose == Whose::AgentsOwn {\n            return Ok(());\n        }\n        let live = match row.account.client {")]
ANSWERED = '{"ev":'
half("969b", "969-unpressed-asks-nobody",
     [("a_reading_with_room_resumes_no_session_for_an_agent_where_a_key_pays_by_now", ANSWERED),
      ("a_reading_with_room_begins_no_session_for_an_agent_where_a_key_pays_by_now", ANSWERED),
      ("a_reading_with_room_begins_no_session_after_a_stop_where_a_key_pays_by_now", NO_LAUNCH),
      ("an_answer_that_named_a_key_brings_no_agent_back_where_a_key_pays", ANSWERED),
      ("a_reading_with_room_takes_no_agent_to_an_account_that_a_key_pays", '"api_key", 1,')],
     UNASKED)
UNASKABLE = "        if start != Start::ByHand && claude_usage::unaskable(row).is_some() {\n            return Ok(stored());\n        }\n"
# The folder that gets no question about the limits is asked who pays all the same.
half("969b", "969-folder-is-asked",
     [("a_folder_without_the_question_about_the_limits_is_not_asked_who_pays",
       AllOf('{"error":', "billing", "@tests.rs:639"))],
     [(MOVES, "if crate::supervisor::duty::cannot_be_asked(row) && !claude_usage::told_since_refused(row) {", "if row.account.id.is_empty() {"),
      (QUESTION, UNASKABLE, UNASKABLE.replace("return Ok(stored());", "let live = waited_turn().map(|turn| self.live_status(row, cwd, turn));\n            return Ok(live.unwrap_or(Live::NoAnswer));"))])
half("969b", "969-qwen-settings",
     [("no_qwen_session_goes_on_for_an_agent_where_the_projects_settings_choose_a_key",
       AllOf(ANSWERED, "@unpressed.rs:1145"))],
     [(BILLING, "qwen_subscription(settings).then_some(()).ok_or(Kind::Way)", "(qwen_subscription(settings) || settings.is_object()).then_some(()).ok_or(Kind::Way)")])
half("969b", "969-own-restart-asks-nobody",
     [("a_reading_with_room_restarts_no_agent_where_a_key_pays_by_now", "waiting for metered"),
      ("a_restart_asks_for_the_limits_first_and_not_only_where_a_key_pays", ("nobody asked who pays", "waiting for metered")),
      ("a_reset_sends_an_agent_in_the_persons_codex_folder_on_but_not_where_a_key_pays", "waiting for metered")],
     OWN_UNASKED, trace=ASKING)
half("969b", "969-key-not-remembered", [("a_key_that_the_client_named_on_one_road_starts_nobody_on_the_others", ANSWERED)],
     [(QUESTION, "(*folder == row.file_id).then(|| live.clone())", "(*folder != row.file_id).then(|| live.clone())")])
half("969b", "969-silent-goes-by-stored",
     [("unreadable_limits_leave_the_word_to_the_question_who_is_signed_in", AllOf("Silent: {", "@unpressed.rs:62"))],
     [(QUESTION, "            Live::NoAnswer if alone => Live::Silent,", "            Live::NoAnswer if asks_who => stored(),\n            Live::NoAnswer if alone => Live::Silent,")])
half("969b", "969-recovery-asks-no-more", [("a_silent_other_account_is_asked_again_and_never_ends_the_recovery", "waiting for the wait for the sign-in")],
     [(RECOVERY, "                        unanswered = Some(SIGN_IN_CHECK);\n                        excluded.insert(account.account.id);", "                        excluded.insert(account.account.id);"),
      (RECOVERY, "                unanswered = Some(SIGN_IN_CHECK);\n            } else if codex_rights::unanswered(&cause) {", "            } else if codex_rights::unanswered(&cause) {")])
OWN_TOKEN = [
    (MOVES, "self.route(row, cwd, billing, start, Whose::AgentsOwn)", "self.route(row, cwd, billing, start, Whose::Any)"),
    (MOVES, "self.route_stands(row, cwd, billing, Whose::AgentsOwn)", "self.route_stands(row, cwd, billing, Whose::Any)"),
    (MOVES, "self.prepare_billing(row, cwd, env, codex_openai_thread, Whose::AgentsOwn)", "self.prepare_billing(row, cwd, env, codex_openai_thread, Whose::Any)"),
]
half("969b", "969-ended-agent-without-its-token",
     [("an_ended_agent_comes_back_on_its_own_token_only_where_the_client_names_it", TIMEOUT),
      ("by_the_time_an_agent_goes_on_where_the_client_names_its_token_now", TIMEOUT),
     ],
     OWN_TOKEN)
half("969b", "969-no-plan-named",
     [("a_new_core_starts_no_key_by_the_time", AllOf("no judgement after", "api_key", '~"kind":"failed","reason":"metered"', "@announced_reset.rs:1132"))],
     [(RECOVERY, "                Some(account) if account.account.has_no_plan() => {\n                    Some(RecoveryEndReason::BillingRoute)\n                }\n", "")])
# The case of the join itself (728cf1469).
half("969b", "969-ontime", [("a_silent_client_is_not_replaced_by_the_stored_sign_in_before_the_reset", "a start on the stored sign-in of a client that said nothing")],
     [(RECOVERY, "            || duty::cannot_be_asked(&account)\n            || spare.is_some() && {", "            || spare.is_some() && {")])

# A stored token starts nobody without the client's word (the second half of the case by the time).
STORED = "by_the_time_an_agent_goes_on_where_the_client_names_its_token_now"
ASKED = "            let live = waited_turn().map(|turn| self.live_status(row, cwd, turn));\n            return Ok(live.unwrap_or(Live::NoAnswer));"
half("969b", "969-stored-token-for-silence", [(STORED, AllOf(", silent", "@announced_reset.rs:1423"))],
     [(QUESTION, ASKED, "            let live = waited_turn().map(|turn| self.live_status(row, cwd, turn));\n            return Ok(match live {\n                Some(Live::NoAnswer) | None => Live::SignIn(row.account.sign_in.clone()),\n                Some(live) => live,\n            });")])
half("969b", "969-stored-token-beside-a-key", [(STORED, AllOf(", api_key", "@announced_reset.rs:1423"))],
     [(MOVES, OWN_RULE, "_ if whose == Whose::AgentsOwn\n                    && (names_a_token(row, &live) || names_a_token(row, &row.account.sign_in)) => {}")])

# The mend of the one look (969): its author's three removals and his cases.
ONE_LOOK = "silent_sign_in::asked_once::"
ONCE_MORE = ONE_LOOK + "a_client_with_the_bare_status_alone_is_asked_once_more_and_no_further"
KEY_BEHIND = ONE_LOOK + "a_key_behind_a_silent_client_starts_nobody_after_a_stop"
TOO_OLD = ONE_LOOK + "a_reading_too_old_by_the_one_look_ends_the_wait_without_a_question"
BEGAN = "a session began on the account whose client said nothing"
QUESTIONS = "questions to the client"
NO_SESSION = "no session starts on the account whose client said nothing"
half("969c", "969-mend-session",
     [(ONCE_MORE, BEGAN), (KEY_BEHIND, BEGAN), (TOO_OLD, BEGAN),
      (ONE_LOOK + "a_client_that_answers_at_the_one_look_takes_the_agent", BEGAN),
      (ONE_LOOK + "a_persons_start_before_the_one_look_goes_at_once", BEGAN),
      ("no_stored_sign_in_speaks_for_a_silent_client_in_a_folder_of_an_organisation", NO_SESSION),
      ("no_key_pays_behind_a_silent_client_in_a_folder_of_an_organisation", NO_SESSION)],
     [(LIFECYCLE + "moves.rs", "if at_limit\n                && let Some(Err(cause)) = &admitted", "if false\n                && let Some(Err(cause)) = &admitted")])
half("969c", "969-mend-hour", [(ONCE_MORE, QUESTIONS), (KEY_BEHIND, QUESTIONS)],
     [(SILENCE, "if once || goes_by_stored(&row) {", "if false && (once || goes_by_stored(&row)) {")])
half("969c", "969-mend-end", [(TOO_OLD, "the look ends the wait and says so"), (KEY_BEHIND, QUESTIONS)],
     [(SILENCE, "if known.unanswered.is_some() && known.until.is_some()", "if false && known.unanswered.is_some() && known.until.is_some()")])

# The next time written before a try: 969's own run stayed green without it, before a case counted
# the client's questions.
half("969c", "969-next-time", [(ONCE_MORE, QUESTIONS), (KEY_BEHIND, QUESTIONS)],
     [(SILENCE, "skip.until = Some(timestamp(at.saturating_add(TRY_MS)));\n            asks.push", "skip.until = Some(timestamp(at));\n            asks.push")], gap=True)

# The page: vitest cases, by their full title.
half("web", "985-no-early-line", [("ui/src/accounts/switch-line.test:a return before the announced reset says so", AllOf("to be 'Back early", "switch-line.test.ts:146:"))],
     [("ui/src/accounts/switch-line.ts", "if (outcome.early_return)", "if (outcome.early_return && !outcome)")])
half("web", "985-no-asked-words", [("ui/src/core/moves.test:says for a move by hand that the account was asked, and what came of it", AllOf("to be 'The role left this account", "moves.test.ts:192:"))],
     [("ui/src/core/moves.ts", 'if (reason === "left_on_limit" && "asked" in one) {', 'if (reason === "left_on_limit" && "asked" in one && !one) {')])
half("web", "969-second-silent-account", [("ui/src/core/silent-sign-in.test:a second silent account of another program stays in the list", AllOf("to deeply equal [ 'full', 'codex' ]", "silent-sign-in.test.ts:76:"))],
     [("ui/src/core/moves.ts", "        unanswered &&\n        unanswered.client === said?.unanswered?.client &&\n        until === said.until\n", "        unanswered && said\n")])


def apply(edits, texts=None):
    """Applies the changes; with `texts` only in memory. Returns what did not apply."""
    wrong = []
    for path, old, new in edits:
        file = pathlib.Path(path)
        text = texts.get(path) if texts is not None else None
        text = file.read_text(encoding="utf-8") if text is None else text
        if text.count(old) != 1:
            wrong.append(f"{path}: {text.count(old)} of 1: {old[:90]!r}")
            continue
        text = text.replace(old, new)
        if texts is None:
            file.write_text(text, encoding="utf-8", newline="\n")
        else:
            texts[path] = text
    return wrong


def features(group):
    return "test-loopback,sandbox" if group in ("986", "969c") else "sandbox"


def cargo(group, target, rest, log):
    target = ["--lib"] if target == "lib" else ["--test", target]
    command = ["cargo", "test", "--locked", "-p", "ade-core", "--features", features(group), *target, "--", *rest]
    env = {**os.environ, **rest_env.get(log, {})}
    with open(log, "w", encoding="utf-8") as out:
        try:
            subprocess.run(command, stdout=out, stderr=subprocess.STDOUT, env=env, timeout=2400)
        except subprocess.TimeoutExpired:
            out.write("\nTIMED OUT\n")
    return pathlib.Path(log).read_text(encoding="utf-8", errors="replace")


rest_env = {}
listed = {}


def full_name(group, case, logs):
    target, case = case.split(":", 1) if re.match(r"^[a-z_]+:[^:]", case) else ("lib", case)
    if (group, target) not in listed:
        text = cargo(group, target, ["--list"], f"{logs}/list-{target}.log")
        listed[group, target] = re.findall(r"(?m)^(\S+): test$", text)
        if not listed[group, target]:
            print(text[-6000:])
    names = [name for name in listed[group, target] if name == case or name.endswith("::" + case)]
    return target, names[0] if len(names) == 1 else None, len(names)


def own_panic(text, name):
    """The panic of the case's own thread, and the lines of case files it came through."""
    found = re.search(r"(?m)^thread '" + re.escape(name) + r"'[^\n]* panicked at ([^\n]+):\n", text)
    if not found:
        return None, "", []
    rest = text[found.end():]
    end = re.search(r"(?m)^(stack backtrace:|note: |failures:)", rest)
    message = rest[: end.start()] if end else rest[:4000]
    after = rest[end.start():] if end else ""
    after = after.split("\nfailures:")[0]
    frames = re.findall(r"at (?:\./)?(?:\S*?/)?(crates/ade-core/(?:src/ipc/control/tests|tests)\S+?\.rs:\d+)", after)
    return found.group(1), message, list(dict.fromkeys(frames))


def rust_case(group, case, env, logs, tag):
    """The counts and the panic of one case run alone."""
    target, name, count = full_name(group, case, logs)
    if name is None:
        return {"case": case, "error": f"{count} cases of this name"}
    log = f"{logs}/{tag}-{name.split('::')[-1][:80]}.log"
    rest_env[log] = {**env, "RUST_BACKTRACE": "1"}
    text = cargo(group, target, ["--exact", name] + (["--nocapture"] if env.get("TRACE") else []), log)
    at, message, frames = own_panic(text, name)
    result = {"case": name, "asked": text.count("probe: "), "printed": text, "passed": "1 passed; 0 failed" in text, "failed": "0 passed; 1 failed" in text,
              "at": at, "message": message, "frames": frames}
    if re.search(r"(?m)^error(\[E\d+\])?: ", text) and "test result:" not in text:
        result["error"] = "did not compile:\n" + "\n".join(re.findall(r"(?m)^error[^\n]*(?:\n[^\n]+){0,8}", text)[:4])
    return result


def web_case(case, logs, tag):
    path, title = case.split(":", 1)
    report = pathlib.Path(f"{logs}/{tag}.json").resolve()
    report.unlink(missing_ok=True)
    command = ["node_modules/.bin/vitest", "run", "--config", "ui/vite.config.ts", path, "-t", title,
               "--reporter=json", f"--outputFile={report}"]
    subprocess.run(command, timeout=600)
    if not report.exists():
        return {"case": case, "error": "no report"}
    data = json.loads(report.read_text(encoding="utf-8"))
    ran = [one for file in data["testResults"] for one in file["assertionResults"] if one["title"] == title]
    passed = [one for one in ran if one["status"] == "passed"]
    failed = [one for one in ran if one["status"] == "failed"]
    return {"case": case, "passed": len(passed) == 1 and not failed, "failed": len(failed) == 1 and not passed,
            "at": None, "message": failed[0]["failureMessages"][0][:1500] if failed else "", "frames": []}


def restore():
    subprocess.run(["git", "checkout", "-q", "--", "crates", "ui"], check=True)


def run(group, logs):
    pathlib.Path(logs).mkdir(parents=True, exist_ok=True)
    halves = {name: one for name, one in HALVES.items() if one[0] == group}
    one_case = (lambda case, env, tag: web_case(case, logs, tag)) if group == "web" else (
        lambda case, env, tag: rust_case(group, case, env, logs, tag))
    cases = list(dict.fromkeys(case for _, listed_cases, _, _ in halves.values() for case, _ in listed_cases))
    restore()
    green = {}
    print(f"== with every protection: {len(cases)} cases")
    for number, case in enumerate(cases):
        result = one_case(case, {}, f"with-{number:02}")
        green[case] = result.get("passed", False)
        print(f"{'green' if green[case] else 'NOT GREEN'}: {case}", flush=True)
        if not green[case]:
            print(result.get("error") or result.get("message", "")[:1500])
    base = BASE.get(group, [])
    bad = []
    report = []
    applied = []
    for name, (_, listed_cases, edits, env) in halves.items():
        print(f"== half {name}", flush=True)
        # Writing the same change again would only make Cargo build it again.
        trace = TRACED.get(name, [])
        asked = {}
        if trace:
            restore()
            wrong = apply(base + trace)
            if not wrong:
                for number, (case, _) in enumerate(listed_cases):
                    asked[case] = one_case(case, {**env, "TRACE": "1"}, f"with-trace-{name}-{number}").get("asked")
            env = {**env, "TRACE": "1"}
            applied = None
        if applied != base + trace + edits:
            restore()
            wrong = apply(base + trace + edits)
            if wrong:
                print("\n".join(wrong))
                bad.append(name)
                applied = None
                continue
            applied = base + trace + edits
        for number, (case, texts) in enumerate(listed_cases):
            result = one_case(case, env, f"{name}-{number}")
            where = [f"{at}:" for at in [result.get("at"), *result.get("frames", [])] if at]

            def there(text):
                # "~text": the case printed it itself, run alone, before it fell.
                if text.startswith("~"):
                    return text[1:] in result.get("printed", "")
                if text.startswith("@"):
                    return any(text[1:] + ":" in one for one in where)
                return text in result.get("message", "")

            if isinstance(texts, AllOf):
                texts, said = tuple(texts), " and ".join(texts) if all(map(there, texts)) else None
            else:
                texts = (texts,) if isinstance(texts, str) else texts
                said = next((text for text in texts if there(text)), None)
            proven = bool(green.get(case) and result.get("failed") and said)
            stays = name in GAPS and bool(green.get(case) and result.get("passed"))
            report.append({"half": name, **{key: value for key, value in result.items() if key != "printed"}, "expected": list(texts), "proven": proven, "gap": stays})
            print(f"{'PROVEN' if proven else 'GAP, stays green' if stays else 'NOT PROVEN'}: {case}")
            print(f"  green with it: {green.get(case)}; red without it: {result.get('failed')}; expected text: {said!r}")
            if result.get("error"):
                print(result["error"])
            print(f"  at {result.get('at')} via {result.get('frames')}")
            if trace:
                print(f"  the client was asked {asked.get(case)} times with the protection, {result.get('asked')} without it")
            print("  " + result.get("message", "")[: 400 if proven else 2500].replace("\n", "\n  "), flush=True)
            if not proven and not stays:
                bad.append(name)
    restore()
    pathlib.Path(f"{logs}/report-{group}.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    proven = sum(one["proven"] for one in report)
    total = sum(len(one[1]) for one in halves.values())
    gaps = sum(one["gap"] for one in report)
    print(f"group {group}: {len(halves)} halves, {proven} of {total} case runs proven, {gaps} named gaps; not proven: {sorted(set(bad)) or 'none'}")
    return 1 if bad or proven + gaps != total else 0


if sys.argv[1] == "check":
    wrong = []
    for name, (group, _, edits, _) in HALVES.items():
        wrong += [f"{name}: {line}" for line in apply(BASE.get(group, []) + TRACED.get(name, []) + edits, texts={})]
    groups = {}
    for group, cases, _, _ in HALVES.values():
        count = groups.setdefault(group, [0, 0])
        count[0] += 1
        count[1] += len(cases)
    print("\n".join(wrong) or "every change applies exactly once")
    print("halves and case runs per group:", groups)
    sys.exit(1 if wrong else 0)
elif sys.argv[1] == "run":
    sys.exit(run(sys.argv[2], sys.argv[3]))
