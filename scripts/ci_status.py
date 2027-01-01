#!/usr/bin/env python3
"""Fail-closed GitHub Actions status and artifact verification for Beagl CI."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import PurePosixPath
import re
import stat
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

from ci_gate import PRODUCER_JOBS, REQUIRED_EXITS, REQUIRED_REPORTS

JOB_NAMES = (*PRODUCER_JOBS, "ci-gate")
REQUIRED_DETAIL_KEYS = {
    "quality": ("workspace", "test_list", "parallel_test_list", "python_tests"),
    "debug-perft": ("depth_4", "depth_5"),
    "release-build": ("binaries",),
    "release-perft": ("depth_6", "parallel_perft"),
    "release-validation": ("compliance_raw", "compliance_script", "bench", "bench_second", "smoke", "fastchess"),
}
SHA_RE = re.compile(r"[0-9a-f]{40}")
HASH_RE = re.compile(r"[0-9a-f]{64}")


class StatusError(RuntimeError):
    """A terminal CI or evidence-contract failure."""


class Pending(StatusError):
    """The run is not complete yet."""


class ApiError(RuntimeError):
    """A transient or persistent GitHub API failure."""


class DeadlineExceeded(RuntimeError):
    pass


def require(condition: bool, message: str, error=StatusError) -> None:
    if not condition:
        raise error(message)


def expected_sha(value: str) -> str:
    require(SHA_RE.fullmatch(value) is not None, "SHA must be exactly 40 lowercase hex characters", ValueError)
    return value


def artifact_name(job: str, sha: str, run_id: int, attempt: int) -> str:
    prefix = "ci-gate" if job == "ci-gate" else f"ci-{job}"
    return f"{prefix}-{sha}-{run_id}-{attempt}"


def safe_zip_name(value: str) -> bool:
    path = PurePosixPath(value)
    return bool(value) and not path.is_absolute() and ".." not in path.parts and "\\" not in value


def origin(url: str) -> tuple[str, str]:
    parsed = urllib.parse.urlparse(url)
    return parsed.scheme.lower(), parsed.netloc.lower()


class SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if redirected is not None and origin(req.full_url) != origin(newurl):
            for header_map in (redirected.headers, redirected.unredirected_hdrs):
                for key in list(header_map):
                    if key.lower() == "authorization":
                        del header_map[key]
        return redirected


class GitHubClient:
    def __init__(self, repo: str, base_url: str = "https://api.github.com", token: str | None = None):
        self.repo = repo
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.opener = urllib.request.build_opener(SafeRedirectHandler())

    def _request(self, path: str, params: dict | None = None) -> tuple[object, object]:
        url = path if path.startswith("http") else self.base_url + path
        if params:
            url += ("&" if "?" in url else "?") + urllib.parse.urlencode(params)
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "beagl-ci-status", "X-GitHub-Api-Version": "2022-11-28"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        request = urllib.request.Request(url, headers=headers)
        try:
            with self.opener.open(request, timeout=30) as response:
                return response.read(), response.headers
        except (urllib.error.URLError, urllib.error.HTTPError, TimeoutError) as error:
            raise ApiError(f"GitHub request failed: {url}: {error}") from error

    def _json(self, path: str, params: dict | None = None) -> tuple[object, object]:
        raw, headers = self._request(path, params)
        try:
            return json.loads(raw), headers
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise ApiError(f"invalid GitHub JSON from {path}: {error}") from error

    def _paginated(self, path: str, key: str) -> list:
        items = []
        page = 1
        while True:
            data, headers = self._json(path, {"per_page": 100, "page": page})
            require(isinstance(data, dict) and isinstance(data.get(key), list), f"invalid paginated response for {path}", ApiError)
            page_items = data[key]
            items.extend(page_items)
            link = headers.get("Link", "")
            if len(page_items) < 100 or 'rel="next"' not in link:
                return items
            page += 1

    def get_run(self, run_id: int) -> dict:
        data, _ = self._json(f"/repos/{self.repo}/actions/runs/{run_id}")
        require(isinstance(data, dict), "invalid run response", ApiError)
        return data

    def list_runs(self) -> list:
        return self._paginated(f"/repos/{self.repo}/actions/runs", "workflow_runs")

    def get_jobs(self, run_id: int) -> list:
        return self._paginated(f"/repos/{self.repo}/actions/runs/{run_id}/jobs", "jobs")

    def get_artifacts(self, run_id: int) -> list:
        return self._paginated(f"/repos/{self.repo}/actions/runs/{run_id}/artifacts", "artifacts")

    def get_artifact_zip(self, artifact_id: int) -> bytes:
        raw, _ = self._request(f"/repos/{self.repo}/actions/artifacts/{artifact_id}/zip")
        return raw


def validate_run(run: dict, sha: str, run_id: int | None) -> tuple[int, int]:
    require(run.get("name") == "Engine CI", f"workflow mismatch: {run.get('name')}")
    require(run.get("head_sha") == sha, f"run SHA mismatch: {run.get('head_sha')}")
    actual_id = run.get("id")
    require(isinstance(actual_id, int) and actual_id > 0, "invalid run ID")
    if run_id is not None:
        require(actual_id == run_id, f"run ID mismatch: {actual_id} != {run_id}")
    attempt = run.get("run_attempt")
    require(isinstance(attempt, int) and attempt > 0, "invalid run attempt")
    return actual_id, attempt


def validate_jobs(jobs: list, sha: str, run_id: int, attempt: int, complete: bool) -> None:
    names = [job.get("name") for job in jobs]
    require(len(names) == len(set(names)), "duplicate job names")
    require(set(names) <= set(JOB_NAMES), f"unexpected jobs: {sorted(set(names) - set(JOB_NAMES))}")
    if complete:
        require(set(names) == set(JOB_NAMES), f"required job set mismatch: {sorted(names)}")
    for job in jobs:
        require(job.get("head_sha") == sha, f"job SHA mismatch: {job.get('name')}")
        require(job.get("run_id") == run_id, f"job run ID mismatch: {job.get('name')}")
        require(job.get("run_attempt") == attempt, f"job attempt mismatch: {job.get('name')}")
        status = job.get("status")
        conclusion = job.get("conclusion")
        if status == "completed":
            require(conclusion == "success", f"job {job.get('name')} conclusion is {conclusion}")
        else:
            require(conclusion in (None, ""), f"pending job {job.get('name')} has conclusion {conclusion}")


def validate_artifacts(artifacts: list, sha: str, run_id: int, attempt: int) -> tuple[dict, list[str]]:
    expected = {artifact_name(job, sha, run_id, attempt) for job in JOB_NAMES}
    require(all(isinstance(artifact, dict) for artifact in artifacts), "artifact is not an object")
    names = [artifact.get("name") for artifact in artifacts]
    require(all(isinstance(name, str) for name in names), "artifact name is not a string")
    require(len(names) == len(set(names)), "duplicate artifact names")
    prefixes = "|".join(re.escape("ci-gate" if job == "ci-gate" else f"ci-{job}") for job in JOB_NAMES)
    older_pattern = re.compile(rf"(?:{prefixes})-{re.escape(sha)}-{run_id}-([1-9]\d*)")
    current = {}
    superseded = []
    for artifact in artifacts:
        require(isinstance(artifact, dict), "artifact is not an object")
        name = artifact.get("name")
        identity = artifact.get("workflow_run")
        require(isinstance(identity, dict) and identity.get("id") == run_id and identity.get("head_sha") == sha, f"artifact run identity mismatch: {name}")
        require(isinstance(artifact.get("expired"), bool), f"artifact expiry missing: {name}")
        digest = artifact.get("digest", "")
        require(isinstance(digest, str) and digest.startswith("sha256:") and HASH_RE.fullmatch(digest.removeprefix("sha256:")) is not None, f"artifact digest missing: {name}")
        require(isinstance(artifact.get("id"), int) and artifact["id"] > 0, "invalid artifact ID")
        if name in expected:
            require(artifact["expired"] is False, f"artifact expired: {name}")
            current[name] = artifact
        else:
            match = older_pattern.fullmatch(name)
            require(match is not None and int(match.group(1)) < attempt, f"unexpected or non-superseded artifact: {name}")
            superseded.append(name)
    require(set(current) == expected, f"current-attempt artifact set mismatch: {sorted(current)}")
    return current, sorted(superseded)


def validate_gate_zip(raw: bytes, sha: str, run_id: int, attempt: int) -> dict:
    try:
        archive = zipfile.ZipFile(io.BytesIO(raw))
    except zipfile.BadZipFile as error:
        raise StatusError(f"invalid gate artifact ZIP: {error}") from error
    infos = archive.infolist()
    names = [info.filename for info in infos]
    require(len(names) == len(set(names)), "duplicate gate ZIP entries")
    for info in infos:
        require(not info.is_dir() and safe_zip_name(info.filename), f"unsafe gate ZIP entry: {info.filename}")
        require(not stat.S_ISLNK(info.external_attr >> 16), f"symlinked gate ZIP entry: {info.filename}")
    expected_files = {"metadata.json", "metadata.exit", "validation.json", "validation.exit"}
    expected_names = expected_files | {"artifact-manifest.json", "manifest.exit"}
    require(set(names) == expected_names, f"gate artifact file set mismatch: {sorted(names)}")
    require(archive.testzip() is None, "gate ZIP CRC failure")
    contents = {name: archive.read(name) for name in names}
    for name in ("metadata.exit", "validation.exit", "manifest.exit"):
        require(contents[name].decode().strip() == "0", f"gate {name} is not zero")
    manifest = json.loads(contents["artifact-manifest.json"])
    require(manifest.get("schema") == "beagl-ci-artifact-manifest-v1", "gate manifest schema mismatch")
    require(manifest.get("job") == "ci-gate" and manifest.get("sha") == sha, "gate manifest identity mismatch")
    require(manifest.get("run_id") == run_id and manifest.get("run_attempt") == attempt, "gate manifest run mismatch")
    files = manifest.get("files")
    require(isinstance(files, dict) and set(files) == expected_files, "gate manifest file set mismatch")
    for name, expected in files.items():
        require(isinstance(expected, str) and HASH_RE.fullmatch(expected) is not None, f"invalid gate manifest hash for {name}")
        require(hashlib.sha256(contents[name]).hexdigest() == expected, f"gate artifact hash mismatch: {name}")
    metadata = json.loads(contents["metadata.json"])
    require(metadata.get("schema") == "beagl-ci-metadata-v1" and metadata.get("job") == "ci-gate", "gate metadata schema/job mismatch")
    require(metadata.get("sha") == sha and metadata.get("head_sha") == sha and metadata.get("clean") is True, "gate checkout metadata mismatch")
    require(metadata.get("run_id") == run_id and metadata.get("run_attempt") == attempt, "gate metadata run mismatch")
    validation = json.loads(contents["validation.json"])
    require(validation.get("schema") == "beagl-ci-gate-v1" and validation.get("status") == "pass", "gate validation did not pass")
    require(validation.get("sha") == sha and validation.get("run_id") == run_id and validation.get("run_attempt") == attempt, "gate validation identity mismatch")
    require(validation.get("needs") == {job: "success" for job in PRODUCER_JOBS}, "gate needs results mismatch")
    producer_reports = validation.get("jobs")
    require(isinstance(producer_reports, dict) and set(producer_reports) == set(PRODUCER_JOBS), "gate producer report set mismatch")
    for job in PRODUCER_JOBS:
        producer = producer_reports[job]
        require(isinstance(producer, dict), f"gate producer {job} report is malformed")
        require(producer.get("directory") == artifact_name(job, sha, run_id, attempt), f"gate producer {job} directory mismatch")
        details = producer.get("details")
        require(isinstance(details, dict), f"gate producer {job} details missing")
        exit_files, reports = details.get("exit_files"), details.get("reports")
        require(isinstance(exit_files, list) and all(isinstance(name, str) for name in exit_files), f"gate producer {job} exit list malformed")
        require(isinstance(reports, list) and all(isinstance(name, str) for name in reports), f"gate producer {job} report list malformed")
        require(REQUIRED_EXITS[job] <= set(exit_files), f"gate producer {job} required exits missing")
        require(REQUIRED_REPORTS[job] <= set(reports), f"gate producer {job} required reports missing")
        for key in REQUIRED_DETAIL_KEYS[job]:
            require(isinstance(details.get(key), dict) and details[key], f"gate producer {job} semantic detail {key} missing")
    return {"artifact_sha256": hashlib.sha256(raw).hexdigest(), "files": files}


def evaluate(client: GitHubClient, sha: str, requested_run_id: int | None) -> dict:
    if requested_run_id is None:
        matches = [run for run in client.list_runs() if run.get("head_sha") == sha and run.get("name") == "Engine CI"]
        require(len(matches) == 1, f"expected exactly one Engine CI run for {sha}, found {len(matches)}")
        run = matches[0]
    else:
        run = client.get_run(requested_run_id)
    run_id, attempt = validate_run(run, sha, requested_run_id)
    complete = run.get("status") == "completed"
    jobs = client.get_jobs(run_id)
    validate_jobs(jobs, sha, run_id, attempt, complete)
    if not complete:
        raise Pending(f"run {run_id} status is {run.get('status')}")
    require(run.get("conclusion") == "success", f"run conclusion is {run.get('conclusion')}")
    artifacts, superseded = validate_artifacts(client.get_artifacts(run_id), sha, run_id, attempt)
    gate_name = artifact_name("ci-gate", sha, run_id, attempt)
    gate_raw = client.get_artifact_zip(artifacts[gate_name]["id"])
    gate = validate_gate_zip(gate_raw, sha, run_id, attempt)
    require(gate["artifact_sha256"] == artifacts[gate_name]["digest"].removeprefix("sha256:"), "gate ZIP digest does not match API digest")
    return {"status": "success", "run_id": run_id, "run_attempt": attempt, "sha": sha, "url": run.get("html_url"), "jobs": sorted(JOB_NAMES), "artifacts": sorted(artifacts), "superseded_artifacts": superseded, "gate": gate}


def wait_for_green(client: GitHubClient, sha: str, run_id: int | None, deadline_seconds: float, poll_seconds: float, clock=time.monotonic, sleeper=time.sleep) -> dict:
    require(deadline_seconds > 0 and poll_seconds >= 0, "deadline must be positive and poll nonnegative", ValueError)
    deadline = clock() + deadline_seconds
    last_api_error = None
    last_pending = None
    while True:
        try:
            return evaluate(client, sha, run_id)
        except Pending as error:
            last_pending = error
            last_api_error = None
        except ApiError as error:
            last_api_error = error
            last_pending = None
        remaining = deadline - clock()
        if remaining <= 0:
            if last_api_error is not None:
                raise ApiError(f"API failure persisted until deadline: {last_api_error}") from last_api_error
            raise DeadlineExceeded(f"CI did not become green before deadline: {last_pending}")
        sleeper(min(poll_seconds, remaining))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("sha")
    parser.add_argument("run_id", type=int, nargs="?")
    args = parser.parse_args()
    try:
        sha = expected_sha(args.sha)
        deadline = float(os.environ.get("DEADLINE_SECONDS", "3600"))
        poll = float(os.environ.get("POLL_SECONDS", "10"))
        if deadline <= 0 or poll < 0:
            raise ValueError("invalid deadline/poll seconds")
        repo = os.environ.get("REPO", "dlusson/beagl")
        client = GitHubClient(repo, os.environ.get("API_URL", "https://api.github.com"), os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN"))
    except ValueError as error:
        print(f"usage: {error}", file=sys.stderr)
        return 2
    try:
        report = wait_for_green(client, sha, args.run_id, deadline, poll)
    except StatusError as error:
        print(f"CI/contract red: {error}", file=sys.stderr)
        return 1
    except ApiError as error:
        print(f"GitHub API failure: {error}", file=sys.stderr)
        return 3
    except DeadlineExceeded as error:
        print(f"deadline: {error}", file=sys.stderr)
        return 4
    except (KeyError, TypeError, json.JSONDecodeError, UnicodeDecodeError) as error:
        print(f"CI/contract red: malformed evidence: {error}", file=sys.stderr)
        return 1
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
