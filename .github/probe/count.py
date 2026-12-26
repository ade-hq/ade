"""Probe only, never merged: a whole pass of the recovery is awaited before an episode is read."""
import pathlib
import re

SRC = pathlib.Path("crates/ade-core/src")
STANDING = SRC / "ipc/control/tests/account_plan/standing"

CASES = {
    "stopped_work/own_stops.rs": [
        "comes_back_after_the_reset",
        "an_agent_stopped_by_order_during_a_move_stays_down_after_the_reset",
    ],
    "stopped_work/orderly_stop.rs": [
        "an_agent_that_a_duty_brings_back_is_told_once_as_one_that_goes_on",
    ],
    "stopped_work/own_stops/after_a_try.rs": [
        "an_agent_whose_account_left_the_plan_is_not_tried",
    ],
    "stopped_work/own_stops/announced_reset.rs": [
        "a_pause_after_the_failed_try_leaves_the_start_asked_for",
        "a_limit_without_a_new_time_gets_no_other_try",
        "a_limit_without_any_time_is_not_tried",
    ],
    "resumed.rs": [
        "a_restart_of_the_core_leaves_an_agent_that_a_person_stopped_at_its_limit",
    ],
}

# Word for word the helper of 954a216e, which goes into ADE-911.
HELPER = """/// The recovery opens an episode in a pass of its own, which a look at the limits does not wait for.
/// One pass runs at a time, so the first of the next two is over once the second has begun.
async fn a_whole_pass(core: &Core) {
    let service = core.service();
    let begun = service.recovery.passes_begun();
    wait("a whole pass of the recovery", || {
        (service.recovery.passes_begun() >= begun + 2).then_some(())
    })
    .await;
}

"""


def read(path):
    return path.read_text(encoding="utf-8")


def write(path, text):
    path.write_text(text, encoding="utf-8", newline="")


def once(text, old, new):
    assert text.count(old) == 1, (old, text.count(old))
    return text.replace(old, new)


def counter():
    path = SRC / "supervisor/duty.rs"
    text = read(path)
    if "fn passes_begun" in text:
        print("the counter of passes is there")
        return
    text = once(
        text,
        "    running: Mutex<()>,\n",
        "    running: Mutex<()>,\n"
        "    #[cfg(test)]\n"
        "    passes: std::sync::atomic::AtomicU64,\n",
    )
    text = once(
        text,
        "            running: Mutex::new(()),\n",
        "            running: Mutex::new(()),\n"
        "            #[cfg(test)]\n"
        "            passes: std::sync::atomic::AtomicU64::default(),\n",
    )
    text = once(
        text,
        "    #[cfg(test)]\n    pub(crate) fn try_writer(",
        "    #[cfg(test)]\n"
        "    pub(crate) fn passes_begun(&self) -> u64 {\n"
        "        self.passes.load(Ordering::Acquire)\n"
        "    }\n\n"
        "    #[cfg(test)]\n    pub(crate) fn try_writer(",
    )
    text = once(
        text,
        "    let Some(store) = service.store_handle() else {\n"
        "        return;\n"
        "    };\n"
        "    service\n"
        "        .recovery\n"
        "        .taken\n",
        "    let Some(store) = service.store_handle() else {\n"
        "        return;\n"
        "    };\n"
        "    #[cfg(test)]\n"
        "    service.recovery.passes.fetch_add(1, Ordering::AcqRel);\n"
        "    service\n"
        "        .recovery\n"
        "        .taken\n",
    )
    write(path, text)
    print("the counter of passes added")


def helper():
    # own_stops.rs has it from 954a216e; main gets it there. orderly_stop.rs and resumed.rs do not
    # see that module, so standing.rs gets the same text for them.
    path = STANDING / "stopped_work/own_stops.rs"
    text = read(path)
    if "async fn a_whole_pass(" not in text:
        anchor = "/// Event: the same with the recovery after a reset on."
        write(path, once(text, anchor, HELPER + anchor))
        print("own_stops.rs: the helper added")
    else:
        print("own_stops.rs: the helper is there")
    path = STANDING.with_suffix(".rs")
    text = read(path)
    found = re.search(r"^async fn two_looks\(.*?^\}\n", text, re.M | re.S)
    assert found
    write(path, text[: found.end()] + "\n" + HELPER.rstrip("\n") + "\n" + text[found.end() :])


def cases():
    for file, names in CASES.items():
        path = STANDING / file
        if not path.exists():
            for name in names:
                print(f"NOT HERE: {name}")
            continue
        text = read(path)
        for name in names:
            found = re.search(r"^(?:async )?fn " + name + r"\(.*?^\}$", text, re.M | re.S)
            if not found:
                print(f"NOT HERE: {name}")
                continue
            body, added = re.subn(
                r"^( *)two_looks\((.*)\)\.await;$(?!\n *a_whole_pass\()",
                r"\g<0>\n\1a_whole_pass(\2).await;",
                found.group(0),
                flags=re.M,
            )
            there = body.count("a_whole_pass(")
            assert there == len(re.findall(r"\btwo_looks\(", body)), name
            print(f"{name}: {there} whole passes awaited, {added} added here")
            text = text[: found.start()] + body + text[found.end() :]
        write(path, text)


counter()
helper()
cases()
