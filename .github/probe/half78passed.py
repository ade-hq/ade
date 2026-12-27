"""The red half of 9b3be9145 (group 78): a passed date given again. Linux. Never merged.

The case passes with the condition and fails at its own new assert without `!passed`, in one job.
"""
import os, pathlib, subprocess, sys

FILE = pathlib.Path("crates/ade-core/src/agents/standing.rs")
NAME = "agents::standing::tests::a_window_used_up_after_a_refused_go_is_asked_about_from_its_reset"
CONDITION = "if reset != self.full_until && !passed {"
# `passed` stays read, so the build without the protection has no new warning.
WITHOUT = "if reset != self.full_until && !(passed && false) {"
MESSAGE = "assertion failed: !standing.look(Some(&repeated), RESET + 8)"


def run():
    command = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib", "--", "--exact", NAME]
    done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=os.environ)
    text = done.stdout.decode("utf-8", "replace")
    print(text[-3000:], flush=True)
    return text


def main():
    source = FILE.read_text(encoding="utf-8")
    assert source.count(CONDITION) == 1, "the condition is not there once"
    held = "1 passed; 0 failed" in run()
    FILE.write_text(source.replace(CONDITION, WITHOUT), encoding="utf-8", newline="\n")
    try:
        text = run()
    finally:
        FILE.write_text(source, encoding="utf-8", newline="\n")
    red = "0 passed; 1 failed" in text and MESSAGE in text
    print(f"9b3be9145: green with the condition: {held}; red at its own assert without it: {red}")
    return 0 if held and red else 1


if __name__ == "__main__":
    sys.exit(main())
