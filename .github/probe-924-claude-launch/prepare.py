"""Point the CI-only client and enrollment checks at the loopback stand-in."""
import subprocess
import sys
from pathlib import Path


def original(file):
    return subprocess.check_output(["git", "show", f"HEAD:{file}"], text=True)


def replace_once(source, old, new):
    assert source.count(old) == 1
    return source.replace(old, new)


mode = sys.argv[1]
assert mode in ("pinned", "control", "codex")
base = "crates/ade-core/src"
billing = f"{base}/accounts/billing_route.rs"
catalogue = f"{base}/accounts/model_catalog/anthropic.rs"
launch = f"{base}/agents/claude/launch.rs"
if mode == "codex":
    catalogue = f"{base}/accounts/model_catalog/openai.rs"
    files = {
        billing: replace_once(
            original(billing),
            '("base_url".into(), "https://api.openai.com/v1".into()),',
            '("base_url".into(), "http://127.0.0.1:47124/v1".into()),',
        ),
        catalogue: replace_once(
            original(catalogue),
            'pub(super) const ENDPOINT: &str = "https://api.openai.com/v1/models";',
            'pub(super) const ENDPOINT: &str = "http://127.0.0.1:47124/v1/models";',
        ),
    }
else:
    files = {
        billing: replace_once(
            original(billing),
            'const CLAUDE_ORIGIN: &str = "https://api.anthropic.com";',
            'const CLAUDE_ORIGIN: &str = "http://127.0.0.1:47124";',
        ),
        catalogue: replace_once(
            original(catalogue),
            'pub(super) const ENDPOINT: &str = "https://api.anthropic.com/v1/models";',
            'pub(super) const ENDPOINT: &str = "http://127.0.0.1:47124/v1/models";',
        ),
    }
if mode == "control":
    files[launch] = replace_once(
        original(launch),
        '        for (name, value) in billing_route::claude_owned_key_pin() {\n'
        '            settings["env"][name] = json!(value);\n'
        '        }\n',
        "",
    )
    files[billing] = replace_once(
        files[billing],
        "            for name in claude_names() {\n"
        "                env.remove(OsStr::new(name));\n"
        "            }\n",
        "            for name in claude_names() {\n"
        "                if name == CLAUDE_ADDRESS\n"
        '                    && env.get(OsStr::new(name)) == Some(OsStr::new("http://127.0.0.1:47125"))\n'
        "                {\n"
        "                    continue;\n"
        "                }\n"
        "                env.remove(OsStr::new(name));\n"
        "            }\n",
    )
for file, content in files.items():
    Path(file).write_text(content)
expected = sorted(files)
actual = sorted(subprocess.check_output(["git", "diff", "--name-only"], text=True).splitlines())
assert actual == expected, (actual, expected)
subprocess.run(["git", "diff", "--check"], check=True)
print(f"{mode}: replaced exactly two vendor origins for loopback enrollment and launch")
if mode == "control":
    print("control: removed the generation pin; the inherited row alone keeps its alternate")
