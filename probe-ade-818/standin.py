"""A stand-in for the vendors' services on loopback. Every sign-in it knows is a made-up word.

State lives in files of $STAND so that the probe, outside the namespace, can read and steer it:
  mode.json   {"renewal_delay": s, "down": bool, "ran_out": [words]}
  seen.jsonl  one line per request
  renewals.json  how often each word was renewed
"""
import json
import os
import socketserver
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STAND = os.environ["STAND"]
ACCOUNT = "00000000-0000-4000-8000-000000000001"
ORGANIZATION = "00000000-0000-4000-8000-000000000002"
LOCK = threading.RLock()


def load(name, default):
    try:
        with open(os.path.join(STAND, name)) as file:
            return json.load(file)
    except (OSError, ValueError):
        return default


def note(entry):
    entry["t"] = round(time.time(), 3)
    with LOCK, open(os.path.join(STAND, "seen.jsonl"), "a") as file:
        file.write(json.dumps(entry) + "\n")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def send(self, status, body, kind="application/json", headers=()):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        try:
            self.send_response(status)
            self.send_header("content-type", kind)
            self.send_header("content-length", str(len(data)))
            self.send_header("connection", "close")
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(data)
        except OSError:
            note({"gone": self.path})
        self.close_connection = True

    def do_CONNECT(self):
        note({"proxy_connect": self.path})
        self.send(403, {})

    def do_HEAD(self):
        self.handle_one()

    def do_GET(self):
        self.handle_one()

    def do_POST(self):
        self.handle_one()

    def handle_one(self):
        mode = load("mode.json", {})
        length = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(length) if length else b""
        if self.headers.get("content-encoding") == "gzip":
            import gzip

            raw = gzip.decompress(raw)
        try:
            body = json.loads(raw or b"{}")
        except ValueError:
            body = dict(
                part.split("=", 1) for part in raw.decode("utf-8", "replace").split("&") if "=" in part
            )
            body = {name: value.replace("%7E", "~") for name, value in body.items()}
        if not isinstance(body, dict):
            body = {}
        shown = (self.headers.get("authorization") or "").removeprefix("Bearer ")
        shown = str(body.get("refresh_token") or shown)
        word = shown.split("~")[0]
        host = (self.headers.get("host") or "").split(":")[0]
        path = self.path.split("?")[0]
        note(
            {
                "method": self.command,
                "host": host,
                "path": self.path[:200],
                "account": word[:24],
                "model": body.get("model"),
            }
        )
        if mode.get("down"):
            self.close_connection = True
            return
        if host == "models.opencode.ai":
            names = {"/api.json": "api.json", "/experimental/v2.0/api.json": "experimental.json"}
            if path in names:
                with open(os.path.join(STAND, names[path]), "rb") as file:
                    return self.send(200, file.read())
            return self.send(404, {})
        if path.endswith("/chat/completions"):
            return self.chat(body)
        if path.endswith("/oauth/token"):
            return self.renew(mode, word, shown)
        if path == "/api/hello":
            return self.send(200, {})
        if path == "/api/claude_cli/bootstrap" and mode.get("extra"):
            time.sleep(mode.get("extra_delay", 0))
            note({"bootstrap": "answered"})
            return self.send(200, {"client_data": {}, "additional_model_options": [
                {"model": "claude-probe-extra", "name": "Probe Extra", "description": "from the service"}]})
        if path == "/v1/messages":
            # The request is on the record with its model; nothing more is wanted of it.
            return self.send(400, {"type": "error", "error": {"type": "invalid_request_error",
                                                             "message": "No."}})
        renewals = load("renewals.json", {})
        number = renewals.get(word, 0)
        if number > 0:
            good = shown == f"{word}~{number}"
        else:
            good = word not in mode.get("ran_out", [])
        if not good:
            return self.send(
                401, {"type": "error", "error": {"type": "authentication_error", "message": "No."}}
            )
        if path == "/api/oauth/usage":
            reset = "2031-01-01T00:00:00Z"
            window = {"utilization": 11, "resets_at": reset}
            rows = [
                {"kind": kind, "group": group, "percent": 11, "scope": None, "resets_at": reset,
                 "severity": "normal", "is_active": True}
                for kind, group in (("session", "session"), ("weekly_all", "weekly"))
            ]
            return self.send(
                200,
                {
                    "five_hour": window,
                    "seven_day": window,
                    "seven_day_oauth_apps": None,
                    "seven_day_opus": None,
                    "seven_day_sonnet": None,
                    "limits": rows,
                    "extra_usage": {"is_enabled": False, "monthly_limit": None,
                                    "used_credits": None, "utilization": None},
                },
            )
        if path == "/api/oauth/profile":
            plan = word.split("-")[0] if word.split("-")[0] in ("max", "pro", "team") else "max"
            return self.send(
                200,
                {
                    "account": {"uuid": ACCOUNT, "full_name": "Stand-in", "display_name": "Stand-in",
                                "email": "owner@example.invalid", "has_claude_max": plan == "max",
                                "has_claude_pro": plan == "pro", "created_at": "2026-01-01T00:00:00Z"},
                    "organization": {"uuid": ORGANIZATION, "name": "Stand-in",
                                     "organization_type": f"claude_{plan}",
                                     "billing_type": "stripe_subscription",
                                     "rate_limit_tier": "default_claude_max_5x",
                                     "has_extra_usage_enabled": False,
                                     "subscription_status": "active"},
                },
            )
        return self.send(404, {})

    def renew(self, mode, word, shown):
        with LOCK:
            renewals = load("renewals.json", {})
            number = renewals.get(word, 0)
            if shown != f"{word}~{number}":
                note({"renewal": "refused, used up", "account": word})
                return self.send(400, {"error": "invalid_grant"})
            renewals[word] = number + 1
            with open(os.path.join(STAND, "renewals.json"), "w") as file:
                json.dump(renewals, file)
        note({"renewal": "taken", "account": word, "number": number + 1})
        time.sleep(mode.get("renewal_delay", 0))
        new = f"{word}~{number + 1}"
        note({"renewal": "answered", "account": word})
        return self.send(
            200,
            {
                "token_type": "Bearer",
                "access_token": new,
                "refresh_token": new,
                "expires_in": 28800,
                "scope": "user:inference user:profile user:sessions:claude_code",
                "account": {"uuid": ACCOUNT, "email_address": "owner@example.invalid"},
                "organization": {"uuid": ORGANIZATION, "name": "Stand-in"},
            },
        )

    def chat(self, body):
        answer = {"id": "c1", "object": "chat.completion", "created": 1, "model": body.get("model"),
                  "choices": [{"index": 0, "finish_reason": "stop",
                               "message": {"role": "assistant", "content": "ok"}}],
                  "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}
        if not body.get("stream"):
            return self.send(200, answer)
        chunk = dict(answer, object="chat.completion.chunk",
                     choices=[{"index": 0, "delta": {"role": "assistant", "content": "ok"},
                               "finish_reason": None}])
        end = dict(chunk, choices=[{"index": 0, "delta": {}, "finish_reason": "stop"}])
        text = "".join(f"data: {json.dumps(part)}\n\n" for part in (chunk, end)) + "data: [DONE]\n\n"
        return self.send(200, text.encode(), "text/event-stream")


class Plain(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    proxy = Plain(("127.0.0.1", 8899), Handler)
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    server = ThreadingHTTPServer(("127.0.0.1", 443), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(os.path.join(STAND, "server.crt"), os.path.join(STAND, "server.key"))
    server.socket = context.wrap_socket(server.socket, server_side=True)
    print("ready", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    sys.exit(main())
