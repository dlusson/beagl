"""Deterministic engine-relevant source fingerprints."""

from __future__ import annotations

import hashlib
import os
from pathlib import Path


ROOT_FILES = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "build.rs")
SOURCE_DIRS = ("crates/engine", ".cargo")


def _input_files(root: Path) -> list[Path]:
    files: list[Path] = []
    for relative in ROOT_FILES:
        path = root / relative
        if path.is_file() or path.is_symlink():
            files.append(path)
    for relative in SOURCE_DIRS:
        directory = root / relative
        if not directory.exists():
            continue
        for path in directory.rglob("*"):
            if not path.is_file() and not path.is_symlink():
                continue
            parts = path.relative_to(root).parts
            if ".git" in parts:
                continue
            files.append(path)
    return sorted(files, key=lambda path: path.relative_to(root).as_posix())


def engine_source_sha256(root: Path) -> str:
    """Hash engine package/workspace build inputs, excluding docs and bench-only code."""
    digest = hashlib.sha256()
    files = _input_files(root)
    if not files:
        raise ValueError(f"no engine source inputs found under {root}")
    for path in files:
        relative = path.relative_to(root).as_posix().encode("utf-8")
        if path.is_symlink():
            mode = b"symlink"
            data = os.readlink(path).encode("utf-8")
        else:
            mode = b"executable" if os.access(path, os.X_OK) else b"file"
            data = path.read_bytes()
        digest.update(len(relative).to_bytes(4, "big"))
        digest.update(relative)
        digest.update(mode + b"\0")
        digest.update(len(data).to_bytes(8, "big"))
        digest.update(data)
    return digest.hexdigest()
