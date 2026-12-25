"""`agy models`, signed out (a hosted runner has no Antigravity sign-in), from an empty folder,
with no terminal and no input. The client alone, not through the core."""
import os
import tempfile

from common import (PATH, WORK, clear_seen, diff, head, inside, mode, requests, run, show, snapshot,
                    STAND)

VERSIONS = os.environ["AGY_VERSIONS"].split()


class Folder:
    def __init__(self):
        self.base = tempfile.mkdtemp(dir=WORK, prefix="agy-")
        self.home = os.path.join(self.base, "home")
        self.cwd = os.path.join(self.base, "empty")
        for folder in (self.home, self.cwd):
            os.mkdir(folder)

    def env(self, **more):
        return {"PATH": PATH, "HOME": self.home, "LANG": "C.UTF-8", **more}


def one(title, version, folder, args, trace=True, **env):
    binary = os.path.join(WORK, "agy-bin", version, "antigravity")
    head(f"{version} {title}: agy {' '.join(args)}")
    clear_seen()
    before = snapshot(folder.base)
    log = os.path.join(WORK, "strace.txt")
    argv = [binary, *args]
    if trace:
        argv = ["strace", "-f", "-qq", "-e", "trace=execve,connect", "-o", log, *argv]
    result = run(inside(folder.env(**env), argv), folder.cwd)
    result["stdout"] = result["stdout"][:3000]
    show("result", result)
    after = diff(before, snapshot(folder.base), folder.base)
    show("folder", {name: (value[:40], len(value)) for name, value in after.items()})
    for line in requests()[:30]:
        print("    " + line)
    if trace:
        with open(log) as file:
            calls = [line for line in file if "execve(" in line or ("connect(" in line and "AF_INET" in line)]
        show("programs and connections", [line.strip()[:220] for line in calls][:30])


def main():
    mode()
    for version in VERSIONS:
        folder = Folder()
        one("signed out", version, folder, ["--version"], trace=False)
        one("signed out", version, folder, ["models"])
        one("signed out, again", version, folder, ["models"])
        one("signed out", version, folder, ["--output-format", "json", "models"])
        one("signed out, what it wants to reach", version, Folder(), ["models"],
            HTTPS_PROXY="http://127.0.0.1:8899", HTTP_PROXY="http://127.0.0.1:8899")
        keyed = Folder()
        settings = os.path.join(keyed.home, ".gemini", "antigravity-cli")
        os.makedirs(settings)
        with open(os.path.join(settings, "settings.json"), "w") as file:
            file.write('{"modelProvider":"gemini"}')
        for args in (["models"], ["--output-format", "json", "models"]):
            one("a made-up key, for the shape of the answer", version, keyed, args, trace=False,
                GEMINI_API_KEY="not-a-key", GOOGLE_GEMINI_BASE_URL="http://127.0.0.1:8899")


main()
