"""The red halves of the ADE-985 probe: take one line out, run the case that holds it, judge."""

import json
import pathlib
import re
import subprocess
import sys

CORE = "crates/ade-core/src/"
DEPARTURE = CORE + "accounts/departure.rs"
RECOVERY = CORE + "pty/lifecycle/roles/recovery.rs"
GATES = CORE + "pty/lifecycle/gates.rs"
MOVES = CORE + "accounts/moves.rs"
DUTY = CORE + "supervisor/duty.rs"

ONLY_OTHER = "a_recovery_whose_only_other_account_was_left_waits_for_that_reset"
ENDED = "a_recovery_that_its_own_account_would_end_waits_for_the_left_one"
HOLD = "a_recovery_waits_past_the_reset_for_the_end_of_a_hold_on_the_left_account"
FAILBACK = "an_early_reset_gives_the_idle_failback_on_room_to_spare_a_quarter_of_an_hour_on"

LIB = "lib"
ADAPTER = "claude_adapter"
UI = "ui"

# Per half: where its cases run, the cases that have to be red, the lines it changes.
HALVES = {
    "no-before": (
        LIB,
        ["a_hand_move_does_not_go_by_room_that_was_read_before_the_leave"],
        [
            (
                DEPARTURE,
                "(!reading.incomplete && !before)",
                "(!reading.incomplete && !(before && left.is_none()))",
            )
        ],
    ),
    "no-answered": (
        LIB,
        ["a_hand_move_to_an_account_that_still_shows_no_room_says_that_it_was_checked"],
        [(DEPARTURE, "Ok(row.limit_failure.is_none()", "Ok(since == i64::MAX && row.limit_failure.is_none()")],
    ),
    "no-pass": (
        LIB,
        ["a_recovery_passes_over_the_account_left_on_a_limit_for_another_with_room"],
        [(RECOVERY, "excluded.extend(passed.into_iter().map(|(left, _)| left));", "drop(passed);")],
    ),
    "no-wait": (
        LIB,
        [ONLY_OTHER, HOLD, ENDED],
        [
            (
                RECOVERY,
                "first = first.into_iter().chain([(at, left)]).min();",
                "if at == i64::MIN {\n                        first = first.into_iter().chain([(at, left)]).min();\n                    }",
            )
        ],
    ),
    "no-signed-out": (
        LIB,
        ["a_recovery_does_not_wait_for_a_left_account_that_nobody_is_signed_in_to"],
        [
            (
                RECOVERY,
                "|| duty::signed_out(&db, &left).map_err(store_failure)?\n",
                "|| (duty::signed_out(&db, &left).map_err(store_failure)? && reset == i64::MIN)\n",
            )
        ],
    ),
    "no-hold": (
        LIB,
        [HOLD],
        [(RECOVERY, "held.map_or(reset, |hold| reset.max(hold.until))", "held.map_or(reset, |_| reset)")],
    ),
    "no-reading-wait": (
        LIB,
        ["a_reboot_starts_nobody_on_an_account_that_never_gave_a_number"],
        [
            (
                RECOVERY,
                '_ => return replace(wait("reading", recorded_reset, recorded_reset.is_some())),',
                "_ => {}",
            ),
            (
                RECOVERY,
                "LimitVerdict::Unknown => self.undated && service.undated_room(&account),",
                "LimitVerdict::Unknown => true,",
            ),
        ],
    ),
    "no-failback": (
        LIB,
        [FAILBACK],
        [
            (
                GATES,
                "early.map_err(store_failure)\n",
                "early.map_err(store_failure).map(|early| early && reset == i64::MIN)\n",
            )
        ],
    ),
    "no-quarter": (
        LIB,
        [FAILBACK],
        [(DEPARTURE, "left.saturating_add(EARLY_AFTER_MS)", "left.saturating_add(EARLY_AFTER_MS * 0)")],
    ),
    "no-kept": (
        LIB,
        ["an_early_reset_of_the_left_account_lets_the_one_kept_try_go_there"],
        [(DUTY, "if bound.reset <= now() {\n        return Ok(false);", "if bound.reset != i64::MIN {\n        return Ok(false);")],
    ),
    "no-hand": (
        ADAPTER,
        ["a_hand_move_to_the_account_left_on_a_limit_is_admitted_on_room_shown_now"],
        [
            (
                DEPARTURE,
                "By::Hand { since } => return Ok(since.is_none_or(|since| read_at >= since)),",
                "By::Hand { since } => return Ok(since.is_some_and(|since| since == i64::MIN)),",
            )
        ],
    ),
    "no-press": (
        LIB,
        ["a_hand_move_does_not_go_by_room_that_the_press_did_not_get"],
        [(MOVES, "By::Hand { since }\n", "By::Hand { since: None }\n")],
    ),
    "no-giveup": (
        LIB,
        ["a_recovery_that_its_own_account_would_end_waits_for_the_left_one"],
        [(RECOVERY, "if nobody && !matches!(", "if nobody && reset == i64::MIN && !matches!(")],
    ),
    "no-metered": (
        LIB,
        ["a_recovery_does_not_wait_for_a_left_account_whose_extra_charges_are_on"],
        [
            (
                RECOVERY,
                "|| crate::accounts::moves::metered_refusal(&row).is_some()",
                "|| (crate::accounts::moves::metered_refusal(&row).is_some() && reset == i64::MIN)",
            )
        ],
    ),
}

CARGO = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--no-fail-fast"]


def patch(path, old, new):
    file = pathlib.Path(path)
    text = file.read_text(encoding="utf-8")
    if text.count(old) != 1:
        sys.exit(f"{path}: {text.count(old)} of 1: {old[:80]!r}")
    file.write_text(text.replace(old, new), encoding="utf-8", newline="\n")


def command(half):
    where, red, _ = HALVES[half]
    if where == UI:
        return ["bun", "run", "test:ui", "ui/src/accounts/switch-line.test", "ui/src/core/moves.test",
                "--reporter=json", f"--outputFile={pathlib.Path.cwd()}/half-{half}.json"]
    target = ["--lib"] if where == LIB else ["--test", ADAPTER]
    return CARGO + target + ["--"] + red


def judge(half):
    where, red, _ = HALVES[half]
    if where == UI:
        report = json.loads(pathlib.Path(f"half-{half}.json").read_text(encoding="utf-8"))
        cases = [case for file in report["testResults"] for case in file["assertionResults"]]
        outcome = {case["title"]: case["status"] for case in cases}
        for case in cases:
            if case["status"] == "failed":
                print(f"{case['title']}: {case['failureMessages'][0][:600]}")
        failed = "failed"
    else:
        text = pathlib.Path(f"half-{half}.log").read_text(encoding="utf-8", errors="replace")
        outcome = dict(re.findall(r"(?m)^test (?:\S+::)?(\w+) \.\.\. (ok|FAILED)", text))
        failed = "FAILED"
    for name in red:
        print(f"expected red: {name}: {outcome.get(name)}")
    if any(outcome.get(name) != failed for name in red):
        sys.exit(f"half {half}: a case that has to be red is not")


action, half = sys.argv[1], sys.argv[2]
if action == "patch":
    for change in HALVES[half][2]:
        patch(*change)
elif action == "run":
    sys.exit(subprocess.run(command(half)).returncode)
elif action == "judge":
    judge(half)
elif action == "list":
    print(" ".join(HALVES))
