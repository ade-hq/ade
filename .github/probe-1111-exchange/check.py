"""Run and count the stand-in cases. Each control omits one part of the fix."""
import os
from pathlib import Path
import subprocess
import sys

GATEWAY = Path("crates/ade-core/src/gateway")
EXCHANGE = GATEWAY / "exchange.rs"
REQUEST = GATEWAY / "exchange/request.rs"
READER = Path("crates/ade-core/src/store/spending/reader.rs")
SUITE = "gateway::exchange::tests::"
LEDGER = "store::claude::tests::spending_reader::"
POOL = Path("crates/ade-core/src/tasks/independence.rs")
POOL_UNIT = ("tasks::independence::tests::"
             "a_pool_with_a_restored_and_a_replaced_key_shows_both_as_key_spending_off")
POOL_ROAD = ("ipc::control::tests::return_dispatch::same_maker::"
             "a_restored_and_a_replaced_key_do_not_hide_a_usable_account_from_the_reviewer_pool")
HELD = ("ipc::control::tests::account_plan::codex_task_hook_wait::"
        "a_held_codex_start_on_a_linked_key_stops_when_its_spending_is_switched_off")
MAPPED = """        Some("key_spending_off" | "key_spending_restored" | "key_spending_replaced") => {
            KeySpendingOff
        }"""
UNMAPPED = '        Some("key_spending_off") => KeySpendingOff,'
DISCONNECT = """        let upstream = self.clone();"""
CONNECT = "let not_sent = error.is_connect() || error.is_builder();"
OPTIONS = """else if !transport_field(name, model.provider) {
                // Unknown options can change rendered input, billing or execution.
                return Err(Failure::UnsupportedOption);"""
TYPED = '        Some("item_reference") => Err(Failure::UnsupportedInput),'

CONTROLS = [
    (SUITE + "ten_connect_failures_leave_room_for_the_next_full_request", EXCHANGE,
     CONNECT, "let not_sent = (error.is_connect() || error.is_builder()) && false;", "NotSent"),
    (SUITE + "exact_replay_of_reasoning_and_an_image_prices_only_the_new_text_without_a_counter",
     EXCHANGE, "prepared.countable(replayed)", "prepared.countable(replayed.filter(|_| false))",
     "already counted replay went to the counter"),
    (SUITE + "tool_arguments_are_data_and_vendor_content_is_still_screened", REQUEST,
     TYPED,
     '        Some("tool_use") if !value["input"]["file_id"].is_null() => Err(Failure::UnsupportedInput),\n' + TYPED,
     "tool arguments refused"),
    (SUITE + "request_refusals_name_the_option_tool_and_unavailable_price_separately", REQUEST,
     OPTIONS, OPTIONS.replace("Failure::UnsupportedOption", "Failure::TooLarge"),
     "UnsupportedOption"),
    (SUITE + "a_rejection_forwards_only_a_valid_retry_delay_header", EXCHANGE,
     "valid_retry_after(response.headers()).map(str::to_owned)",
     "valid_retry_after(response.headers()).filter(|_| false).map(str::to_owned)",
     "assertion"),
    (SUITE + "dropping_the_connection_future_still_settles_the_received_answer", EXCHANGE,
     DISCONNECT, "", "dropping the downstream left the reservation unsettled"),
    (POOL_UNIT, POOL, MAPPED, UNMAPPED, "a key without spending refused the whole pool"),
    (POOL_ROAD, POOL, MAPPED, UNMAPPED, "key_spending_re"),
    (LEDGER + "gateway_and_transcript_observations_charge_the_same_answer_once", READER,
     """CASE WHEN json_extract(launch, '$.spending_gateway') IS NOT 1
                             THEN json_extract(launch, '$.spending_profile') END""",
     "json_extract(launch, '$.spending_profile')", "spent: 20"),
]


def test(name, *, exact=True):
    env = {**os.environ, "CARGO_TERM_COLOR": "never"}
    return subprocess.run(
        ["cargo", "test", "--locked", "-p", "ade-core", "--lib", name]
        + (["--", "--exact"] if exact else []),
        check=False, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env,
    )


def run(name, *, expected=""):
    result = test(name)
    print(result.stdout, end="", flush=True)
    if expected:
        assert result.returncode != 0 and "running 1 test" in result.stdout
        assert "0 passed; 1 failed" in result.stdout and expected in result.stdout, name
    else:
        assert result.returncode == 0 and "1 passed; 0 failed" in result.stdout, name


if sys.argv[1] == "candidate":
    result = test(SUITE, exact=False)
    print(result.stdout, end="", flush=True)
    assert result.returncode == 0 and "14 passed; 0 failed" in result.stdout
    run(CONTROLS[-1][0])
    for name in (POOL_UNIT, POOL_ROAD, HELD):
        run(name)
else:
    for name, path, old, new, expected in CONTROLS:
        source = path.read_bytes()
        text = source.decode()
        assert text.count(old) == 1, name
        if old == DISCONNECT:
            end = "        task.await.map_err(|_| Failure::Unavailable)?"
            start = text.index(old)
            stop = text.index(end, start) + len(end)
            modified = text[:start] + """        self.send_booked(store, &attempt, settlement, prepared.body, key, writer)
            .await""" + text[stop:]
        else:
            modified = text.replace(old, new)
        try:
            path.write_bytes(modified.encode())
            run(name, expected=expected)
        finally:
            path.write_bytes(source)
