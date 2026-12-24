"""In which folder a real Antigravity CLI runs a command, and what decides it (ADE-644).

    agy_folder.py <agy> <scratch> <version> <case>

Case 1 is the launch of the first probe. Each case after it changes one thing. The last ones are the
layout of the lasting cases, that of the core's test folder, and that of a person's machine. The model
is a stand-in on this machine; its tool call names no folder.
"""
import fcntl, http.server, json, os, pty, re, select, shutil, signal, socket, struct, subprocess, sys, termios, threading, time
from pathlib import Path

AGY, SCRATCH, VERSION, NUMBER = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
FIRST = {"project": "work", "folder": "generation-{}", "trust": "person", "mode": True, "pwd": None, "prompt": "typed",
         "temp": False, "effort": False, "name": "antigravity", "commit": False}
CORE = {"project": "projects/one", "folder": "state/agents/T/{}", "trust": "launch", "mode": False, "pwd": None, "prompt": "launch",
        "temp": True, "effort": False, "name": "bin/agy", "commit": True}
PERSON = {**CORE, "project": "home/project/one", "folder": "home/.local/state/ade/agents/T/{}", "temp": False}
CASES = [
    ("a person's machine, the model names no folder", {**PERSON, "cwd": None}),
    ("a person's machine, the model names the project", {**PERSON, "cwd": "project"}),
    ("a person's machine, the model names the added folder of this launch", {**PERSON, "cwd": "added"}),
]
NAME, HOW = CASES[NUMBER - 1]
EVENTS = ["SessionStart", "PreInvocation", "PostInvocation", "PreToolUse", "PostToolUse", "Stop"]
asked = set()
told = []
named = {}


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        part = {"text": "Done."}
        declared = [one for tool in body.get("tools") or [] for one in tool.get("functionDeclarations") or [] if one["name"] == "run_command"]
        if declared and not told:
            schema = declared[0].get("parametersJsonSchema") or declared[0].get("parameters") or {}
            told.append("  the tool says of itself: " + " ".join(str(declared[0].get("description")).split())[:900])
            told.append("  declared: required " + json.dumps(schema.get("required")) + ", Cwd " + json.dumps((schema.get("properties") or {}).get("Cwd")))
            texts = [part.get("text", "") for one in [body.get("systemInstruction") or {}, *(body.get("contents") or [])] for part in one.get("parts") or []]
            before, short = "", lambda line: line.strip().replace(str(root), "<case>")[:300]
            for line in filter(str.strip, "\n".join(texts).splitlines()):
                # The line before a folder may say what the folder is.
                if (str(root) in line or re.search("current (working )?directory|Cwd|active workspace", line, re.I)) and "RUN /" not in line:
                    told.append("  told the model: " + (f"[{short(before)}] " if str(root) in line and str(root) not in before else "") + short(line))
                before = line
        orders = re.findall(r"RUN (/\S+)", json.dumps(body.get("contents")))
        if "run_command" in json.dumps(body.get("tools") or []) and orders and orders[-1] not in asked:
            asked.add(orders[-1])
            part = {"functionCall": {"name": "run_command", "args": {
                "CommandLine": f"pwd > {orders[-1]}", "WaitMsBeforeAsync": 2000, "toolSummary": "Name the folder", **named}}}
        chunk = json.dumps({"candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
                            "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}, "modelVersion": "stand-in"})
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        self.wfile.write(f"data: {chunk}\r\n\r\n".encode())


def launch(root, port, number, session):
    """One launch, one message, one command. Returns the conversation."""
    work, home = root / HOW["project"], root / "home"
    generation, log, target = root / HOW["folder"].format(number), root / f"events-{number}.jsonl", root / f"told-{number}"
    log.touch()
    plugin = generation / "agy-workspace/.agents/plugins/ade"
    plugin.mkdir(parents=True)
    witness = generation / "witness.py"
    witness.write_text("import json, os, sys\n"
                       "row = json.dumps({'event': sys.argv[1], 'payload': json.load(sys.stdin)}) + '\\n'\n"
                       f"os.write(os.open({str(log)!r}, os.O_WRONLY | os.O_APPEND), row.encode())\n")
    command, hooks = f"/usr/bin/python3 -I {witness}", {}
    for event in EVENTS:
        one = {"type": "command", "command": f"{command} {event}", "timeout": 5}
        hooks[event] = [{"matcher": "", "hooks": [one]}] if "ToolUse" in event else [one]
    (plugin / "plugin.json").write_text(json.dumps(
        {"name": "ade", "displayName": "ADE", "version": "1.0.0", "description": "Reports of this session"}))
    (plugin / "hooks.json").write_text(json.dumps({"ade": hooks}))
    settings = {"statusLine": {"type": "command", "command": f"{command} statusline"}, "allowNonWorkspaceAccess": True}
    if HOW["trust"] == "launch":
        settings["trustedWorkspaces"] = [str(work)]
    (generation / "agy-settings.json").write_text(json.dumps(settings))
    message = f"RUN {target} please"
    named.clear()
    told.clear()
    if HOW["cwd"]:
        named["Cwd"] = str({"project": work, "added": generation / "agy-workspace"}[HOW["cwd"]])
    args = ["--dangerously-skip-permissions", "--settings", str(generation / "agy-settings.json"),
            "--add-dir", str(generation / "agy-workspace"), *(["--conversation", session] if session else []),
            *([f"--prompt-interactive={message}"] if HOW["prompt"] == "launch" else [])]
    env = {"HOME": str(home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8", "GEMINI_API_KEY": "not-a-key",
           "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{port}", "AGY_CLI_DISABLE_AUTO_UPDATE": "true"}
    if HOW["pwd"]:
        env["PWD"] = str({"project": work, "other": root / "home"}[HOW["pwd"]])
    if HOW["temp"]:
        env["TMPDIR"] = str(root.parent)
    program = str(root / HOW["name"])
    print(f"  launch {number}: {' '.join([program, *args])}".replace(str(root), "<case>"))
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        time.sleep(0.2)
        os.execve(program, [program, *args], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 140, 0, 0))

    def rows():
        return [json.loads(row) for row in log.read_text().splitlines()]

    def pump(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if select.select([fd], [], [], 0.05)[0]:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                for question, answer in ((b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62;22c"),
                                         (b"\x1b]10;?", b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
                                         (b"\x1b]11;?", b"\x1b]11;rgb:0000/0000/0000\x1b\\")):
                    if question in data:
                        os.write(fd, answer)

    def wait(what, ready):
        end = time.monotonic() + 40
        while not ready(rows()):
            if time.monotonic() > end:
                sys.exit(f"SETUP: no {what} in launch {number}: {[row['event'] for row in rows()]}")
            pump(0.2)

    if number == 1:
        print("  the process's own folder:", os.readlink(f"/proc/{pid}/cwd").replace(str(root), "<case>"))
    if HOW["prompt"] == "typed":
        wait("idle client", lambda all: any(row["payload"].get("agent_state") == "idle" for row in all))
        pump(1)
        os.write(fd, message.encode())
        pump(0.8)
        os.write(fd, b"\r")
    wait("end of the turn", lambda all: any(row["event"] == "Stop" for row in all))
    pump(1)
    all = rows()
    try:
        os.killpg(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)
    # adehq removes its added folder when a launch ends.
    shutil.rmtree(generation)
    short = lambda value: str(value).replace(str(root), "<case>")
    tool = next(row["payload"] for row in all if row["event"] == "PostToolUse")
    print("\n".join(told[:40]))
    ran = short(target.read_text().strip()) if target.exists() else "no command ran"
    print(f"  hook: cwd {short(tool['cwd'])}, workspacePaths {short(tool['workspacePaths'])}, result {short(tool.get('result'))[:160]!r}")
    print(f"RESULT {VERSION} | {NUMBER}. {NAME} | {'start' if number == 1 else 'resume'} | "
          f"{'in the project' if ran == '<case>/' + HOW['project'] else ran}")
    return tool["conversationId"]


print(f"\n================ {VERSION} case {NUMBER}: {NAME}", flush=True)
try:
    socket.create_connection(("1.1.1.1", 443), 3).close()
    sys.exit("SETUP: this run has a network")
except OSError:
    pass
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()
root = Path(SCRATCH) / f"cases-{VERSION}-{NUMBER}/case"
work, cli = root / HOW["project"], root / "home/.gemini/antigravity-cli"
for folder in (work, cli / "cache", (root / HOW["name"]).parent):
    folder.mkdir(parents=True, exist_ok=True)
shutil.copy(AGY, root / HOW["name"])
subprocess.run(["git", "init", "-q", str(work)], check=True)
if HOW["commit"]:
    subprocess.run(["git", "-C", str(work), "-c", "user.name=Owner", "-c", "user.email=owner@example.invalid",
                    "commit", "-q", "--allow-empty", "-m", "Start"], check=True)
(cli / "cache/onboarding.json").write_text(json.dumps(
    {"consumerOnboardingComplete": True, "enterpriseOnboardingComplete": False, "onboardingComplete": True}))
(cli / "settings.json").write_text(json.dumps(
    {"modelProvider": "gemini", "colorScheme": "dark", "toolPermission": "request-review", "allowNonWorkspaceAccess": False,
     **({"agentMode": ""} if HOW["mode"] else {}), **({"trustedWorkspaces": [str(work)]} if HOW["trust"] == "person" else {})}))
session = launch(root, server.server_port, 1, None)
if launch(root, server.server_port, 2, session) != session:
    print("SETUP: the second launch had another conversation")
else:
    print("RAN TO ITS END")
