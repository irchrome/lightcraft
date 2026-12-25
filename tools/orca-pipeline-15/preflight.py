#!/usr/bin/env python3
"""Cross-platform preflight check for Orca Pipeline #15 in lightcraft-ir."""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path
from typing import List

FORBIDDEN_EXT_RE = re.compile(r"\.(dcp|cube|orf|raf|nef|cr2|cr3|arw|dng|rw2|pef)$", re.IGNORECASE)
FORBIDDEN_UPSTREAM = {
    "AGENTS.md",
    "ROADMAP.md",
    "docs/gaps.md",
    "docs/parity-checklist.md",
    "docs/whats-new.md",
}


def validate_branch_and_paths(branch: str, changed_paths: List[str]) -> List[str]:
    """Validate that work is not on `main` and touches no forbidden clean-room/upstream paths."""
    errors: List[str] = []
    if branch == "main":
        errors.append("refusing to run pipeline #15 on protected upstream mirror `main`")
    for p in changed_paths:
        norm = p.replace("\\", "/").lstrip("./")
        if norm.startswith("ir-private/") or FORBIDDEN_EXT_RE.search(norm):
            errors.append(f"forbidden clean-room/private path: {norm}")
        if norm in FORBIDDEN_UPSTREAM:
            errors.append(f"forbidden upstream-owned file modified: {norm}")
    return errors


def main() -> int:
    root = Path(__file__).resolve().parents[2]
    branch = subprocess.run(
        ["git", "-C", str(root), "branch", "--show-current"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    status_out = subprocess.run(
        ["git", "-C", str(root), "status", "--porcelain"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    paths = [line[3:].strip() for line in status_out.splitlines() if len(line) > 3]
    errors = validate_branch_and_paths(branch, paths)
    if errors:
        for err in errors:
            print(f"FAIL: {err}", file=sys.stderr)
        return 1
    print(f"PASS: branch={branch}, clean-room preflight OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
