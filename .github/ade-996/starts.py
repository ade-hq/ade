"""Who starts an agent while a stop stands on its account, by case: python starts.py starts.txt"""
import collections
import sys

NAMED = """a_role_that_goes_on_within_the_minute_does_not_stand
standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it
questions_of_standing_agents_hold_a_start_back_for_one_interval
a_reading_that_comes_during_a_request_of_the_duty_lets_its_next_one_through
whatever_stands_in_the_way_at_the_role_holds_the_restart_back_alone
a_turn_that_the_client_begins_leaves_an_agent_where_its_person_stopped_it
the_plan_moves_an_agent_that_a_person_stopped_only_after_their_next_message
resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff
a_worker_resumed_beside_a_waiting_one_is_told_that_adehq_keeps_checking
stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff""".split()
cores = collections.defaultdict(list)
for line in open(sys.argv[1], encoding="utf-8"):
    core, _, thread, text = line.rstrip("\n").split("\t", 3)
    cores[core].append((thread, text))
asked = collections.Counter()
stood = collections.Counter()
wrong = 0
for lines in cores.values():
    case = next((text[5:] for _, text in lines if text.startswith("CASE ")), "?")
    short = case.replace("ipc::control::tests::", "")
    named = case.split("::")[-1] in NAMED
    started = {}
    last = None
    for thread, text in lines:
        if named and text != last:
            print(f"NAMED {short}: {text}")
        last = text
        if text.startswith("START "):
            started[thread] = text.split(" role ")[0]
        elif text.startswith("WOULD ASK"):
            start = started.get(thread, "no start on this thread")
            asked[short, start, text] += 1
            if "gates Pressed" not in text or not ("by Owner" in start or "by Phone" in start):
                wrong += 1
        elif text.startswith("LAUNCH ") and text.endswith("Some(true)"):
            stood[short, text.split(", role ")[0], text.split(", ")[-2]] += 1
print(f"CORES {len(cores)}, cases {len({lines[0][1] for lines in cores.values()})}")
for (case, start, text), times in sorted(asked.items()):
    print(f"ASKED {case}: {start}: {text} x{times}")
for (case, who, gates), times in sorted(stood.items()):
    print(f"LAUNCHED AT A STOP {case}: {who}, {gates} x{times}")
print(f"NOT A START OF A PERSON: {wrong}")
sys.exit(1 if wrong else 0)
