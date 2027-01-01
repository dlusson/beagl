import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
sys.path.insert(0, str(SCRIPTS))

import ci_gate
import ci_status


class WorkflowTests(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text()
        temporary = tempfile.TemporaryDirectory(prefix="beagl-ci-workflow-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_job_graph_and_always_gate(self):
        for job in ("quality", "debug-perft", "release-build", "release-perft", "release-validation", "ci-gate"):
            self.assertRegex(self.text, rf"(?m)^  {re.escape(job)}:$")
        self.assertEqual(len(re.findall(r"(?m)^    needs: release-build$", self.text)), 2)
        self.assertIn("needs: [quality, debug-perft, release-build, release-perft, release-validation]", self.text)
        self.assertIn("if: always()", self.text)
        self.assertIn("shell: bash -euo pipefail {0}", self.text)
        self.assertIn("PYTHONDONTWRITEBYTECODE: 1", self.text)
        self.assertNotIn("cancel-in-progress", self.text)

    def test_artifacts_pipefail_and_pinned_validation(self):
        for job in ("quality", "debug-perft", "release-build", "release-perft", "release-validation", "ci-gate"):
            identity = ci_status.artifact_name(job, "sha", 1, 2)
            prefix = identity.removesuffix("-sha-1-2")
            self.assertIn(f"name: {prefix}-${{{{ env.ARTIFACT_SUFFIX }}}}", self.text)
        self.assertEqual(self.text.count("if-no-files-found: error"), 6)
        self.assertEqual(self.text.count("--exact --ignored --nocapture"), 3)
        self.assertIn("pattern: ci-*-${{ env.ARTIFACT_SUFFIX }}", self.text)
        self.assertIn("7ab4879eda78de88f210d87c04c65f9ea274d20e18d4f1745c6a3ddd8ef35d7e", self.text)
        self.assertIn("091bf93dcf08e15d14b77bc2374d0a423982b32200e8add69f17bace3a34b31f", (SCRIPTS / "ci_checks.py").read_text())
        self.assertIn("python3 -m unittest discover -s scripts/tests", self.text)
        self.assertIn("cargo test --release -p engine --test perft --test perft_parallel --no-run", self.text)
        self.assertIn('"$RUNNER_TEMP/release-build/perft-parallel-test" --nocapture', self.text)
        for job, names in ci_gate.REQUIRED_EXITS.items():
            for name in names:
                self.assertIn(f'CI_EXIT_FILE="$RUNNER_TEMP/artifact/{name}"', self.text, f"{job}: missing {name}")
        for job, names in ci_gate.REQUIRED_REPORTS.items():
            for name in names:
                self.assertIn(f'--output "$RUNNER_TEMP/artifact/{name}"', self.text, f"{job}: missing {name}")

    def run_wrapper(self, command, cwd, env):
        exit_file = self.root / "command.exit"
        environment = os.environ.copy()
        environment.update(env)
        environment["CI_EXIT_FILE"] = str(exit_file)
        result = subprocess.run([str(SCRIPTS / "ci_run.sh"), command], cwd=cwd, env=environment, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        return result, exit_file

    def test_cache_identity_command_executes(self):
        artifact = self.root / "artifact"
        artifact.mkdir()
        github_env = self.root / "github.env"
        github_env.write_text("")
        command = 'rustc --version --verbose > "$RUNNER_TEMP/artifact/rustc-version.txt" && echo "RUSTC_DIGEST=$(sha256sum "$RUNNER_TEMP/artifact/rustc-version.txt" | awk "{print \\$1}")" >> "$GITHUB_ENV"'
        result, exit_file = self.run_wrapper(command, ROOT, {"RUNNER_TEMP": str(self.root), "GITHUB_ENV": str(github_env)})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(exit_file.read_text().strip(), "0")
        match = re.search(r"RUSTC_DIGEST=([0-9a-f]{64})", github_env.read_text())
        self.assertIsNotNone(match, github_env.read_text())
        self.assertTrue((artifact / "rustc-version.txt").read_text().strip())

    def test_binary_packaging_command_executes(self):
        self.assertIsNotNone(shutil.which("jq"))
        target = self.root / "target" / "release"
        target.mkdir(parents=True)
        (target / "engine").write_bytes(b"engine")
        (target / "bench").write_bytes(b"bench")
        harness = self.root / "harness"
        harness.write_bytes(b"harness")
        parallel_harness = self.root / "parallel-harness"
        parallel_harness.write_bytes(b"parallel-harness")
        artifact = self.root / "artifact"
        artifact.mkdir()
        (artifact / "validation-cargo-executable.json").write_text(json.dumps({"details": {"executable": str(harness)}}))
        (artifact / "validation-parallel-cargo-executable.json").write_text(json.dumps({"details": {"executable": str(parallel_harness)}}))
        command = 'cp target/release/engine "$RUNNER_TEMP/artifact/engine" && cp target/release/bench "$RUNNER_TEMP/artifact/bench" && cp "$(jq -r ".details.executable" "$RUNNER_TEMP/artifact/validation-cargo-executable.json")" "$RUNNER_TEMP/artifact/perft-test" && cp "$(jq -r ".details.executable" "$RUNNER_TEMP/artifact/validation-parallel-cargo-executable.json")" "$RUNNER_TEMP/artifact/perft-parallel-test" && chmod +x "$RUNNER_TEMP/artifact/engine" "$RUNNER_TEMP/artifact/bench" "$RUNNER_TEMP/artifact/perft-test" "$RUNNER_TEMP/artifact/perft-parallel-test" && cd "$RUNNER_TEMP/artifact" && sha256sum engine bench perft-test perft-parallel-test > SHA256SUMS'
        result, exit_file = self.run_wrapper(command, self.root, {"RUNNER_TEMP": str(self.root)})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(exit_file.read_text().strip(), "0")
        lines = (artifact / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(len(lines), 4)
        for line, name in zip(lines, ("engine", "bench", "perft-test", "perft-parallel-test"), strict=True):
            digest, filename = line.split("  ", 1)
            self.assertEqual(filename, name)
            self.assertEqual(digest, hashlib.sha256((artifact / name).read_bytes()).hexdigest())

    def test_metadata_accepts_clean_and_rejects_dirty_checkout(self):
        repo = self.root / "repo"
        (repo / "scripts").mkdir(parents=True)
        for name in ("ci_validate.py", "ci_checks.py"):
            shutil.copy2(SCRIPTS / name, repo / "scripts" / name)
        shutil.copy2(ROOT / ".gitignore", repo / ".gitignore")
        subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
        subprocess.run(["git", "config", "user.email", "vibe@mistral.ai"], cwd=repo, check=True)
        subprocess.run(["git", "config", "user.name", "Mistral Vibe"], cwd=repo, check=True)
        (repo / "tracked.txt").write_text("tracked\n")
        subprocess.run(["git", "add", "tracked.txt", ".gitignore", "scripts"], cwd=repo, check=True)
        message = "fixture\n\nGenerated by Mistral Vibe.\nCo-Authored-By: Mistral Vibe <vibe@mistral.ai>"
        subprocess.run(["git", "commit", "-q", "-m", message], cwd=repo, check=True)
        sha = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, text=True, stdout=subprocess.PIPE, check=True).stdout.strip()
        base = [sys.executable, str(repo / "scripts" / "ci_validate.py"), "metadata", "--job", "quality", "--expected-sha", sha, "--run-id", "1", "--run-attempt", "1", "--event", "push"]
        output = self.root / "metadata.json"
        environment = os.environ.copy()
        environment.pop("PYTHONDONTWRITEBYTECODE", None)
        result = subprocess.run([*base, "--output", str(output)], cwd=repo, env=environment, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(json.loads(output.read_text())["clean"])
        self.assertTrue(list((repo / "scripts" / "__pycache__").glob("*.pyc")), "test did not exercise in-repo bytecode generation")
        (repo / "dirty").write_text("dirty\n")
        result = subprocess.run([*base, "--output", str(output)], cwd=repo, env=environment, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        self.assertEqual(result.returncode, 1)


if __name__ == "__main__":
    unittest.main()
