from __future__ import annotations

from dataclasses import replace
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine
from test_acceptance import (
    BASE_BINARY,
    BASE_COMMIT,
    BASE_FINGERPRINT,
    CANDIDATE_COMMIT,
    CANDIDATE_FINGERPRINT,
    identity,
    sha,
)

import bench_compare.acceptance as acceptance
import bench_compare.workflow as workflow
from bench_compare.acceptance import (
    AcceptanceEvidenceError,
    validate_acceptance_identities,
    verify_acceptance_evidence,
)
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError


def approval_entry(root: Path, binary: str) -> dict[str, object]:
    diff = root / "candidate.diff"
    review = root / "review.md"
    diff.write_text("reviewed engine diff\n")
    review.write_text("independent candidate review\n")
    return {
        "engine_source_sha256": CANDIDATE_FINGERPRINT,
        "commits": [CANDIDATE_COMMIT],
        "binary_sha256": [binary],
        "reviewed_diff": "candidate.diff",
        "reviewed_diff_sha256": sha(diff),
        "review_evidence": "review.md",
        "review_evidence_sha256": sha(review),
    }


def manifest(root: Path, entries: list[dict[str, object]]) -> Path:
    path = root / "acceptance.json"
    path.write_text(json.dumps({
        "schema": 1,
        "protocol": "platform-first-phase-A",
        "accepted_base": {
            "commits": [BASE_COMMIT],
            "engine_source_sha256": BASE_FINGERPRINT,
            "binary_sha256": BASE_BINARY,
        },
        "approved_candidates": entries,
    }))
    return path


def acceptance_config(root: Path, name: str) -> CompareConfig:
    output = root / name
    output.mkdir()
    return CompareConfig(root=ROOT, output_dir=output, mode="acceptance")


class EarlyAcceptanceTests(unittest.TestCase):
    def config(self, root: Path) -> CompareConfig:
        executable = make_fake_engine(root, "engine")
        return CompareConfig(
            root=ROOT,
            output_dir=root / "output",
            base_binary=executable,
            candidate_binary=executable,
            allow_identical=True,
            mode="acceptance",
        )

    def test_wrong_pin_with_record_write_fault_preserves_both_errors(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            real_write_json = acceptance.write_json
            writes = 0

            def flaky_record_write(path: Path, value: object) -> None:
                nonlocal writes
                if Path(path).name == "acceptance-validation.json":
                    writes += 1
                    if writes == 2:
                        raise BenchError("injected acceptance record write fault")
                real_write_json(path, value)

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", "0" * 64),
                mock.patch.object(acceptance, "write_json", side_effect=flaky_record_write),
            ):
                with self.assertRaises(BenchError) as caught:
                    workflow.run_comparison(config)
            message = str(caught.exception)
            self.assertIn("SHA256", message)
            self.assertIn("injected acceptance record write fault", message)
            errors = (config.output_dir / "finalization-errors.json").read_text()
            self.assertIn("injected acceptance record write fault", errors)
            self.assertTrue((config.output_dir / "acceptance-evidence-after.json").is_file())
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")

    def test_corrupt_record_full_workflow_still_writes_after_state(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            real_write_json = acceptance.write_json
            writes = 0

            def corrupt_second_write(path: Path, value: object) -> None:
                nonlocal writes
                if Path(path).name == "acceptance-validation.json":
                    writes += 1
                    if writes == 2:
                        real_write_json(path, [])
                        return
                real_write_json(path, value)

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", "0" * 64),
                mock.patch.object(acceptance, "write_json", side_effect=corrupt_second_write),
            ):
                with self.assertRaises(BenchError) as caught:
                    workflow.run_comparison(config)
            self.assertNotIsInstance(caught.exception, KeyError)
            after_path = config.output_dir / "acceptance-evidence-after.json"
            self.assertTrue(after_path.is_file())
            after = json.loads(after_path.read_text())
            self.assertTrue(
                any("record observation failed" in error for error in after["errors"])
            )
            self.assertIsNotNone(after["actual_manifest_sha256"])

    def test_second_approval_evidence_failure_leaves_both_after_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = identity(root / "base", "1" * 64, BASE_COMMIT, "4" * 40, BASE_FINGERPRINT)
            approved_binary = "f" * 64
            entry = approval_entry(root, approved_binary)
            entry["reviewed_diff"] = str((root / "candidate.diff").resolve())
            entry["review_evidence"] = str((root / "review.md").resolve())
            manifest_path = manifest(root, [entry])
            trust_root = root / "trust"
            trusted_manifest = trust_root / "scripts/bench_compare/acceptance-v1.json"
            trusted_manifest.parent.mkdir(parents=True)
            trusted_manifest.write_bytes(manifest_path.read_bytes())
            candidate = identity(
                root / "frozen", approved_binary, CANDIDATE_COMMIT, "6" * 40,
                CANDIDATE_FINGERPRINT, origin="frozen-manifest",
            )
            kind = "distinct"
            config = replace(
                acceptance_config(root, "second-evidence-failure"), root=trust_root
            )
            (root / "review.md").unlink()
            with (
                mock.patch.object(acceptance, "_trusted_manifest", return_value=trusted_manifest),
                mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", sha(trusted_manifest)),
            ):
                with self.assertRaises(AcceptanceEvidenceError):
                    validate_acceptance_identities(
                        config, {"base": base, "candidate": candidate}, kind
                    )
            record = json.loads((config.output_dir / "acceptance-validation.json").read_text())
            approval = record["candidate_approval"]
            self.assertTrue(Path(approval["reviewed_diff"]).is_absolute())
            self.assertTrue(Path(approval["review_evidence"]).is_absolute())
            with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", sha(trusted_manifest)):
                with self.assertRaises(BenchError):
                    verify_acceptance_evidence(config.output_dir, trust_root)
            after = json.loads((config.output_dir / "acceptance-evidence-after.json").read_text())
            evidence = after["approval_evidence"]
            diff = evidence[str((root / "candidate.diff").resolve())]
            review = evidence[str((root / "review.md").resolve())]
            self.assertIsNotNone(diff["actual_sha256"])
            self.assertIsNone(review["actual_sha256"])
            self.assertIn("error", review)

    def test_valid_object_record_cannot_redirect_trust_root(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            entry = approval_entry(root, "f" * 64)
            entry["reviewed_diff"] = str((root / "candidate.diff").resolve())
            entry["review_evidence"] = str((root / "review.md").resolve())
            manifest_path = manifest(root, [entry])
            trust_root = root / "trust"
            pinned = trust_root / "scripts/bench_compare/acceptance-v1.json"
            pinned.parent.mkdir(parents=True)
            pinned.write_bytes(manifest_path.read_bytes())
            pinned_sha = sha(pinned)
            (root / "review.md").unlink()
            rogue = root / "rogue.json"
            rogue.write_text(json.dumps({"approved_candidates": []}))
            rogue_sha = sha(rogue)
            output = root / "output"
            output.mkdir()
            (output / "acceptance-validation.json").write_text(json.dumps({
                "manifest": str(rogue),
                "manifest_sha256": rogue_sha,
                "expected_manifest_sha256": rogue_sha,
                "candidate_approval": {},
            }))
            with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", pinned_sha):
                with self.assertRaises(BenchError):
                    verify_acceptance_evidence(output, trust_root)
            after = json.loads((output / "acceptance-evidence-after.json").read_text())
            self.assertEqual(after["manifest"], str(pinned.resolve()))
            self.assertEqual(after["expected_manifest_sha256"], pinned_sha)
            self.assertEqual(after["actual_manifest_sha256"], pinned_sha)
            self.assertTrue(any("path mismatch" in error for error in after["errors"]))
            self.assertTrue(any("pin mismatch" in error for error in after["errors"]))
            evidence = after["approval_evidence"]
            self.assertIn(str((root / "candidate.diff").resolve()), evidence)
            self.assertIn(str((root / "review.md").resolve()), evidence)
            self.assertIn("error", evidence[str((root / "review.md").resolve())])


if __name__ == "__main__":
    unittest.main()
