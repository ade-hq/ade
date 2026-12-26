#!/usr/bin/env python3
"""Execute an operator command over a private QEMU guest-agent socket."""

import argparse
import base64
import json
import socket
import sys
import time


def execute(options):
    deadline = time.monotonic() + options.timeout
    with socket.socket(socket.AF_UNIX) as channel:
        channel.settimeout(min(options.timeout, 5))
        channel.connect(options.socket)
        with channel.makefile("rb") as replies:
            def request(command, arguments):
                channel.settimeout(max(0.1, min(5, deadline - time.monotonic())))
                channel.sendall(json.dumps({
                    "execute": command, "arguments": arguments,
                }).encode() + b"\n")
                reply = json.loads(replies.readline(1024 * 1024))
                return reply["return"]

            if not options.command:
                request("guest-ping", {})
                return 0
            program, *arguments = options.command
            command = {"path": program, "arg": arguments, "capture-output": not options.quiet}
            if options.stdin:
                input_bytes = sys.stdin.buffer.read(262145)
                if len(input_bytes) > 262144:
                    raise ValueError("input too large")
                command["input-data"] = base64.b64encode(input_bytes).decode()
            process = request("guest-exec", command)
            while time.monotonic() < deadline:
                status = request("guest-exec-status", {"pid": process["pid"]})
                if status.get("exited"):
                    for field, stream in (("out-data", sys.stdout), ("err-data", sys.stderr)):
                        if field in status and not options.quiet:
                            stream.buffer.write(base64.b64decode(status[field], validate=True))
                    return status.get("exitcode", 1)
                time.sleep(min(1, max(0, deadline - time.monotonic())))
            raise TimeoutError("guest command did not finish")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stdin", action="store_true")
    parser.add_argument("--quiet", action="store_true")
    parser.add_argument("--timeout", type=int, default=10)
    parser.add_argument("socket")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if options.timeout < 1:
        parser.error("timeout must be positive")
    try:
        return execute(options)
    except (OSError, ValueError, KeyError, TypeError):
        # Never include packets, arguments or input in a transport error.
        print("Guest agent command failed.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
