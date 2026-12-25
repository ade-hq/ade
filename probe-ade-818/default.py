"""The model that the form's default row stands for (ADE-853): which of the client's answers
follow the account's settings.json, held against the model the client really asks the service for.
The client alone, not through the core."""
import json
import os

from claude import ARGS, INIT, LIST, MAIN, Folder, install
from common import clear_seen, converse, head, inside, mode, run, seen, show

SETTINGS = {"type": "control_request", "request_id": "settings", "request": {"subtype": "get_settings"}}
# ADE's switches, but the account's own settings file is read.
USER = [("user" if flag == "" and ARGS[i - 1] == "--setting-sources" else flag) for i, flag in enumerate(ARGS)]


def told(folder, binary, args):
    result = folder.ask(binary, [LIST, INIT, SETTINGS], args=args)
    out = {}
    for name, (_, response) in result["answers"].items():
        inner = response.get("response") or {}
        if response.get("subtype") != "success":
            out[name] = response.get("error", "")[:200]
        elif name == "settings":
            out[name] = {"applied": inner.get("applied"),
                         "effective model": (inner.get("effective") or {}).get("model"),
                         "keys": sorted(inner)}
        else:
            models = inner.get("models") or []
            out[name] = {"default": next(({k: m.get(k) for k in ("resolvedModel", "displayName", "description")}
                                          for m in models if m.get("value") == "default"), None),
                         "values": [m.get("value") for m in models]}
    return out


def asked(folder, binary):
    """The model of the one turn the client tries, with no switch of ADE and no --model."""
    clear_seen()
    result = run(inside(folder.env(), [binary, "--print", "say ok"]), folder.cwd, limit=60)
    models = [e.get("model") for e in seen() if str(e.get("path", "")).startswith("/v1/messages")]
    return {"requested": models[:4], "code": result["code"]}


def main():
    mode()
    binary = install(MAIN)
    cases = {
        "nothing set": {},
        "model haiku": {"model": "haiku"},
        "model sonnet": {"model": "sonnet"},
        "model by its full name": {"model": "claude-haiku-4-5"},
        "env ANTHROPIC_MODEL": {"env": {"ANTHROPIC_MODEL": "haiku"}},
        "model that does not exist": {"model": "probe-nothing"},
        "availableModels haiku": {"availableModels": ["haiku"]},
    }
    for plan in ("max", "pro"):
        for number, (title, settings) in enumerate(cases.items()):
            head(f"{plan}, the account's settings.json: {title} {json.dumps(settings)}")
            folder = Folder(f"{plan}-s{number}", plan=plan)
            folder.write("settings.json", settings)
            show("ADE's switches", told(folder, binary, ARGS))
            show("the same, but --setting-sources user", told(folder, binary, USER))
            show("a turn", asked(folder, binary))

    for title, name in (("a project's settings.json", "settings.json"),
                        ("a project's settings.local.json", "settings.local.json")):
        head(f"account says haiku, {title} says sonnet")
        folder = Folder(f"max-p-{name}")
        folder.write("settings.json", {"model": "haiku"})
        os.mkdir(os.path.join(folder.cwd, ".claude"))
        with open(os.path.join(folder.cwd, ".claude", name), "w") as file:
            json.dump({"model": "sonnet"}, file)
        show("a turn", asked(folder, binary))

    head("what reading the account's settings would run: apiKeyHelper")
    for title, args in (("ADE's switches", ARGS), ("--setting-sources user", USER)):
        folder = Folder("max-k")
        mark = os.path.join(folder.base, "helper-ran")
        folder.write("settings.json", {"apiKeyHelper": f"touch {mark}; echo not-a-key"})
        show(title, told(folder, binary, args).get("list", {}))
        show("the helper ran", os.path.exists(mark))


main()
