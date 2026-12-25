"""Claude Code's control request `list_models`, asked as ADE asks for the limits (claude_usage.rs):
the same switches and the same short environment. The client alone, not through the core."""
import json
import os
import shutil
import subprocess
import tempfile
import time

from common import (PATH, WORK, clear_seen, converse, diff, head, inside, mode, requests, seen,
                    show, snapshot, STAND)

ARGS = ["--safe-mode", "--setting-sources", "", "--settings", '{"disableAllHooks":true}',
        "--strict-mcp-config", "--tools", "", "--print", "--output-format", "stream-json",
        "--verbose", "--no-session-persistence", "--input-format", "stream-json"]
PLAIN_ARGS = ["--print", "--output-format", "stream-json", "--verbose", "--input-format",
              "stream-json"]
LIST = {"type": "control_request", "request_id": "list", "request": {"subtype": "list_models"}}
USAGE = {"type": "control_request", "request_id": "usage",
         "request": {"subtype": "get_usage", "skip_behaviors": True}}
INIT = {"type": "control_request", "request_id": "init", "request": {"subtype": "initialize"}}
MAIN = "2.1.358"


def install(version):
    folder = os.path.join(WORK, "v", version)
    binary = os.path.join(folder, "node_modules", ".bin", "claude")
    if not os.path.exists(binary):
        done = subprocess.run(["npm", "install", "--prefix", folder, "--no-audit", "--no-fund",
                               f"@anthropic-ai/claude-code@{version}"], capture_output=True, text=True)
        if done.returncode or not os.path.exists(binary):
            raise RuntimeError(f"npm install {version}: {done.stderr[-400:]}")
    return binary


class Folder:
    """One account: a HOME, a CLAUDE_CONFIG_DIR and an empty working folder."""

    def __init__(self, word=None, lasts=86400, plan="max"):
        self.base = tempfile.mkdtemp(dir=WORK, prefix="account-")
        self.home = os.path.join(self.base, "home")
        self.config = os.path.join(self.base, "config")
        self.cwd = os.path.join(self.base, "empty")
        for folder in (self.home, self.config, self.cwd):
            os.mkdir(folder)
        self.word = word
        if word:
            expires = int((time.time() + lasts) * 1000)
            organization = "00000000-0000-4000-8000-000000000002"
            self.write(".credentials.json", {"organizationUuid": organization, "claudeAiOauth": {
                "accessToken": word, "refreshToken": f"{word}~0", "expiresAt": expires,
                "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
                "subscriptionType": plan, "rateLimitTier": "default_claude_max_5x"}})
            self.write(".claude.json", {"hasCompletedOnboarding": True, "theme": "dark", "oauthAccount": {
                "accountUuid": "00000000-0000-4000-8000-000000000001",
                "emailAddress": "owner@example.invalid", "displayName": "Stand-in",
                "organizationUuid": organization, "organizationName": "Stand-in",
                "organizationRole": "admin", "workspaceRole": None,
                "organizationType": f"claude_{plan}", "billingType": "stripe_subscription",
                "hasExtraUsageEnabled": False}})

    def write(self, name, value):
        with open(os.path.join(self.config, name), "w") as file:
            json.dump(value, file)

    def kept(self):
        """Whether the saved sign-in is still the one that the service takes."""
        try:
            with open(os.path.join(self.config, ".credentials.json")) as file:
                saved = json.load(file)["claudeAiOauth"]["refreshToken"]
        except (OSError, ValueError, KeyError):
            return "no saved sign-in"
        try:
            with open(os.path.join(STAND, "renewals.json")) as file:
                number = json.load(file).get(self.word, 0)
        except (OSError, ValueError):
            number = 0
        return "kept" if saved == f"{self.word}~{number}" else f"LOST (saved {saved}, service at {number})"

    def env(self):
        return {"PATH": PATH, "HOME": self.home, "LANG": "C.UTF-8", "CI": "1",
                "DISABLE_AUTOUPDATER": "1", "DISABLE_TELEMETRY": "1", "DISABLE_ERROR_REPORTING": "1",
                "CLAUDE_CODE_DISABLE_TERMINAL_TITLE": "1", "ENABLE_CLAUDEAI_MCP_SERVERS": "false",
                "CLAUDE_CONFIG_DIR": self.config,
                # Only trust, for the builds that do not read the system's certificates.
                "NODE_EXTRA_CA_CERTS": os.path.join(STAND, "authority.crt")}

    def ask(self, binary, frames, args=ARGS, **kwargs):
        ids = [frame["request_id"] for frame in frames]
        return converse(inside(self.env(), [binary, *args]), self.cwd, frames, ids, **kwargs)


def brief(result):
    """An exchange without the whole model lists."""
    answers = {}
    for name, (at, response) in result["answers"].items():
        inner = response.get("response") or {}
        models = inner.get("models")
        answers[name] = {"at": at, "subtype": response.get("subtype")}
        if response.get("error"):
            answers[name]["error"] = response["error"][:300]
        if models is not None:
            answers[name]["models"] = [m.get("value") for m in models]
        if name == "usage":
            answers[name]["plan"] = inner.get("subscription_type")
            answers[name]["limits"] = inner.get("rate_limits") is not None
    return {key: result[key] for key in ("stdin_closed_at", "ended_at", "code")} | {
        "answers": answers, "events": result["events"][:8], "stderr": result["stderr"]}


def exchange(title, folder, binary, frames, full=False, **kwargs):
    head(title)
    clear_seen()
    before = snapshot(folder.base)
    result = folder.ask(binary, frames, **kwargs)
    time.sleep(1)
    show("exchange", brief(result))
    if full:
        for name, (_, response) in result["answers"].items():
            show(f"whole answer {name}", response)
    show("folder", diff(before, snapshot(folder.base), folder.base))
    for line in requests(result["start"]):
        print("    " + line)
    if folder.word:
        show("sign-in", folder.kept())
    return result


def main():
    binary = install(MAIN)
    latest = subprocess.run(["npm", "view", "@anthropic-ai/claude-code", "version"],
                            capture_output=True, text=True).stdout.strip()
    show("latest on npm", latest)

    mode()
    for delay in (4, 8, 12, 25):
        for name, frames, hold in (
            ("list alone, closed at the answer", [LIST], 0),
            ("list alone, open 31 s more", [LIST], 31),
            ("usage and list, closed at both answers", [USAGE, LIST], 0),
            ("usage alone, closed at the answer (today's product)", [USAGE], 0),
        ):
            word = f"max-r{delay}-{len(frames)}{int(hold)}{frames[0]['request_id']}"
            folder = Folder(word, lasts=-86400)
            mode(renewal_delay=delay, ran_out=[word])
            exchange(f"sign-in ran out, renewal takes {delay} s: {name}", folder, binary, frames, hold=hold)
            # Whether the folder still works for the next client.
            mode(ran_out=[word])
            exchange("  the next question in that folder", folder, binary, [USAGE])
    mode()


if __name__ == "__main__":
    main()
