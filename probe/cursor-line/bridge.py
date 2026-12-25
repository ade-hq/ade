"""Runs one shell in a PTY of its own and passes bytes and sizes as JSON lines."""
import base64
import fcntl
import json
import os
import pty
import select
import shutil
import struct
import sys
import tempfile
import termios


def size(fd, cols, rows):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def main():
    cols, rows, right = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3] == "right"
    argv = sys.argv[4:]
    # A home of its own: no history of another run that a shell could suggest.
    home = os.path.join(tempfile.mkdtemp(), "dev")
    shutil.copytree("/etc/skel", home)
    with open(os.path.join(home, ".zshrc"), "w") as file:
        file.write("RPROMPT='right-side'\n" if right else "# empty\n")
    with open(os.path.join(home, "long.txt"), "w") as file:
        file.write(" ".join("o%04d" % n for n in range(1, 201)))
    env = {
        "HOME": home,
        "USER": "dev",
        "LOGNAME": "dev",
        "SHELL": argv[0],
        "PATH": "/usr/local/bin:/usr/bin:/bin",
        "LANG": "C.UTF-8",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
        "TERM_PROGRAM": "ADE",
    }
    pid, fd = pty.fork()
    if pid == 0:
        size(0, cols, rows)
        os.chdir(home)
        os.execve(argv[0], argv, env)
    pending = b""
    while True:
        ready, _, _ = select.select([0, fd], [], [])
        if fd in ready:
            try:
                data = os.read(fd, 65536)
            except OSError:
                return
            if not data:
                return
            line = json.dumps({"out": base64.b64encode(data).decode()}) + "\n"
            sys.stdout.write(line)
            sys.stdout.flush()
        if 0 in ready:
            data = os.read(0, 65536)
            if not data:
                os.kill(pid, 9)
                return
            pending += data
            *lines, pending = pending.split(b"\n")
            for line in lines:
                message = json.loads(line)
                if "in" in message:
                    os.write(fd, base64.b64decode(message["in"]))
                else:
                    size(fd, *message["size"])


main()
