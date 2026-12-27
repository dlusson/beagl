from __future__ import annotations

import contextlib
import hashlib
import io
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import compare_bench
import bench_compare.acceptance as acceptance
import bench_compare.identity as identity_module
import bench_compare.workflow as workflow
from bench_compare.acceptance import (
    validate_acceptance_identities,
    verify_acceptance_evidence,
)
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.identity import ExecutableIdentity, identity_class
from bench_compare.source import engine_source_sha256


BASE_COMMIT = "1" * 40
BASE_FINGERPRINT = "a" * 64
BASE_BINARY = "e" * 64
CANDIDATE_COMMIT = "3" * 40
CANDIDATE_FINGERPRINT = "b" * 64


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def identity(
    path: Path,
    binary: str,
    commit: str,
    tree: str,
    fingerprint: str,
    origin: str = "ref-build",
) -> ExecutableIdentity:
    return ExecutableIdentity(
        path=path,
        sha256=binary,
        origin=origin,
        ref=None,
        source_commit=commit,
        source_tree=tree,
        lockfile_sha256=None,
        source_diff_sha256=None,
        build_command=None,
        build_log=None,
        provenance_verified=True,
        engine_source_sha256=fingerprint,
    )


class AcceptanceTests(unittest.TestCase):
    def manifest(self, root: Path, entries: list[dict[str, object]] | None = None) -> Path:
        path = root / "acceptance.json"
        path.write_text(json.dumps({
            "schema": 1,
            "protocol": "platform-first-phase-A",
            "accepted_base": {
                "commits": [BASE_COMMIT],
                "engine_source_sha256": BASE_FINGERPRINT,
                "binary_sha256": BASE_BINARY,
            },
            "approved_candidates": entries or [],
        }))
        return path

    def config(self, root: Path, name: str) -> CompareConfig:
        output = root / name
        output.mkdir()
        return CompareConfig(root=ROOT, output_dir=output, mode="acceptance")

    def validate(
        self,
        config: CompareConfig,
        identities: dict[str, ExecutableIdentity],
        kind: str,
        manifest: Path,
    ) -> None:
        with (
            mock.patch.object(acceptance, "_trusted_manifest", return_value=manifest),
            mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", sha(manifest)),
        ):
            validate_acceptance_identities(config, identities, kind)

    def approval_entry(self, root: Path, binary: str) -> dict[str, object]:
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

    def test_wrong_base_and_unapproved_candidate_are_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.manifest(root)
            base = identity(root / "base", "1" * 64, "2" * 40, "4" * 40, BASE_FINGERPRINT)
            candidate = identity(
                root / "candidate", "2" * 64, CANDIDATE_COMMIT, "5" * 40,
                CANDIDATE_FINGERPRINT,
            )
            kind = identity_class(base, candidate)
            with self.assertRaises(BenchError):
                self.validate(
                    self.config(root, "wrong-base"),
                    {"base": base, "candidate": candidate}, kind, manifest,
                )
            good_base = identity(root / "base", "1" * 64, BASE_COMMIT, "4" * 40, BASE_FINGERPRINT)
            with self.assertRaises(BenchError):
                self.validate(
                    self.config(root, "unapproved"),
                    {"base": good_base, "candidate": candidate}, kind, manifest,
                )

    def test_docs_only_control_and_origin_aware_approval(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = identity(root / "base", "1" * 64, BASE_COMMIT, "4" * 40, BASE_FINGERPRINT)
            docs = identity(root / "docs", "2" * 64, CANDIDATE_COMMIT, "5" * 40, BASE_FINGERPRINT)
            kind = identity_class(base, docs)
            self.assertEqual(kind, "same-source-different-binary")
            manifest = self.manifest(root)
            self.validate(
                self.config(root, "docs-only"), {"base": base, "candidate": docs}, kind, manifest
            )

            approved_binary = "f" * 64
            entry = self.approval_entry(root, approved_binary)
            manifest = self.manifest(root, [entry])
            frozen = identity(
                root / "frozen", "d" * 64, CANDIDATE_COMMIT, "6" * 40,
                CANDIDATE_FINGERPRINT, origin="frozen-manifest",
            )
            distinct = identity_class(base, frozen)
            with self.assertRaises(BenchError):
                self.validate(
                    self.config(root, "wrong-frozen-binary"),
                    {"base": base, "candidate": frozen}, distinct, manifest,
                )
            wrong_commit = identity(
                root / "frozen", approved_binary, "9" * 40, "6" * 40,
                CANDIDATE_FINGERPRINT, origin="frozen-manifest",
            )
            with self.assertRaises(BenchError):
                self.validate(
                    self.config(root, "wrong-frozen-commit"),
                    {"base": base, "candidate": wrong_commit}, distinct, manifest,
                )
            approved = identity(
                root / "frozen", approved_binary, CANDIDATE_COMMIT, "6" * 40,
                CANDIDATE_FINGERPRINT, origin="frozen-manifest",
            )
            config = self.config(root, "approved-frozen")
            self.validate(config, {"base": base, "candidate": approved}, distinct, manifest)
            (root / "review.md").write_text("tampered\n")
            with self.assertRaises(BenchError):
                verify_acceptance_evidence(config.output_dir, ROOT)
            self.assertTrue((config.output_dir / "acceptance-evidence-after.json").is_file())

    def test_manifest_pin_is_fixed_and_cli_override_is_rejected(self) -> None:
        self.assertEqual(
            acceptance._trusted_manifest(ROOT),
            ROOT / "scripts/bench_compare/acceptance-v1.json",
        )
        with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", "0" * 64):
            with self.assertRaises(BenchError):
                acceptance._trusted_manifest(ROOT)
        parser = compare_bench.build_parser()
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            parser.parse_args(["--acceptance-manifest", "rogue.json"])

    def test_malformed_acceptance_schema_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = identity(root / "base", "1" * 64, BASE_COMMIT, "4" * 40, BASE_FINGERPRINT)
            candidate = identity(
                root / "candidate", "2" * 64, CANDIDATE_COMMIT, "5" * 40,
                CANDIDATE_FINGERPRINT,
            )
            kind = identity_class(base, candidate)
            for field, value in (
                ("commits", BASE_COMMIT),
                ("engine_source_sha256", "not-a-sha"),
                ("binary_sha256", "not-a-sha"),
            ):
                with self.subTest(field=field):
                    manifest = self.manifest(root)
                    data = json.loads(manifest.read_text())
                    data["accepted_base"][field] = value
                    manifest.write_text(json.dumps(data))
                    with self.assertRaises(BenchError):
                        self.validate(
                            self.config(root, f"malformed-{field}"),
                            {"base": base, "candidate": candidate}, kind, manifest,
                        )


class AcceptanceWorkflowTests(unittest.TestCase):
    def test_wrong_pin_full_workflow_preserves_after_evidence_without_key_error(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = make_fake_engine(root, "engine")
            output = root / "output"
            config = CompareConfig(
                root=ROOT,
                output_dir=output,
                base_binary=executable,
                candidate_binary=executable,
                allow_identical=True,
                mode="acceptance",
            )
            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", "0" * 64),
            ):
                with self.assertRaises(BenchError) as caught:
                    workflow.run_comparison(config)
            self.assertNotIsInstance(caught.exception, KeyError)
            after_path = output / "acceptance-evidence-after.json"
            self.assertTrue(after_path.is_file())
            after = json.loads(after_path.read_text())
            self.assertTrue(after["errors"])
            self.assertNotIn("KeyError", json.dumps(after))
            summary = json.loads((output / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            self.assertIn("acceptance-evidence-after.json", artifacts["files"])


class SourceAndGuardTests(unittest.TestCase):
    def test_fingerprint_scope_and_dirty_cargo_guard(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copytree(ROOT / "crates/engine", root / "crates/engine")
            for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
                shutil.copy2(ROOT / name, root / name)
            baseline = engine_source_sha256(root)
            self.assertEqual(baseline, engine_source_sha256(ROOT))
            (root / "docs").mkdir()
            (root / "docs/README.md").write_text("docs only\n")
            (root / "crates/bench").mkdir()
            (root / "crates/bench/ignored.rs").write_text("separate package\n")
            self.assertEqual(engine_source_sha256(root), baseline)
            bench = root / "crates/engine/src/bench.rs"
            original = bench.read_text()
            bench.write_text(original + "// engine bench is relevant\n")
            self.assertNotEqual(engine_source_sha256(root), baseline)
            bench.write_text(original)
            (root / ".cargo").mkdir()
            (root / ".cargo/config.toml").write_text("[build]\n")
            self.assertNotEqual(engine_source_sha256(root), baseline)

        with mock.patch.object(
            identity_module, "_git", side_effect=[BASE_COMMIT, "?? .cargo/config.toml"]
        ) as git:
            with self.assertRaises(BenchError):
                identity_module._reject_dirty_engine_head(ROOT, BASE_COMMIT)
            self.assertIn(".cargo", git.call_args_list[1].args)


class AfterHarnessTests(unittest.TestCase):
    def test_after_hash_is_preserved_on_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            config = CompareConfig(root=ROOT, output_dir=output)
            after = {
                "files": {"changed.py": {"sha256": "0" * 64, "bytes": 1}},
                "python": "test",
                "platform": "test",
            }
            with mock.patch.object(workflow, "current_harness_manifest", return_value=after):
                errors = workflow._collect_after_evidence(config, {}, {"files": {}})
            self.assertTrue(errors)
            self.assertEqual(
                json.loads((output / "harness-manifest-after.json").read_text()), after
            )


if __name__ == "__main__":
    unittest.main()
