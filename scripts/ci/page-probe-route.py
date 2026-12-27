"""Route one focused page probe on the approved trial branch."""

import datetime as dt
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.error import URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen


REPO = "ade-hq/ade"
BRANCH = "real/ci-linux-probe-10"
COMPANION = "ci-linux-probe.yml"
CONTROLLER = "page-probe-fallback.yml"
JOB = "Owned focused WebKit"
SUITE = "webkit-project-accounts-390"
PRODUCT = "db4302ddb0469666a836cb6b715d7583a6f56253"
LIMIT = 180
LABEL = "ci-linux-probe-a"
RUNNER = re.compile(r"ci-probe-a-[12]-[0-9]{19}")
API = "https://api.github.com/repos/" + REPO + "/actions/"
READ_ERRORS = (URLError, TimeoutError, ValueError, KeyError)


def api(endpoint, method="GET"):
    request = Request(
        API + endpoint,
        method=method,
        headers={
            "Authorization": "Bearer " + os.environ["GH_TOKEN"],
            "Accept": "application/vnd.github+json",
        },
    )
    with urlopen(request, timeout=6) as response:
        return json.load(response) if method == "GET" else response.status


def timestamp(value):
    return dt.datetime.fromisoformat(value).timestamp()


def write_output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        for key, value in values.items():
            print(f"{key}={value}", file=output)


def matches(run, workflow):
    return (
        run["event"] == "push"
        and run["head_sha"] == os.environ["GITHUB_SHA"]
        and run["head_branch"] == BRANCH
        and run["head_repository"]["full_name"] == REPO
        and run["repository"]["full_name"] == REPO
        and run["path"] == ".github/workflows/" + workflow
        and run["run_attempt"] == 1
    )


def find_run(workflow):
    query = urlencode({"event": "push", "head_sha": os.environ["GITHUB_SHA"], "branch": BRANCH})
    data = api(f"workflows/{workflow}/runs?{query}")
    runs = [run for run in data["workflow_runs"] if matches(run, workflow)]
    return runs[0] if len(runs) == 1 else None


def owned_job(run_id):
    jobs = api(f"runs/{run_id}/attempts/1/jobs")["jobs"]
    if len(jobs) != 1:
        return None
    job = jobs[0]
    return job if job["name"] == JOB and job["labels"] == [LABEL] else None


def grant(controller, companion, expires_at):
    return {
        "controller": int(controller),
        "companion": int(companion),
        "workflow_sha": os.environ["GITHUB_SHA"],
        "product_sha": PRODUCT,
        "suite": SUITE,
        "attempt": 1,
        "expires_at": expires_at,
    }


def select():
    companion = None
    companion_job = None
    run = api("runs/" + os.environ["GITHUB_RUN_ID"])
    if not matches(run, CONTROLLER):
        raise ValueError("Controller identity mismatch")
    created = timestamp(run["created_at"])
    deadline = created + LIMIT
    reason = "no assignment within 180 seconds"
    try:
        while True:
            companion = find_run(COMPANION)
            companion_job = owned_job(companion["id"]) if companion else None
            if (
                companion_job
                and companion_job["status"] == "in_progress"
                and companion_job["runner_id"]
                and RUNNER.fullmatch(companion_job["runner_name"])
                and timestamp(companion_job["started_at"]) <= deadline
                and time.time() <= deadline
            ):
                ticket = grant(run["id"], companion["id"], int(deadline + 60))
                Path("page-probe-grant.json").write_text(json.dumps(ticket), encoding="utf-8")
                write_output(route="owned", companion=companion["id"])
                print(f"Selected owned at {time.time() - created:.1f} s")
                return
            delay = deadline - time.time()
            if delay <= 0:
                break
            time.sleep(min(delay, 8))
    except READ_ERRORS:
        reason = "assignment lookup failed"

    write_output(route="hosted")
    print(f"Selected hosted at {time.time() - created:.1f} s ({reason})")
    if companion and companion_job:
        if companion_job["status"] == "completed":
            print("Owned companion already ended without a grant")
            return
        try:
            status = api(f"runs/{companion['id']}/cancel", "POST")
            print(f"Owned companion cancellation HTTP {status}")
        except READ_ERRORS:
            print("Owned companion cancellation could not be confirmed")
    else:
        print("No uniquely identified owned companion to cancel")


def wait_for_grant():
    own = api("runs/" + os.environ["GITHUB_RUN_ID"])
    if not matches(own, COMPANION):
        raise ValueError("Companion identity mismatch")
    deadline = timestamp(own["created_at"]) + LIMIT + 60
    while time.time() < deadline:
        controller = find_run(CONTROLLER)
        if controller:
            artifacts = api(f"runs/{controller['id']}/artifacts?name=page-probe-grant")
            if artifacts["total_count"] == 1 and not artifacts["artifacts"][0]["expired"]:
                write_output(controller=controller["id"])
                return
            if controller["status"] == "completed":
                break
        time.sleep(min(8, max(0, deadline - time.time())))
    print("Owned workload was not granted")


def verify(controller):
    ticket = json.loads(Path("route-grant/page-probe-grant.json").read_text(encoding="utf-8"))
    expires_at = ticket["expires_at"]
    if type(expires_at) is not int or ticket != grant(controller, os.environ["GITHUB_RUN_ID"], expires_at):
        raise ValueError("Grant does not match this focused run")
    if time.time() > expires_at:
        raise ValueError("Grant expired")
    print("Grant matched this focused run")


def result(companion):
    deadline = time.monotonic() + 20 * 60
    while time.monotonic() < deadline:
        job = owned_job(companion)
        if job and job["status"] == "completed":
            print(f"Selected owned job {job['id']} finished with {job['conclusion']}")
            ran_case = any(
                step["name"] == "Run focused WebKit case" and step["conclusion"] == "success"
                for step in job["steps"]
            )
            return 0 if ran_case and job["conclusion"] == "success" else 1
        time.sleep(12)
    print("Selected owned result did not arrive")
    return 1


def main():
    if (
        os.environ["GITHUB_REPOSITORY"] != REPO
        or os.environ["GITHUB_EVENT_NAME"] != "push"
        or os.environ["GITHUB_REF"] != "refs/heads/" + BRANCH
        or os.environ["GITHUB_RUN_ATTEMPT"] != "1"
    ):
        raise ValueError("This trial expects its original approved push")
    operation = sys.argv[1]
    if operation == "select":
        try:
            select()
        except READ_ERRORS:
            write_output(route="hosted")
            print("Selected hosted because the controller receipt was unavailable")
    elif operation == "wait":
        wait_for_grant()
    elif operation == "verify":
        verify(int(sys.argv[2]))
    elif operation == "result":
        return result(int(sys.argv[2]))
    else:
        raise ValueError("Unknown route operation")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except READ_ERRORS:
        sys.exit("Route operation could not be verified")
