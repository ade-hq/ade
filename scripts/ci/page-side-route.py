"""Select the runner for one optional page side run."""

from datetime import datetime
from http.client import HTTPException
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen


REPOSITORY = "ade-hq/ade"
CONTROLLER = "page-side.yml"
COMPANION = "page-side-companion.yml"
OWNED_CALL = REPOSITORY + "/.github/workflows/page-side-owned.yml"
BRANCH = re.compile(
    r"real/page-side/(chromium-[1-6]|webkit-[1-7]|(?:chromium|webkit)-phone"
    r"|webkit-project-accounts-390)/[^/].*"
)
RUNNER = re.compile(r"ci-probe-a-[12]-[0-9]{19}")
DEADLINE = 180
GRANT_GRACE = 60
READ_ERRORS = (OSError, HTTPException, ValueError, KeyError, TypeError)
OWNED_JOB = "Page side companion / Page suite on the dedicated runner"


def api(path, *, deadline=None):
    timeout = 4 if deadline is None else min(4, deadline - time.time())
    if timeout <= 0:
        raise TimeoutError
    request = Request(
        f"https://api.github.com/repos/{REPOSITORY}/actions/{path}",
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": "Bearer " + os.environ["GH_TOKEN"],
        },
    )
    with urlopen(request, timeout=timeout) as response:
        return json.load(response)


def timestamp(value):
    return datetime.fromisoformat(value).timestamp()


def matches_run(run, workflow, branch, sha):
    return (
        run["event"] == "push"
        and run["path"].split("@", 1)[0] == ".github/workflows/" + workflow
        and run["head_branch"] == branch
        and run["head_sha"] == sha
        and run["run_attempt"] == 1
        and (run["repository"] or {}).get("full_name") == REPOSITORY
        and (run["head_repository"] or {}).get("full_name") == REPOSITORY
    )


def find_run(workflow, branch, sha, deadline):
    query = urlencode({"event": "push", "branch": branch, "head_sha": sha})
    response = api(f"workflows/{workflow}/runs?{query}&per_page=100", deadline=deadline)
    runs = response["workflow_runs"]
    if response["total_count"] > len(runs):
        return None
    exact = [run for run in runs if matches_run(run, workflow, branch, sha)]
    return exact[0] if len(exact) == 1 else None


def own_job(run_id, *, deadline=None):
    jobs = api(f"runs/{run_id}/attempts/1/jobs", deadline=deadline)["jobs"]
    if len(jobs) != 1:
        return None
    job = jobs[0]
    if job["name"] == OWNED_JOB and job["labels"] == ["ci-linux-probe-a"]:
        return job
    return None


def pinned_call(run, sha):
    if not re.fullmatch(r"(?!0{40})[0-9a-f]{40}", sha):
        return False
    calls = run.get("referenced_workflows") or []
    return (
        len(calls) == 1
        and calls[0]["path"] == f"{OWNED_CALL}@{sha}"
        and calls[0]["sha"] == sha
    )


def timely_pickup(job, first_seen, deadline, now):
    return (
        job
        and job["status"] == "in_progress"
        and job["runner_id"]
        and job["runner_group_name"] == "ci-linux"
        and RUNNER.fullmatch(job["runner_name"] or "")
        and first_seen <= timestamp(job["started_at"]) <= deadline
        and now <= deadline
    )


def publish(route, controller, companion, branch, sha, deadline, job=None):
    run_id = companion["id"] if companion else 0
    expires = int(deadline + GRANT_GRACE) if route == "owned" else 0
    artifact = f"page-route-{route}-{run_id}-{expires}"
    receipt = {
        "route": route,
        "controller": controller,
        "companion": run_id,
        "attempt": 1,
        "ref": f"refs/heads/{branch}",
        "head_sha": sha,
        "suite": BRANCH.fullmatch(branch)[1],
        "deadline": int(deadline),
        "grant_expires": expires,
    }
    if job:
        receipt["owned_job"] = job["id"]
    Path("page-route.json").write_text(json.dumps(receipt) + "\n", encoding="utf-8")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        print(f"route={route}\nartifact={artifact}", file=output)
    print(f"Selected {route} for {sha} and {receipt['suite']} (companion run {run_id or 'none'})")


def select(controller, branch, sha):
    if os.environ.get("PAGE_SIDE_OWNED_ENABLED") != "true":
        print("Owned page runner is disabled")
        publish("hosted", controller, None, branch, sha, time.time())
        return

    companion = None
    try:
        run = api(f"runs/{controller}")
        if not matches_run(run, CONTROLLER, branch, sha):
            raise ValueError("controller identity mismatch")
        created = timestamp(run["created_at"])
    except READ_ERRORS:
        publish("hosted", controller, None, branch, sha, time.time())
        return

    deadline = created + DEADLINE
    pin = os.environ["PAGE_OWNED_WORKFLOW_SHA"]
    while time.time() < deadline:
        try:
            companion = find_run(COMPANION, branch, sha, deadline)
            if companion and pinned_call(companion, pin):
                companion_created = timestamp(companion["created_at"])
                job = own_job(companion["id"], deadline=deadline)
                if (
                    abs(companion_created - created) <= DEADLINE
                    and timely_pickup(job, companion_created, deadline, time.time())
                ):
                    publish("owned", controller, companion, branch, sha, deadline, job)
                    return
        except READ_ERRORS:
            # Recheck with the same deadline after a transient API failure.
            pass
        time.sleep(min(8, max(0, deadline - time.time())))
    publish("hosted", controller, companion, branch, sha, deadline)


def main():
    branch = os.environ["GITHUB_REF_NAME"]
    sha = os.environ["GITHUB_SHA"]
    if (
        os.environ["GITHUB_REPOSITORY"] != REPOSITORY
        or os.environ["GITHUB_EVENT_NAME"] != "push"
        or not BRANCH.fullmatch(branch)
        or not re.fullmatch(r"[0-9a-f]{40}", sha)
    ):
        sys.exit("Expected a supported page suite on an own-repository branch push")
    select(int(os.environ["GITHUB_RUN_ID"]), branch, sha)


if __name__ == "__main__":
    main()
