"""OpenCode 2 alone (not through the core), in data folders of its own that have never been used:
where does `opencode-go/<id>` go, and what does `models` list there? No sign-in: the key is a word."""
import json
import os
import tempfile

from common import (PATH, WORK, clear_seen, diff, head, inside, mode, requests, run, show, snapshot,
                    STAND)


class Roots:
    def __init__(self):
        self.base = tempfile.mkdtemp(dir=WORK, prefix="oc-")
        self.cwd = os.path.join(self.base, "empty")
        os.mkdir(self.cwd)

    def env(self, **more):
        roots = {f"XDG_{name}_HOME": os.path.join(self.base, name.lower())
                 for name in ("CONFIG", "DATA", "STATE", "CACHE")}
        return {"PATH": PATH, "HOME": os.path.join(self.base, "home"), "LANG": "C.UTF-8",
                "OPENCODE_DISABLE_AUTOUPDATE": "1",
                "NODE_EXTRA_CA_CERTS": os.path.join(STAND, "authority.crt"), **roots, **more}


def one(title, version, roots, args, lines=60, **env):
    binary = os.path.join(WORK, "oc-bin", version, "opencode")
    head(f"{version} {title}: opencode {' '.join(args)}")
    clear_seen()
    before = snapshot(roots.base)
    result = run(inside(roots.env(**env), [binary, *args]), roots.cwd, limit=60)
    out = result["stdout"].splitlines()
    ours = [line for line in out if line.startswith(("opencode/", "opencode-go/"))]
    show("result", {"code": result["code"], "s": result["s"], "stderr": result["stderr"][-600:],
                    "lines": len(out), "opencode": len([x for x in ours if x.startswith("opencode/")]),
                    "opencode-go": len([x for x in ours if x.startswith("opencode-go/")])})
    print("\n".join(out[:lines]))
    after = diff(before, snapshot(roots.base), roots.base)
    show("folder", {name: (len(value), value[:25]) for name, value in after.items()})
    for line in requests()[:30]:
        print("    " + line)


def main():
    mode()
    with open(os.path.join(STAND, "api.json")) as file:
        catalogue = json.load(file)
    models = catalogue["opencode-go"]["models"]
    live = sorted(k for k, v in models.items() if v.get("status") != "deprecated")
    plain = next(k for k in live if not (models[k].get("provider") or {}).get("npm"))
    other = next((k for k in live if (models[k].get("provider") or {}).get("npm")), plain)
    show("picked", [plain, other])
    key = {"OPENCODE_API_KEY": "not-a-key"}
    for version in ("2.4.1", "2.5.1"):
        one("help", version, Roots(), ["run", "--help"])
        one("no sign-in, no key", version, Roots(), ["models", "--standalone"])
        keyed = Roots()
        one("a made-up key", version, keyed, ["models", "--standalone"], lines=200, **key)
        for model in (f"opencode-go/{plain}", f"opencode-go/{other}"):
            one("a made-up key", version, Roots(), ["run", "--standalone", "-m", model, "say ok"], **key)
        one("no key", version, Roots(), ["run", "--standalone", "-m", f"opencode-go/{plain}", "say ok"])


main()
