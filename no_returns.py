# Probe only: the cases that return on Windows because nobody was asked there run there too.
import re
at = "crates/ade-core/src/ipc/control/tests/account_plan/"
block = re.compile(r"    if ade_platform::host_os\(\) == ade_platform::HostOs::Windows \{\n(?:        //[^\n]*\n)*        return;\n    \}\n")
name = re.compile(r"async fn (\w+)\(")
probe = re.compile(r"    // Windows [^\n]*\n    if !has_a_probe\(\) \{\n        return;\n    \}\n")
for file, block, wanted in (("paid_sign_in/unpressed.rs", block, 15), ("standing/limit_move.rs", probe, 2)):
    text = open(at + file, newline="").read()
    for found in block.finditer(text):
        print("RUNS ON WINDOWS NOW:", file, name.findall(text[: found.start()])[-1])
    text, count = block.subn("", text)
    assert count == wanted, (file, count)
    if "unpressed" in file:
        arm = re.compile(r"        // Claude Code is never asked there[^\n]*\n        AccountClient::ClaudeCode if [^\n]*\n            &\[Now::ProjectKey, Now::Plan\]\n        \}\n")
        text, count = arm.subn("", text)
        assert count == 1
        print("RUNS ON WINDOWS NOW: events() with every row")
    open(at + file, "w", newline="").write(text)
