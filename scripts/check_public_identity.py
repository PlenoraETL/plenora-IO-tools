#!/usr/bin/env python3
"""Enforce the ratified cross-component identity constraints R8.1/R8.4."""

from __future__ import annotations

import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FORBIDDEN_PUBLIC_IDENTITY = re.compile(r"\bPlenoraError\b")


def validate_identity(root: Path) -> tuple[list[str], int, int]:
    manifests = sorted((root / "crates").glob("*/Cargo.toml"))
    errors: list[str] = []

    source_files = sorted((root / "crates").glob("*/src/**/*.rs"))
    for source in source_files:
        for line_number, line in enumerate(
            source.read_text(encoding="utf-8").splitlines(), start=1
        ):
            if FORBIDDEN_PUBLIC_IDENTITY.search(line):
                errors.append(
                    f"{source.relative_to(root)}:{line_number}: "
                    "identità pubblica collidente PlenoraError"
                )

    return errors, len(manifests), len(source_files)


def main() -> int:
    errors, manifest_count, source_count = validate_identity(ROOT)
    if errors:
        print("Public identity gate failed:", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1

    print(
        "Public identity gate passed "
        f"({manifest_count} manifests, {source_count} Rust sources)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
