import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import bench_compare.core as core
import bench_compare.evidence as evidence
import bench_compare.workflow as workflow
from bench_compare.core import BenchError, write_json_nofollow


class Review17RegressionTests(unittest.TestCase):
    def test_artifact_manifest_rejects_post_hash_parent_swap(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            (output / "artifact.bin").write_bytes(b"artifact\n")
            original_output = root / "original-output"
            external = root / "external"
            external.mkdir()
            sentinel = external / "artifact-manifest.json"
            sentinel.write_bytes(b"external-must-not-change\n")
            real_write = evidence._write_artifact_json

            def swap_then_write(path: Path, manifest: dict[str, object]) -> None:
                output.rename(original_output)
                output.symlink_to(external, target_is_directory=True)
                real_write(path, manifest)

            with mock.patch.object(evidence, "_write_artifact_json", new=swap_then_write):
                with self.assertRaises(OSError):
                    evidence.write_artifact_manifest(output)
            self.assertEqual(sentinel.read_bytes(), b"external-must-not-change\n")
            self.assertEqual([path.name for path in external.iterdir()], ["artifact-manifest.json"])
            self.assertFalse((original_output / "artifact-manifest.json").exists())

    def test_atomic_writer_rejects_parent_swap_during_replace(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            original_output = root / "original-output"
            external = root / "external"
            external.mkdir()
            sentinel = external / "record.json"
            sentinel.write_bytes(b"external-must-not-change\n")
            original_replace = os.replace
            swapped = False

            def swap_then_replace(src: object, dst: object, **kwargs: object) -> None:
                nonlocal swapped
                if not swapped:
                    swapped = True
                    output.rename(original_output)
                    output.symlink_to(external, target_is_directory=True)
                original_replace(src, dst, **kwargs)

            with mock.patch.object(core.os, "replace", new=swap_then_replace):
                with self.assertRaises(OSError):
                    write_json_nofollow(output / "record.json", {"status": "new"})
            self.assertTrue(swapped)
            self.assertEqual(sentinel.read_bytes(), b"external-must-not-change\n")
            self.assertEqual(
                json.loads((original_output / "record.json").read_text()),
                {"status": "new"},
            )

    def test_successful_replace_does_not_unlink_a_new_pathname(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary) / "record.json"
            with mock.patch.object(
                core.os, "unlink", side_effect=OSError("unexpected post-replace unlink")
            ):
                write_json_nofollow(destination, {"status": "ok"})
            self.assertEqual(json.loads(destination.read_text()), {"status": "ok"})

    def test_write_and_unlink_failures_are_both_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary) / "record.json"
            with (
                mock.patch.object(core.os, "write", side_effect=OSError("primary write")),
                mock.patch.object(core.os, "unlink", side_effect=OSError("cleanup unlink")),
            ):
                with self.assertRaises(BenchError) as caught:
                    write_json_nofollow(destination, {"status": "new"})
            message = str(caught.exception)
            self.assertIn("primary write", message)
            self.assertIn("cleanup unlink", message)
            self.assertIsInstance(caught.exception.__cause__, OSError)
            self.assertIn("primary write", str(caught.exception.__cause__))

    def test_artifact_symlink_survives_descriptor_close_fault(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            artifact = output / "artifact.bin"
            artifact.write_bytes(b"original-artifact-bytes\n")
            external = root / "external"
            external.write_bytes(b"external-must-not-change\n")
            original_read = os.read
            original_close = os.close
            artifact_fd: int | None = None
            replaced = False
            close_faulted = False

            def replace_during_first_read(fd: int, size: int) -> bytes:
                nonlocal artifact_fd, replaced
                if not replaced:
                    replaced = True
                    artifact_fd = fd
                    artifact.unlink()
                    artifact.symlink_to(external)
                return original_read(fd, size)

            def close_with_one_fault(fd: int) -> None:
                nonlocal close_faulted
                if fd == artifact_fd and not close_faulted:
                    close_faulted = True
                    original_close(fd)
                    raise OSError("cleanup close")
                original_close(fd)

            with (
                mock.patch.object(evidence.os, "read", new=replace_during_first_read),
                mock.patch.object(evidence.os, "close", new=close_with_one_fault),
            ):
                with self.assertRaises(BenchError) as caught:
                    evidence.write_artifact_manifest(output)
            self.assertTrue(replaced)
            self.assertTrue(close_faulted)
            self.assertIn("cleanup close", str(caught.exception))
            self.assertEqual(external.read_bytes(), b"external-must-not-change\n")
            manifest = json.loads((output / "artifact-manifest.json").read_text())
            self.assertNotIn("artifact.bin", manifest["files"])
            self.assertEqual(manifest["symlinks"]["artifact.bin"], str(external))
            self.assertTrue(
                any(
                    "artifact cleanup failure for artifact.bin" in error
                    and "cleanup close" in error
                    for error in manifest["errors"]
                )
            )

    def test_artifact_fifo_stat_open_race_is_nonblocking_and_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            artifact = output / "artifact.bin"
            artifact.write_bytes(b"original\n")
            original_open = os.open
            replaced = False
            nonblock_observed = False

            def replace_with_fifo(path: object, flags: int, *args: object, **kwargs: object) -> int:
                nonlocal replaced, nonblock_observed
                if path == artifact.name and kwargs.get("dir_fd") is not None and not replaced:
                    replaced = True
                    nonblock_observed = bool(flags & os.O_NONBLOCK)
                    artifact.unlink()
                    os.mkfifo(artifact)
                return original_open(path, flags, *args, **kwargs)

            with mock.patch.object(evidence.os, "open", new=replace_with_fifo):
                with self.assertRaises(BenchError):
                    evidence.write_artifact_manifest(output)
            self.assertTrue(replaced)
            self.assertTrue(nonblock_observed)
            manifest = json.loads((output / "artifact-manifest.json").read_text())
            self.assertNotIn("artifact.bin", manifest["files"])
            self.assertTrue(any("not a regular file" in error for error in manifest["errors"]))

    def test_history_fifo_target_is_rejected_and_later_file_survives(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            fifo = root / "fifo-target"
            os.mkfifo(fifo)
            name = "harness-manifest-after.json"
            (output / name).symlink_to(fifo)
            later = b"later-regular-sentinel\n"
            (output / "hashes-after.json").write_bytes(later)

            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            history = output / "after-evidence-history/attempt-1"
            self.assertTrue((history / f"{name}.symlink.txt").is_file())
            self.assertFalse((history / f"{name}.target").exists())
            self.assertEqual((history / "hashes-after.json").read_bytes(), later)
            self.assertTrue(
                any("not a regular file" in str(error) for error in errors)
            )


if __name__ == "__main__":
    unittest.main()
