# How long the client takes to end after the hang-up of its terminal, on its first screen in an empty folder.
import fcntl, os, pty, signal, struct, sys, tempfile, termios, threading, time
program = os.path.abspath(sys.argv[1])
took = []
for _ in range(20):
    folder = tempfile.mkdtemp(prefix="nobody-")
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(folder)
        env = dict(os.environ, CLAUDE_CONFIG_DIR=folder, TERM="xterm-256color", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", DISABLE_AUTOUPDATER="1")
        os.execve(program, [program], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
    seen = [0]
    def drain():
        try:
            while True:
                data = os.read(fd, 65536)
                if not data:
                    break
                seen[0] += len(data)
        except OSError:
            pass
    threading.Thread(target=drain, daemon=True).start()
    time.sleep(4)
    begun = time.monotonic()
    os.kill(pid, signal.SIGHUP)
    while time.monotonic() - begun < 10:
        if os.waitpid(pid, os.WNOHANG)[0]:
            break
        time.sleep(0.005)
    else:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    took.append(((time.monotonic() - begun) * 1000, seen[0]))
ms = sorted(one for one, _ in took)
print(f"ran: the end after a hang-up: 20 times, median {ms[10]:.0f} ms, worst {ms[-1]:.0f} ms, least it had written {min(n for _, n in took)} bytes")
