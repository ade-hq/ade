"""Record ADE-243's managed turns inside the workflow's loopback namespace."""

import json
import queue
import shlex
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

# The same synthetic inputs that the managed replay test submits.
SESSION = "603c3fbe-00b9-4f37-b4bd-6adae69ced0c"
PHASES = {
    "new": [
        "1f799c76-62a4-4bdf-8005-2d18e62a4b06",
        "1f799c76-62a4-4bdf-8005-2d18e62a4b08",
    ],
    "resume": ["1f799c76-62a4-4bdf-8005-2d18e62a4b07"],
}
PROMPT = "Run the managed recording."
TOOL_INPUT = {
    "command": "printf %s managed-recording",
    "description": "Print recording marker",
}
HOOK_EVENTS = ("SessionStart", "UserPromptSubmit", "PermissionRequest", "Stop")


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def select(value, *keys):
    return {key: value[key] for key in keys if key in value}


def write_jsonl(path, records):
    path.write_text(
        "".join(compact(record) + "\n" for record in records), encoding="utf-8"
    )


def record_hook(path):
    event = select(
        json.load(sys.stdin), "hook_event_name", "session_id", "tool_name", "source"
    )
    with path.open("a", encoding="utf-8") as log:
        log.write(compact(event) + "\n")


class Model(BaseHTTPRequestHandler):
    offered_tool = False
    requests = 0

    def log_message(self, *_):
        pass

    def reply(self, payload, content_type="application/json"):
        body = payload.encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply('{"data":[],"has_more":false}')

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        endpoint = self.path.split("?", 1)[0]
        if endpoint == "/v1/messages/count_tokens":
            self.reply('{"input_tokens":20}')
            return
        if endpoint != "/v1/messages":
            self.reply("{}")
            return

        request = json.loads(raw)
        Model.requests += 1
        message = {
            "id": f"msg_recording_{Model.requests}",
            "type": "message",
            "role": "assistant",
            "model": request["model"],
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {"input_tokens": 20, "output_tokens": 0},
        }
        if not Model.offered_tool and any(
            tool.get("name") == "Bash" for tool in request.get("tools", [])
        ):
            Model.offered_tool = True
            block = {
                "type": "tool_use",
                "id": "toolu_recording",
                "name": "Bash",
                "input": {},
            }
            delta = {"type": "input_json_delta", "partial_json": compact(TOOL_INPUT)}
            complete = dict(block, input=TOOL_INPUT)
            reason = "tool_use"
        else:
            block = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": "Managed recording completed."}
            complete = dict(block, text=delta["text"])
            reason = "end_turn"
        if not request.get("stream"):
            self.reply(compact(dict(message, content=[complete], stop_reason=reason)))
            return

        events = [
            ("message_start", {"message": message}),
            ("content_block_start", {"index": 0, "content_block": block}),
            ("content_block_delta", {"index": 0, "delta": delta}),
            ("content_block_stop", {"index": 0}),
            (
                "message_delta",
                {
                    "delta": {"stop_reason": reason, "stop_sequence": None},
                    "usage": {"output_tokens": 10},
                },
            ),
            ("message_stop", {}),
        ]
        self.reply(
            "".join(
                f"event: {name}\ndata: {compact(dict(fields, type=name))}\n\n"
                for name, fields in events
            ),
            "text/event-stream",
        )


def retain_frame(frame):
    kind = frame.get("type")
    if kind == "control_response":
        response = frame["response"]
        kept = select(response, "subtype", "request_id")
        if isinstance(response.get("response"), dict):
            kept["response"] = select(
                response["response"], "session_state", "resumes_deferred_tool"
            )
        return {"type": kind, "response": kept}
    if kind == "control_request":
        request = frame["request"]
        kept = select(request, "subtype", "tool_name", "input")
        if isinstance(kept.get("input"), dict):
            kept["input"] = select(kept["input"], "command", "description")
        return {"type": kind, "request_id": frame["request_id"], "request": kept}
    if kind == "control_cancel_request":
        return select(frame, "type", "request_id", "session_id")
    if kind == "system" and frame.get("subtype") in ("init", "session_state_changed"):
        return select(frame, "type", "subtype", "session_id", "state")
    if kind == "user" and frame.get("isReplay") is True:
        return select(frame, "type", "uuid", "session_id", "isReplay")
    if kind == "result":
        return select(
            frame,
            "type",
            "subtype",
            "session_id",
            "is_error",
            "user_message_uuid",
            "user_message_uuids",
        )
    return None


def read_output(output, capture):
    for line in output:
        capture.put(line)
    capture.put(None)


def launch(binary, environment, root, phase, prompts):
    records = []
    capture = queue.Queue()
    session_flag = "--session-id" if phase == "new" else "--resume"
    args = [
        binary,
        session_flag,
        SESSION,
        "--settings",
        root / "settings.json",
        "--name",
        "ADE recording",
        "--verbose",
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--permission-prompt-tool",
        "stdio",
        "--replay-user-messages",
        "--model",
        "sonnet",
    ]
    with (root / f"{phase}.stderr").open("w", encoding="utf-8") as diagnostics:
        process = subprocess.Popen(
            args,
            cwd=root / "work",
            env=environment,
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=diagnostics,
        )
        reader = threading.Thread(
            target=read_output, args=(process.stdout, capture), daemon=True
        )
        reader.start()
        deadline = time.monotonic() + 90

        def send(frame):
            process.stdin.write(compact(frame) + "\n")
            process.stdin.flush()

        def receive(stage):
            try:
                line = capture.get(timeout=max(0, min(32, deadline - time.monotonic())))
            except queue.Empty:
                raise RuntimeError(f"{phase}: timed out waiting for {stage}") from None
            if line is None:
                raise RuntimeError(
                    f"{phase}: Claude closed output while waiting for {stage}"
                )
            frame = json.loads(line)
            kept = retain_frame(frame)
            if kept is not None:
                records.append({"recording": phase, "frame": kept})
            return frame

        try:
            init = f"init-{phase}"
            send(
                {
                    "type": "control_request",
                    "request_id": init,
                    "request": {"subtype": "initialize"},
                }
            )
            while True:
                frame = receive("initialize response")
                if (
                    frame.get("type") == "control_response"
                    and frame["response"].get("request_id") == init
                ):
                    if frame["response"].get("subtype") != "success":
                        raise RuntimeError(f"{phase}: initialization refused")
                    break

            for prompt_id in prompts:
                send(
                    {
                        "type": "user",
                        "uuid": prompt_id,
                        "session_id": SESSION,
                        "parent_tool_use_id": None,
                        "client_composed": True,
                        "message": {"role": "user", "content": PROMPT},
                    }
                )
                while True:
                    frame = receive("turn result")
                    if frame.get("type") == "control_request":
                        request = frame["request"]
                        if (
                            request.get("subtype") != "can_use_tool"
                            or request.get("tool_name") != "Bash"
                        ):
                            raise RuntimeError(
                                f"{phase}: unexpected permission request"
                            )
                        send(
                            {
                                "type": "control_response",
                                "response": {
                                    "subtype": "success",
                                    "request_id": frame["request_id"],
                                    "response": {
                                        "behavior": "deny",
                                        "message": "Recording denial.",
                                    },
                                },
                            }
                        )
                    if frame.get("type") == "result":
                        break

                while True:
                    frame = receive("idle state after the turn result")
                    if (
                        frame.get("type") == "system"
                        and frame.get("subtype") == "session_state_changed"
                        and frame.get("state") == "idle"
                    ):
                        break

            process.stdin.close()
            if process.wait(timeout=12) != 0:
                raise RuntimeError(
                    f"{phase}: Claude exited with status {process.returncode}"
                )
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)
            reader.join(timeout=5)

    frames = [record["frame"] for record in records]
    if not any(
        frame.get("subtype") == "init" and frame.get("session_id") == SESSION
        for frame in frames
    ):
        raise RuntimeError(f"{phase}: missing session init")
    if [frame.get("uuid") for frame in frames if frame["type"] == "user"] != prompts:
        raise RuntimeError(f"{phase}: replayed user IDs differ from the submitted IDs")
    return records


def record(binary, version, root, incompatible):
    home = root / "home"
    for directory in (home, root / "work", root / "tmp"):
        directory.mkdir(mode=0o700, parents=True)
    hooks = root / "hooks.jsonl"
    command = shlex.join(
        [sys.executable, str(Path(__file__).resolve()), "hook", str(hooks)]
    )
    settings = {
        "permissions": {"ask": ["Bash"]},
        "hooks": {
            event: [{"hooks": [{"type": "command", "command": command}]}]
            for event in HOOK_EVENTS
        },
    }
    (root / "settings.json").write_text(compact(settings), encoding="utf-8")

    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        environment = {
            "PATH": "/usr/bin:/bin",
            "HOME": str(home),
            "USER": "recording",
            "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_DATA_HOME": str(home / ".local/share"),
            "XDG_CACHE_HOME": str(home / ".cache"),
            "TMPDIR": str(root / "tmp"),
            "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}",
            "ANTHROPIC_API_KEY": "fake-key-for-loopback",
            "CLAUDE_CONFIG_DIR": str(home / ".claude"),
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
            "CLAUDE_CODE_SDK_READS_SESSION_STATE": "1",
            "DISABLE_AUTOUPDATER": "1",
            "DISABLE_TELEMETRY": "1",
            "DISABLE_ERROR_REPORTING": "1",
        }
        reported = subprocess.check_output(
            [binary, "--version"],
            cwd=root / "work",
            env=environment,
            text=True,
            timeout=15,
            stderr=subprocess.DEVNULL,
        ).split()
        if not reported or reported[0] != version:
            raise RuntimeError("Installed Claude Code reported a different version")
        records = []
        for phase, prompts in PHASES.items():
            records.extend(launch(binary, environment, root, phase, prompts))
            print(
                f"Recorded {phase}: {len(prompts)} managed turn(s) with Claude Code {version}",
                flush=True,
            )
        server.shutdown()

    hook_records = [
        json.loads(line) for line in hooks.read_text(encoding="utf-8").splitlines()
    ]
    if [
        hook.get("source")
        for hook in hook_records
        if hook["hook_event_name"] == "SessionStart"
    ] != ["startup", "resume"]:
        raise RuntimeError("Missing startup or resume SessionStart hook")
    if not Model.offered_tool or not any(
        hook["hook_event_name"] == "PermissionRequest" for hook in hook_records
    ):
        raise RuntimeError("The recording did not exercise Bash permission hooks")
    records.extend({"hook": hook} for hook in hook_records)

    transcripts = list((home / ".claude/projects").glob(f"**/{SESSION}.jsonl"))
    if len(transcripts) != 1:
        raise RuntimeError(
            "Expected one saved transcript for the new and resumed session"
        )
    transcript = []
    for line in transcripts[0].read_text(encoding="utf-8").splitlines():
        event = json.loads(line)
        if (
            event.get("type") == "user"
            and event.get("message", {}).get("content") == PROMPT
        ):
            transcript.append(select(event, "type", "uuid", "sessionId"))
    if [event.get("uuid") for event in transcript] != PHASES["new"] + PHASES["resume"]:
        raise RuntimeError("Transcript user IDs differ from the submitted IDs")

    if incompatible:
        result = next(
            record["frame"]
            for record in records
            if record.get("frame", {}).get("type") == "result"
        )
        correlations = ["user_message_uuid", "user_message_uuids"]
        if not any(field in result for field in correlations):
            raise RuntimeError("The real result already lacks correlation fields")
        for field in correlations:
            result.pop(field, None)
        print(
            "Removed correlation fields from the first recorded result to exercise replay rejection",
            flush=True,
        )

    write_jsonl(root / "managed-stream.jsonl", records)
    write_jsonl(root / "managed-transcript.jsonl", transcript)
    print(
        f"Saved {len(records)} stream and hook records and {len(transcript)} transcript records",
        flush=True,
    )


if __name__ == "__main__":
    if sys.argv[1] == "hook":
        record_hook(Path(sys.argv[2]))
    else:
        binary, version, directory, incompatible = sys.argv[1:]
        record(Path(binary), version, Path(directory), incompatible == "true")
