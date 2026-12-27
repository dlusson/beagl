import hashlib
import io
import json
from pathlib import Path
import sys
import unittest
import urllib.request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import ci_status as status

SHA = "0123456789abcdef0123456789abcdef01234567"
RUN_ID = 123
ATTEMPT = 2


def gate_zip(empty_producers=False):
    metadata = {
        "schema": "beagl-ci-metadata-v1", "job": "ci-gate", "sha": SHA, "head_sha": SHA,
        "run_id": RUN_ID, "run_attempt": ATTEMPT, "clean": True,
    }
    producers = {}
    for job in status.PRODUCER_JOBS:
        if empty_producers:
            producers[job] = {}
            continue
        details = {
            "exit_files": sorted(status.REQUIRED_EXITS[job]),
            "reports": sorted(status.REQUIRED_REPORTS[job]),
        }
        for key in status.REQUIRED_DETAIL_KEYS[job]:
            details[key] = {"synthetic": True}
        producers[job] = {"directory": status.artifact_name(job, SHA, RUN_ID, ATTEMPT), "details": details}
    validation = {
        "schema": "beagl-ci-gate-v1", "status": "pass", "sha": SHA,
        "run_id": RUN_ID, "run_attempt": ATTEMPT,
        "needs": {job: "success" for job in status.PRODUCER_JOBS},
        "jobs": producers,
    }
    contents = {
        "metadata.json": json.dumps(metadata).encode(),
        "metadata.exit": b"0\n",
        "validation.json": json.dumps(validation).encode(),
        "validation.exit": b"0\n",
        "manifest.exit": b"0\n",
    }
    files = {name: hashlib.sha256(contents[name]).hexdigest() for name in ("metadata.json", "metadata.exit", "validation.json", "validation.exit")}
    manifest = {
        "schema": "beagl-ci-artifact-manifest-v1", "job": "ci-gate", "sha": SHA,
        "run_id": RUN_ID, "run_attempt": ATTEMPT, "files": files,
    }
    contents["artifact-manifest.json"] = json.dumps(manifest).encode()
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w") as archive:
        for name, data in contents.items():
            archive.writestr(name, data)
    return output.getvalue()


def make_run(state="completed", conclusion="success"):
    return {
        "id": RUN_ID, "name": "Engine CI", "head_sha": SHA, "run_attempt": ATTEMPT,
        "status": state, "conclusion": conclusion, "html_url": "https://example.invalid/run",
    }


def make_jobs(conclusion="success"):
    return [
        {"name": job, "status": "completed", "conclusion": conclusion, "head_sha": SHA, "run_id": RUN_ID, "run_attempt": ATTEMPT}
        for job in status.JOB_NAMES
    ]


def make_artifacts(raw, attempt=ATTEMPT):
    artifacts = []
    for index, job in enumerate(status.JOB_NAMES, start=1):
        digest = hashlib.sha256(raw).hexdigest() if job == "ci-gate" else "0" * 64
        artifacts.append({
            "id": 1000 + index,
            "name": status.artifact_name(job, SHA, RUN_ID, attempt),
            "expired": False,
            "digest": "sha256:" + digest,
            "workflow_run": {"id": RUN_ID, "head_sha": SHA},
        })
    return artifacts


class FakeClient:
    def __init__(self, run=None, jobs=None, artifacts=None, raw=None, runs=None):
        self.run = run or make_run()
        self.raw = raw if raw is not None else gate_zip()
        self.jobs = jobs if jobs is not None else make_jobs()
        self.artifacts = artifacts if artifacts is not None else make_artifacts(self.raw)
        self.runs = runs if runs is not None else [self.run]
        self.calls = 0
        self.api_failures = 0

    def get_run(self, run_id):
        self.calls += 1
        return self.run

    def list_runs(self):
        self.calls += 1
        return self.runs

    def get_jobs(self, run_id):
        self.calls += 1
        if self.api_failures:
            self.api_failures -= 1
            raise status.ApiError("synthetic transient API error")
        return self.jobs

    def get_artifacts(self, run_id):
        return self.artifacts

    def get_artifact_zip(self, artifact_id):
        return self.raw


class FakeClock:
    def __init__(self):
        self.now = 0.0
        self.sleeps = []

    def __call__(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.now += seconds


class StatusTests(unittest.TestCase):
    def test_happy_path_exact_jobs_artifacts_and_gate_zip(self):
        client = FakeClient()
        report = status.evaluate(client, SHA, RUN_ID)
        self.assertEqual(report["status"], "success")
        self.assertEqual(len(report["jobs"]), 6)
        self.assertEqual(len(report["artifacts"]), 6)
        self.assertEqual(report["gate"]["artifact_sha256"], hashlib.sha256(client.raw).hexdigest())
        older = dict(client.artifacts[0])
        older["id"] = 2000
        older["name"] = status.artifact_name("quality", SHA, RUN_ID, ATTEMPT - 1)
        client.artifacts.append(older)
        report = status.evaluate(client, SHA, RUN_ID)
        self.assertEqual(report["superseded_artifacts"], [older["name"]])
        self.assertEqual(len(report["artifacts"]), 6)
        rogue = dict(client.artifacts[0])
        rogue["id"] = 2001
        rogue["name"] += "-unexpected"
        client.artifacts.append(rogue)
        with self.assertRaises(status.StatusError):
            status.evaluate(client, SHA, RUN_ID)
        future_client = FakeClient()
        future = dict(future_client.artifacts[0])
        future["id"] = 2002
        future["name"] = status.artifact_name("quality", SHA, RUN_ID, ATTEMPT + 1)
        future_client.artifacts.append(future)
        with self.assertRaises(status.StatusError):
            status.evaluate(future_client, SHA, RUN_ID)
        attempt_one = make_artifacts(gate_zip(), attempt=1)
        current, superseded = status.validate_artifacts(attempt_one, SHA, RUN_ID, 1)
        self.assertEqual(len(current), 6)
        self.assertEqual(superseded, [])
        attempt_zero = dict(attempt_one[0])
        attempt_zero["name"] = status.artifact_name("quality", SHA, RUN_ID, 0)
        attempt_one.append(attempt_zero)
        with self.assertRaises(status.StatusError):
            status.validate_artifacts(attempt_one, SHA, RUN_ID, 1)

    def test_run_selection_rejects_ambiguity_and_bad_sha(self):
        run = make_run()
        with self.assertRaises(status.StatusError):
            status.evaluate(FakeClient(runs=[run, run]), SHA, None)
        with self.assertRaises(ValueError):
            status.expected_sha("abc123")

    def test_terminal_conclusions_are_red(self):
        for conclusion in ("failure", "neutral", "skipped", "cancelled", "timed_out"):
            with self.subTest(conclusion=conclusion), self.assertRaises(status.StatusError):
                status.evaluate(FakeClient(jobs=make_jobs(conclusion)), SHA, RUN_ID)
        with self.assertRaises(status.StatusError):
            status.evaluate(FakeClient(run=make_run(conclusion="failure")), SHA, RUN_ID)

    def test_missing_duplicate_and_wrong_identities_are_red(self):
        with self.assertRaises(status.StatusError):
            status.evaluate(FakeClient(jobs=make_jobs()[:-1]), SHA, RUN_ID)
        with self.assertRaises(status.StatusError):
            status.evaluate(FakeClient(jobs=make_jobs() + [make_jobs()[0]]), SHA, RUN_ID)
        client = FakeClient()
        client.artifacts = client.artifacts[:-1]
        with self.assertRaises(status.StatusError):
            status.evaluate(client, SHA, RUN_ID)
        client = FakeClient()
        client.artifacts[0]["workflow_run"]["head_sha"] = "f" * 40
        with self.assertRaises(status.StatusError):
            status.evaluate(client, SHA, RUN_ID)
        client = FakeClient(run=make_run())
        client.run["name"] = "Other Workflow"
        with self.assertRaises(status.StatusError):
            status.evaluate(client, SHA, RUN_ID)

    def test_gate_zip_tampering_and_digest_mismatch_are_red(self):
        raw = gate_zip()
        client = FakeClient(raw=raw)
        client.artifacts[-1]["digest"] = "sha256:" + "0" * 64
        with self.assertRaises(status.StatusError):
            status.evaluate(client, SHA, RUN_ID)
        with self.assertRaises(status.StatusError):
            status.validate_gate_zip(b"not a zip", SHA, RUN_ID, ATTEMPT)
        with self.assertRaises(status.StatusError):
            status.validate_gate_zip(gate_zip(empty_producers=True), SHA, RUN_ID, ATTEMPT)
        client = FakeClient()
        client.raw = client.raw[:-10]
        with self.assertRaises((status.StatusError, zipfile.BadZipFile)):
            status.evaluate(client, SHA, RUN_ID)

    def test_pending_then_green_and_transient_api_retry(self):
        client = FakeClient(run=make_run(state="in_progress", conclusion=None))
        original_get_run = client.get_run
        def alternating_run(run_id):
            client.calls += 1
            if client.calls == 1:
                return make_run(state="in_progress", conclusion=None)
            return make_run()
        client.get_run = alternating_run
        clock = FakeClock()
        report = status.wait_for_green(client, SHA, RUN_ID, 20, 5, clock, clock.sleep)
        self.assertEqual(report["status"], "success")
        self.assertEqual(clock.sleeps, [5.0])
        client = FakeClient()
        client.api_failures = 1
        report = status.wait_for_green(client, SHA, RUN_ID, 20, 5, FakeClock(), FakeClock().sleep)
        self.assertEqual(report["status"], "success")

    def test_deadline_and_persistent_api_failure_are_distinct(self):
        client = FakeClient(run=make_run(state="in_progress", conclusion=None))
        clock = FakeClock()
        with self.assertRaises(status.DeadlineExceeded):
            status.wait_for_green(client, SHA, RUN_ID, 5, 5, clock, clock.sleep)
        client = FakeClient()
        client.api_failures = 100
        clock = FakeClock()
        with self.assertRaises(status.ApiError):
            status.wait_for_green(client, SHA, RUN_ID, 5, 5, clock, clock.sleep)

    def test_cross_origin_redirect_strips_authorization(self):
        handler = status.SafeRedirectHandler()
        request = urllib.request.Request(
            "https://api.github.com/run",
            headers={"Authorization": "Bearer secret", "X-Test": "kept"},
        )
        cross_origin = handler.redirect_request(request, None, 302, "Found", {}, "https://blob.core.windows.net/signed")
        cross_headers = {key.lower(): value for key, value in cross_origin.headers.items()}
        self.assertNotIn("authorization", cross_headers)
        self.assertEqual(cross_headers["x-test"], "kept")
        same_origin = handler.redirect_request(request, None, 302, "Found", {}, "https://api.github.com/other")
        same_headers = {key.lower(): value for key, value in same_origin.headers.items()}
        self.assertEqual(same_headers["authorization"], "Bearer secret")

    def test_pagination_follows_next_links(self):
        client = status.GitHubClient("owner/repo")
        first = [{"id": index} for index in range(100)]
        responses = {
            1: ({"workflow_runs": first}, {"Link": '<https://example.invalid/page/2>; rel="next"'}),
            2: ({"workflow_runs": [{"id": 100}]}, {}),
        }
        calls = []
        def fake_json(path, params=None):
            calls.append(params["page"])
            return responses[params["page"]]
        client._json = fake_json
        items = client._paginated("/runs", "workflow_runs")
        self.assertEqual(len(items), 101)
        self.assertEqual(calls, [1, 2])


if __name__ == "__main__":
    unittest.main()
