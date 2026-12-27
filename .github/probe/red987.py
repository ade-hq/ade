"""Probe ADE-987: takes one part of the mend out, or puts the changed old cases on main's product."""

import pathlib
import re
import sys

STANDING = "crates/ade-core/src/agents/standing.rs"
PTY = "crates/ade-core/src/pty/standing.rs"


def patch(path, old, new):
    file = pathlib.Path(path)
    text = file.read_text(encoding="utf-8")
    assert text.count(old) == 1, (path, old[:80], text.count(old))
    file.write_text(text.replace(old, new), encoding="utf-8", newline="\n")


def function(text, name):
    """A case of the branch with its attribute and doc comment."""
    at = text.index(f"    fn {name}() {{")
    start = text.rindex("\n\n", 0, at) + 2
    end = text.index("\n    }\n", at) + len("\n    }\n")
    return text[start:end]


ONCE = "room_is_gone_on_for_once_until_a_turn_ends_well"
DIALOGUE = "a_dialogue_gets_one_line_for_room_until_a_turn_ends_well"
CODEX = "a_done_codex_turn_lifts_the_mark_past_the_cut_one"
# Per part: the cases that have to be red, and those that have to be green.
ROOM_NOTICE = "a_wait_after_room_says_room_and_not_a_reset"
NOTICE = "crates/ade-core/src/notifications/waiting.rs"
ENDED = "crates/ade-core/src/tasks/ended.rs"
UNTIL = "room_before_the_named_reset_is_never_told_as_the_reset"
CASE_FILE = "crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/after_reset.rs"
STANDING_UNIT = "a_window_used_up_after_a_refused_go_is_asked_about_from_its_reset"
EXPECTED = {
    "no-reask": (
        [
            "an_answer_that_proves_nothing_is_asked_for_again_until_the_end",
            "an_answer_that_proves_nothing_is_asked_for_again",
        ],
        [],
    ),
    "no-wait": (
        [STANDING_UNIT, "the_reset_of_a_window_used_up_after_a_refused_go_is_asked_about"],
        [],
    ),
    "no-guard": ([STANDING_UNIT], []),
    "no-until-undated": (["room_before_the_named_reset_is_never_told_as_the_reset"], []),
    "no-until": (
        [
            UNTIL,
            "a_restart_of_adehq_tells_nobody_again_of_an_agent_that_stands_at_the_same_limit",
            "an_agent_that_a_person_starts_again_at_the_same_limit_is_told_next_after_its_reset",
        ],
        [],
    ),
    "no-notice": ([ROOM_NOTICE], []),
    "no-refused": ([ROOM_NOTICE], []),
    "no-turn": ([ONCE, DIALOGUE, CODEX], []),
    "no-done-at": ([CODEX], []),
    "main": (
        [
            "room_in_the_accounts_own_answer_ends_a_limit_that_awaits_nothing",
            "room_before_the_awaited_reset_ends_the_limit",
        ],
        [
            "a_reading_that_failed_or_came_before_the_reset_is_no_proof",
            "a_limit_without_a_used_up_window_or_a_date_has_nothing_to_prove",
        ],
    ),
}


def judge(half, log):
    text = pathlib.Path(log).read_text(encoding="utf-8", errors="replace")
    if "test result:" not in text:
        sys.exit(f"half {half}: no test ran, so it did not compile or did not start")
    outcome = dict(re.findall(r"(?m)^test (?:\S+::)?(\w+) \.\.\. (ok|FAILED)", text))
    red, green = EXPECTED[half]
    for name in red:
        print(f"expected red: {name}: {outcome.get(name)}")
    for name in green:
        print(f"expected green: {name}: {outcome.get(name)}")
    others = [n for n, o in outcome.items() if o == "FAILED" and n not in red]
    print(f"other red: {others}")
    if not any(outcome.get(name) == "FAILED" for name in red):
        sys.exit(f"half {half}: none of its named cases is red")
    if any(outcome.get(name) != "ok" for name in green):
        sys.exit(f"half {half}: a case that has to be green is not")


half = sys.argv[1]
if half == "judge":
    judge(sys.argv[2], sys.argv[3])
elif half == "no-notice":
    patch(
        NOTICE,
        "WaitReason::LimitReset if wait.by_room => Self::LimitRoom,",
        "WaitReason::LimitReset if wait.by_room && false => Self::LimitRoom,",
    )
elif half == "no-reask":
    patch(
        STANDING,
        "self.nothing_awaited |= full.is_some_and(|(reading, _)| used_up_reset(reading).is_none());",
        "self.nothing_awaited |= own.is_some() && full.map_or(true, |_| true);",
    )
elif half == "no-wait":
    patch(
        STANDING,
        "return self.refused_again() && self.full_until.is_some() && self.may_ask(at);",
        "return self.refused_again() && self.full_until.is_some() && self.may_ask(at) && false;",
    )
elif half == "no-guard":
    patch(
        STANDING,
        "        if self.refused_again() {\n            return;\n        }",
        "        if self.refused_again() && false {\n            return;\n        }",
    )
elif half == "no-refused":
    arm = "wait.obstacle == Some(RestartObstacle::LimitRefusedAgain)"
    patch(NOTICE, arm + " => {", arm + " && false => {")
elif half == "no-until-undated":
    patch(
        ENDED,
        "Some(reset) if !self.asked.by_room => Some(reset.at),",
        "Some(reset) if !self.asked.by_room || true => Some(reset.at),",
    )
    start = "async fn room_before_the_named_reset_is_never_told_as_the_reset() {\n    for named in "
    patch(CASE_FILE, start + "[true, false] {", start + "[false] {")
elif half == "no-until":
    patch(
        ENDED,
        "Some(reset) if !self.asked.by_room => Some(reset.at),",
        "Some(reset) if !self.asked.by_room || true => Some(reset.at),",
    )
elif half == "no-mark":
    patch(PTY, "one.spent |= spent;", "one.spent |= spent && false;")
elif half == "no-turn":
    patch(
        PTY,
        "if ended.is_some_and(|end| end > at) {",
        "if ended.is_some_and(|end| end > at && false) {",
    )
elif half == "no-done-at":
    patch(PTY, ".and_then(|one| one.ended_well_at());", ".and_then(|one| one.read_through());")
elif half == "main":
    # The tree is main's; sys.argv[2] is the branch's standing.rs.
    branch = pathlib.Path(sys.argv[2]).read_text(encoding="utf-8")
    patch(
        STANDING,
        "        let early = five_hour(RESET - 1, 0, None);\n",
        '        let early = reading(\n            ClaudeStatusline,\n            RESET - 1,\n            vec![window("five_hour", 0, None)],\n        );\n',
    )
    old = function(
        pathlib.Path(STANDING).read_text(encoding="utf-8"),
        "a_limit_without_a_used_up_window_or_a_date_has_nothing_to_prove",
    )
    new = "".join(
        function(branch, name)
        for name in (
            "a_limit_without_a_used_up_window_or_a_date_has_nothing_to_prove",
            "room_in_the_accounts_own_answer_ends_a_limit_that_awaits_nothing",
            "room_before_the_awaited_reset_ends_the_limit",
        )
    )
    # Each case ends with its own brace; the blank lines between them go back in.
    new = new.replace("\n    }\n    ///", "\n    }\n\n    ///").replace(
        "\n    }\n    #[test]", "\n    }\n\n    #[test]"
    )
    patch(STANDING, old, new)
else:
    sys.exit(f"no such half: {half}")
