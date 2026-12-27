import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile
import unittest
from unittest import mock

import bench_compare.evidence as evidence
from bench_compare.core import BenchError, write_json_nofollow
import bench_compare.workflow as workflow


class Review16RegressionTests(unittest.TestCase):
    def test_artifact_pathname_replaced_during_read_is_not_clean(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            artifact = output / "artifact.bin"
            artifact.write_bytes(b"original-artifact-bytes\n")
            external = root / "external"
            external.write_bytes(b"external-must-not-change\n")
            original_read = os.read
            replaced = False

            def replace_during_first_read(fd: int, size: int) -> bytes:
                nonlocal replaced
                if not replaced:
                    replaced = True
                    artifact.unlink()
                    artifact.symlink_to(external)
                return original_read(fd, size)

            with mock.patch.object(evidence.os, "read", new=replace_during_first_read):
                with self.assertRaises(BenchError) as caught:
                    evidence.write_artifact_manifest(output)
            self.assertTrue(replaced)
            self.assertIn("artifact evidence failures", str(caught.exception))
            self.assertEqual(external.read_bytes(), b"external-must-not-change\n")
            manifest = json.loads((output / "artifact-manifest.json").read_text())
            self.assertNotIn("artifact.bin", manifest["files"])
            self.assertEqual(manifest["symlinks"]["artifact.bin"], str(external))
            self.assertTrue(
                any("artifact symlink: artifact.bin" in error for error in manifest["errors"])
            )

    def test_non_utf8_symlink_target_preserves_bytes_and_later_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            name = "harness-manifest-after.json"
            target_bytes = os.fsencode(root) + b"/raw-target-\xff"
            data = b"raw-target\x00bytes\n"
            fd = os.open(target_bytes, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            try:
                os.write(fd, data)
            finally:
                os.close(fd)
            os.symlink(target_bytes, os.fsencode(output / name))
            later = b"later-regular-sentinel\n"
            (output / "hashes-after.json").write_bytes(later)

            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            history = output / "after-evidence-history/attempt-1"
            self.assertEqual(
                (history / f"{name}.symlink.txt").read_bytes(), target_bytes + b"\n"
            )
            self.assertEqual((history / f"{name}.target").read_bytes(), data)
            self.assertEqual(
                (history / f"{name}.target.sha256").read_text(),
                hashlib.sha256(data).hexdigest() + "\n",
            )
            self.assertEqual((history / "hashes-after.json").read_bytes(), later)
            self.assertTrue(any("symlink" in str(error) for error in errors))

    def test_json_writer_replaces_destination_link_without_external_write(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            external = root / "external"
            sentinel = b"external-must-not-change\n"
            external.write_bytes(sentinel)
            destination = root / "record.json"
            destination.symlink_to(external)

            write_json_nofollow(destination, {"status": "ok"})
            self.assertEqual(external.read_bytes(), sentinel)
            self.assertTrue(stat.S_ISREG(destination.lstat().st_mode))
            self.assertFalse(destination.is_symlink())
            self.assertEqual(json.loads(destination.read_text()), {"status": "ok"})

    def test_json_writer_rejects_parent_link_without_external_write(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            external = root / "external"
            external.mkdir()
            sentinel = external / "sentinel"
            sentinel.write_bytes(b"parent-must-not-change\n")
            (root / "linked").symlink_to(external, target_is_directory=True)

            with self.assertRaises(OSError):
                write_json_nofollow(root / "linked" / "nested" / "record.json", {"x": 1})
            self.assertEqual(sentinel.read_bytes(), b"parent-must-not-change\n")
            self.assertFalse((external / "nested").exists())


if __name__ == "__main__":
    unittest.main()
