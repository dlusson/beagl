import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import bench_compare.core as core
import bench_compare.workflow as workflow
from bench_compare.core import BenchError, write_json_nofollow


class Review18RegressionTests(unittest.TestCase):
    def test_ambiguous_core_replace_preserves_new_temporary_path_entrant(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / "record.json"
            original_replace = os.replace
            entrant_names: list[str] = []
            sentinel = b"new-entrant-sentinel"

            def replace_then_raise(src: object, dst: object, **kwargs: object) -> None:
                original_replace(src, dst, **kwargs)
                entrant_names.append(os.path.basename(os.fspath(src)))
                fd = os.open(
                    src,
                    os.O_WRONLY | os.O_CREAT | os.O_EXCL,
                    0o600,
                    dir_fd=kwargs["src_dir_fd"],
                )
                os.write(fd, sentinel)
                os.close(fd)
                raise OSError("ambiguous replace result")

            with (
                mock.patch.object(core.os, "replace", new=replace_then_raise),
                mock.patch.object(core.os, "unlink", wraps=os.unlink) as unlink,
            ):
                with self.assertRaises(OSError) as caught:
                    write_json_nofollow(destination, {"status": "new"})
            self.assertIn("ambiguous replace result", str(caught.exception))
            self.assertEqual(unlink.call_count, 0)
            self.assertEqual(len(entrant_names), 1)
            self.assertEqual((root / entrant_names[0]).read_bytes(), sentinel)
            self.assertEqual(json.loads(destination.read_text()), {"status": "new"})

    def test_ambiguous_history_replace_preserves_new_temporary_path_entrant(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            history = root / "history"
            history.mkdir()
            history_fd = os.open(history, os.O_RDONLY | os.O_DIRECTORY)
            original_replace = os.replace
            entrant_names: list[str] = []
            sentinel = b"history-new-entrant-sentinel"
            errors: list[BaseException] = []

            def replace_then_raise(src: object, dst: object, **kwargs: object) -> None:
                original_replace(src, dst, **kwargs)
                entrant_names.append(os.path.basename(os.fspath(src)))
                fd = os.open(
                    src,
                    os.O_WRONLY | os.O_CREAT | os.O_EXCL,
                    0o600,
                    dir_fd=kwargs["src_dir_fd"],
                )
                os.write(fd, sentinel)
                os.close(fd)
                raise OSError("ambiguous history replace")

            try:
                with mock.patch.object(workflow.os, "replace", new=replace_then_raise):
                    workflow._history_write_bytes(
                        history_fd, "record.json", b"original-history-data", errors
                    )
            finally:
                os.close(history_fd)
            self.assertTrue(any("ambiguous history replace" in str(error) for error in errors))
            self.assertEqual(len(entrant_names), 1)
            self.assertEqual((history / entrant_names[0]).read_bytes(), sentinel)
            self.assertEqual((history / "record.json").read_bytes(), b"original-history-data")

    def test_atomic_writer_compares_real_replacement_parent_identity(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            original_output = root / "original-output"
            replacement = root / "replacement"
            replacement.mkdir()
            sentinel = replacement / "record.json"
            sentinel.write_bytes(b"real-directory-sentinel\n")
            original_replace = os.replace
            swapped = False

            def swap_real_directory_then_replace(
                src: object, dst: object, **kwargs: object
            ) -> None:
                nonlocal swapped
                if not swapped:
                    swapped = True
                    output.rename(original_output)
                    replacement.rename(output)
                original_replace(src, dst, **kwargs)

            with mock.patch.object(core.os, "replace", new=swap_real_directory_then_replace):
                with self.assertRaises(BenchError) as caught:
                    write_json_nofollow(output / "record.json", {"status": "new"})
            self.assertTrue(swapped)
            self.assertIn("parent changed", str(caught.exception))
            self.assertFalse((output / "record.json").is_symlink())
            self.assertEqual((output / "record.json").read_bytes(), b"real-directory-sentinel\n")
            self.assertEqual(
                json.loads((original_output / "record.json").read_text()),
                {"status": "new"},
            )


if __name__ == "__main__":
    unittest.main()
