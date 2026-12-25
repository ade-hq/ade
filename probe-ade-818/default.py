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
    both = {"model": "sonnet", "env": {"ANTHROPIC_MODEL": "haiku"}}
    for title, settings, shell, project in (
        ("model sonnet and env.ANTHROPIC_MODEL haiku", both, None, None),
        ("model sonnet, ANTHROPIC_MODEL haiku in the launch environment", {"model": "sonnet"}, "haiku", None),
        ("env.ANTHROPIC_MODEL haiku, the project's model sonnet", {"env": {"ANTHROPIC_MODEL": "haiku"}}, None,
         {"model": "sonnet"}),
        ("env.ANTHROPIC_MODEL haiku, fable in the launch environment", {"env": {"ANTHROPIC_MODEL": "haiku"}},
         "fable", None),
        ("an empty model", {"model": ""}, None, None),
        ("model opusplan", {"model": "opusplan"}, None, None),
    ):
        head(title)
        folder = Folder("max-" + str(abs(hash(title)))[:6])
        folder.write("settings.json", settings)
        if project:
            os.mkdir(os.path.join(folder.cwd, ".claude"))
            with open(os.path.join(folder.cwd, ".claude", "settings.json"), "w") as file:
                json.dump(project, file)
        if shell:
            plain = folder.env
            folder.env = lambda plain=plain, shell=shell: plain() | {"ANTHROPIC_MODEL": shell}
        show("a turn", asked(folder, binary))

main()
