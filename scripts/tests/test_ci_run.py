import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "ci_run.sh"


class CiRunTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="beagl-ci-run-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def run_command(self, command, exit_name="command.exit", args=None):
        exit_file = self.root / exit_name
        env = os.environ.copy()
        env["CI_EXIT_FILE"] = str(exit_file)
        result = subprocess.run(
            [str(SCRIPT), *(args if args is not None else [command])],
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            check=False,
        )
        return result, exit_file

    def test_successful_pipeline_and_exit_capture(self):
        log = self.root / "success.log"
        result, exit_file = self.run_command(f"printf 'ok\\n' | tee {shlex.quote(str(log))}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(exit_file.read_text().strip(), "0")
        self.assertEqual(log.read_text(), "ok\n")
        self.assertIn("ci_run:", result.stdout)

    def test_left_hand_pipeline_failure_propagates(self):
        log = self.root / "left.log"
        result, exit_file = self.run_command(f"false | tee {shlex.quote(str(log))}")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(exit_file.read_text().strip(), str(result.returncode))

    def test_right_hand_and_tee_failures_propagate(self):
        for name, command in (
            ("right", "true | false"),
            ("tee", f"printf x | tee {shlex.quote(str(self.root / 'missing' / 'out.log'))}"),
        ):
            with self.subTest(name=name):
                result, exit_file = self.run_command(command, f"{name}.exit")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(exit_file.read_text().strip(), str(result.returncode))

    def test_stderr_and_exit_status_are_preserved(self):
        result, exit_file = self.run_command("printf 'problem\\n' >&2; exit 7")
        self.assertEqual(result.returncode, 7)
        self.assertIn("problem", result.stderr)
        self.assertEqual(exit_file.read_text().strip(), "7")

    def test_command_not_found_is_not_hidden(self):
        result, exit_file = self.run_command("beagl-command-that-does-not-exist")
        self.assertEqual(result.returncode, 127)
        self.assertEqual(exit_file.read_text().strip(), "127")

    def test_usage_error(self):
        result, _ = self.run_command("", args=[])
        self.assertEqual(result.returncode, 2)
        self.assertIn("Usage:", result.stderr)


if __name__ == "__main__":
    unittest.main()
