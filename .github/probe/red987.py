"""Probe ADE-987: takes one part of the mend out, or puts the changed old cases on main's product."""

import pathlib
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


half = sys.argv[1]
if half == "no-mark":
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
