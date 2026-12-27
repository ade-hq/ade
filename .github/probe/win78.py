"""New cases of group 78 on Windows, each alone by its full name, three times. Never merged."""
import subprocess, sys, time

CASES = """
a_hand_move_to_an_account_that_still_shows_no_room_says_that_it_was_checked
a_recovery_passes_over_the_account_left_on_a_limit_for_another_with_room
a_recovery_whose_only_other_account_was_left_waits_for_that_reset
a_recovery_does_not_wait_for_a_left_account_that_nobody_is_signed_in_to
a_recovery_does_not_wait_for_a_left_account_whose_extra_charges_are_on
a_recovery_that_its_own_account_would_end_waits_for_the_left_one
a_recovery_waits_past_the_reset_for_the_end_of_a_hold_on_the_left_account
a_reboot_starts_nobody_on_an_account_that_never_gave_a_number
an_early_reset_gives_the_idle_failback_on_room_to_spare_a_quarter_of_an_hour_on
a_hand_move_does_not_go_by_room_that_was_read_before_the_leave
a_hand_move_does_not_go_by_room_that_the_press_did_not_get
a_leads_task_starts_no_session_that_was_only_brought_back_where_another_payer_is_named
a_leads_task_waits_for_the_persons_yes_where_the_settings_name_another_payer
a_stop_that_arrives_before_the_record_uses_the_recorded_mail_count
a_stop_counts_a_letter_when_the_claim_drops_without_a_record
a_stop_answers_with_the_letter_when_the_claim_outlasts_the_bound
a_stop_after_the_record_needs_no_delivery_wait
download_log_reports_http_status
download_log_reports_interrupted_body
download_log_reports_wrong_announced_size
download_log_omits_url_query
""".split()
ROUNDS = 3
CARGO = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib", "--"]


def run(arguments):
    done = subprocess.run(CARGO + arguments, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return done.returncode, done.stdout.decode("utf-8", "replace")


def main():
    code, listed = run(["--list"])
    if code:
        print(listed[-8000:])
        return 1
    names = [line[: -len(": test")] for line in listed.split("\n") if line.rstrip().endswith(": test")]
    names = [line.rstrip() for line in names]
    bad = []
    for case in CASES:
        found = [name for name in names if name.split("::")[-1] == case]
        if len(found) != 1:
            print(f"== {case}: {len(found)} cases of this name on this system")
            bad.append(case)
            continue
        print(f"== {found[0]}", flush=True)
        for number in range(1, ROUNDS + 1):
            began = time.monotonic()
            code, text = run(["--exact", found[0], "--nocapture"])
            passed = code == 0 and "test result: ok. 1 passed" in text
            print(f"{'PASS' if passed else 'RED'} round {number} of {ROUNDS}, {time.monotonic() - began:.1f} s: {case}", flush=True)
            if not passed:
                bad.append(case)
                lines = text.split("\n")
                for at, line in enumerate(lines):
                    if line.startswith("thread '") and "panicked at" in line:
                        print("\n".join(one[:600] for one in lines[at : at + 5]))
    print(f"{len(CASES)} cases, {ROUNDS} rounds each, red or missing: {sorted(set(bad)) or 'none'}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main())
