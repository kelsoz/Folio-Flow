#!/usr/bin/env python3
"""Verify that repository file paths referenced in `.serena/memories/` exist."""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
MEMORIES_DIR = ROOT / ".serena" / "memories"

# Match backticked paths rooted at src/, scripts/, assets/, docs/, or tests/
PATH_RE = re.compile(r"`((?:src|scripts|assets|docs|tests)/[A-Za-z0-9_./\-{}*]+)`")


def expand_braces(path_str: str) -> list[str]:
    m = re.search(r"\{([^}]+)\}", path_str)
    if not m:
        return [path_str]
    prefix, suffix = path_str[: m.start()], path_str[m.end() :]
    return [f"{prefix}{part.strip()}{suffix}" for part in m.group(1).split(",")]


def main() -> int:
    if not MEMORIES_DIR.is_dir():
        print(f"ERROR: memories directory not found: {MEMORIES_DIR}", file=sys.stderr)
        return 1

    checked = 0
    missing: list[tuple[str, str]] = []
    for md in sorted(MEMORIES_DIR.rglob("*.md")):
        text = md.read_text(encoding="utf-8")
        rel_md = md.relative_to(ROOT).as_posix()
        for raw in PATH_RE.findall(text):
            for expanded in expand_braces(raw):
                if "*" in expanded:
                    matches = list(ROOT.glob(expanded))
                    checked += 1
                    if not matches:
                        missing.append((rel_md, expanded))
                else:
                    checked += 1
                    if not (ROOT / expanded).exists():
                        missing.append((rel_md, expanded))

    if missing:
        print(f"FAILED: {len(missing)} broken path reference(s) out of {checked} checked:")
        for rel_md, target in missing:
            print(f"  - {rel_md}: `{target}`")
        return 1

    print(f"OK: verified {checked} path references across `.serena/memories/`.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
