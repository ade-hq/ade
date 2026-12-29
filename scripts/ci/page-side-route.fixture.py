"""Exercise the actual pre-checkout grant step using synthetic GitHub receipts."""

from datetime import datetime, timezone
from http.client import RemoteDisconnected
import io
import json
import os
from pathlib import Path
import re
import runpy
from tempfile import TemporaryDirectory
from unittest.mock import Mock, patch
from urllib.parse import urlsplit


def iso(epoch):
    return datetime.fromtimestamp(epoch, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def grants_checkout(decision, picked_up, now, *, drops=(), waits=()):
    route = runpy.run_path("scripts/ci/page-side-route.py")
    created = 1800000000
    starts = created + picked_up
    job = {
        "status": "in_progress",
        "runner_id": 10,
        "runner_group_name": "ci-linux",
        "runner_name": "ci-probe-a-1-1800000000000000000",
        "started_at": iso(starts),
    }
    expected = picked_up <= 180
    assert bool(route["timely_pickup"](job, created, created + 180, starts)) == expected

    workflow = Path(".github/workflows/page-side-owned.yml").read_text(encoding="utf-8")
    block = re.search(r"python3 - <<'PY_GRANT'\n(.*?)^          PY_GRANT$", workflow, re.M | re.S)
    assert block, "Could not find the workflow's grant step"
    code = "\n".join(line[10:] for line in block[1].splitlines())
    repo = {"full_name": "ade-hq/ade"}
    branch = "real/page-side/webkit-3/fixture"
    sha = "a" * 40
    common = {
        "event": "push",
        "run_attempt": 1,
        "head_sha": sha,
        "head_branch": branch,
        "repository": repo,
        "head_repository": repo,
        "created_at": iso(created),
    }
    companion = {**common, "path": ".github/workflows/page-side-companion.yml", "id": 40}
    controller = {
        **common,
        "path": ".github/workflows/page-side.yml",
        "id": 41,
        "status": "completed",
    }
    if decision == "owned":
        artifacts = [{"name": f"page-route-owned-40-{created + 240}", "expired": False}]
    elif decision == "hosted":
        artifacts = [{"name": "page-route-hosted-40-0", "expired": False}]
    else:
        artifacts = []
    prefix = "/repos/ade-hq/ade/actions/"
    responses = {
        prefix + "runs/40": companion,
        prefix + "workflows/page-side.yml/runs": {
            "total_count": 1, "workflow_runs": [controller],
        },
        prefix + "runs/41/artifacts": {"artifacts": artifacts},
        prefix + "runs/40/attempts/1/jobs": {"jobs": [job]},
    }

    remaining_drops = list(drops)

    def api(request, **_):
        path = urlsplit(request.full_url).path
        if remaining_drops and path == prefix + remaining_drops[0]:
            remaining_drops.pop(0)
            raise RemoteDisconnected("fixture dropped the grant read")
        return io.StringIO(json.dumps(responses[path]))

    def sleep(seconds):
        nonlocal now
        now += seconds

    with TemporaryDirectory() as folder:
        output = Path(folder) / "output"
        environment = {
            "GITHUB_RUN_ID": "40",
            "GITHUB_REF_NAME": branch,
            "GITHUB_SHA": sha,
            "GH_TOKEN": "fixture",
            "GITHUB_OUTPUT": str(output),
        }
        with (
            patch.dict(os.environ, environment),
            patch("urllib.request.urlopen", api),
            patch("time.time", side_effect=lambda: created + now),
            patch("time.sleep", side_effect=sleep) as wait,
        ):
            try:
                exec(compile(code, "owned grant step", "exec"), {})
            except SystemExit as refusal:
                assert refusal.code == "Missing or expired page route grant. Checkout did not run."
                assert not output.exists(), "A refused attempt set the checkout gate"
        assert not remaining_drops
        assert tuple(call.args[0] for call in wait.call_args_list) == waits
        return output.exists() and output.read_text(encoding="utf-8") == "granted=true\n"


assert grants_checkout("owned", picked_up=90, now=100)
assert not grants_checkout("hosted", picked_up=181, now=182)
assert not grants_checkout("missing", picked_up=181, now=182)
assert not grants_checkout("owned", picked_up=181, now=182)
assert not grants_checkout("owned", picked_up=90, now=241)
print("Timely grant accepted. Late, missing and expired grants refused before checkout.")


def dropped_grant_reads():
    assert grants_checkout("owned", picked_up=90, now=100, drops=("runs/40",), waits=(5,))
    assert grants_checkout(
        "owned", picked_up=90, now=100,
        drops=("workflows/page-side.yml/runs", "runs/41/artifacts", "runs/40/attempts/1/jobs"),
        waits=(5, 5, 5),
    )
    assert not grants_checkout(
        "owned", picked_up=90, now=229, drops=("runs/41/artifacts",) * 3, waits=(5, 5, 1),
    )


dropped_grant_reads()
print("Dropped grant reads retry. An outage through the cutoff refuses checkout.")

select = runpy.run_path("scripts/ci/page-side-route.py")["select"]
for setting in ({}, {"PAGE_SIDE_OWNED_ENABLED": "false"}):
    publish = Mock()
    api = Mock(side_effect=AssertionError("Disabled routing contacted the runner API"))
    with (
        patch.dict(os.environ, setting, clear=True),
        patch.dict(select.__globals__, {"publish": publish, "api": api}),
    ):
        select(41, "real/page-side/webkit-3/fixture", "a" * 40)
    api.assert_not_called()
    publish.assert_called_once()
    assert publish.call_args.args[:3] == ("hosted", 41, None)
print("An unset or false switch selects GitHub immediately.")


def dropped_read_routes(first_read):
    route = runpy.run_path("scripts/ci/page-side-route.py")
    select = route["select"]
    created = 1800000000
    now = created + 160
    branch = "real/page-side/webkit-3/fixture"
    sha = "a" * 40
    repo = {"full_name": "ade-hq/ade"}
    run = {
        "event": "push",
        "path": ".github/workflows/page-side.yml",
        "head_branch": branch,
        "head_sha": sha,
        "run_attempt": 1,
        "repository": repo,
        "head_repository": repo,
        "created_at": iso(created),
    }
    reads = []

    def urlopen(request, **_):
        path = urlsplit(request.full_url).path
        reads.append(path)
        if len(reads) == (1 if first_read else 2):
            raise RemoteDisconnected("fixture dropped the connection")
        receipt = run if path.endswith("/runs/41") else {
            "workflow_runs": [], "total_count": 0,
        }
        return io.StringIO(json.dumps(receipt))

    def sleep(seconds):
        nonlocal now
        now += seconds

    publish = Mock()
    with (
        patch.dict(os.environ, {
            "PAGE_SIDE_OWNED_ENABLED": "true",
            "PAGE_OWNED_WORKFLOW_SHA": "b" * 40,
            "GH_TOKEN": "fixture",
        }, clear=True),
        patch.dict(select.__globals__, {"urlopen": urlopen, "publish": publish}),
        patch("time.time", side_effect=lambda: now),
        patch("time.sleep", side_effect=sleep) as wait,
    ):
        select(41, branch, sha)
    publish.assert_called_once_with(
        "hosted", 41, None, branch, sha, created + (160 if first_read else 180),
    )
    assert reads[0] == "/repos/ade-hq/ade/actions/runs/41"
    if first_read:
        wait.assert_not_called()
        assert len(reads) == 1
    else:
        assert reads[1:] == ["/repos/ade-hq/ade/actions/workflows/page-side-companion.yml/runs"] * 3
        assert [call.args[0] for call in wait.call_args_list] == [8, 8, 4]


dropped_read_routes(first_read=True)
dropped_read_routes(first_read=False)
print("Dropped first read selects GitHub immediately. A dropped poll retries until the cutoff.")
