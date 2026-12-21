"""Check every file Git tracks for blocked subscription sources.

Optional arguments name the files to check instead, relative to the repository root.
"""
import os
from pathlib import Path
import re
import subprocess
import sys

# Report labels and relative locations only. Never echo source text.
RULES = {
    "stored credentials": re.compile(r"\.credentials\.json|claude\s+code-credentials", re.I),
    "private web backend": re.compile(r"backend[-_]api", re.I),
    "browser session or page scraping": re.compile(
        r"cookies\.sqlite|login\s+data|browser_cookie|(?:network|storage)\W+cookies"
        r"|document\.cookie|storageState\s*\(|chatgpt\.com|claude\.ai", re.I
    ),
    "terminal usage scraping": re.compile(
        r"(?:send[-_]keys|sendline|capture[-_]pane|screen[-_ ]?scrap)"
        # Follow argument continuations and directly wrapped slash commands.
        # Match each continuation atomically so overlapping forms cannot backtrack.
        r"(?>[\\,([{`^][ \t]{0,160}+\r?\n"
        r"|\r?\n(?=[ \t]{0,160}+(?:['\"`]?/|[.-]|\r?\n))|[^\r\n]){0,160}?"
        # Require a standalone command token, including when it is quoted.
        r"(?<![^\s'\"`(\[,])/(?:usage|status)(?=$|[\s'\"`)\]},;]|\\[nr])", re.I
    ),
}
# The only tracked files left out, along with Markdown under docs/. They name the
# blocked sources in order to forbid them. Never skip by folder name or file type.
NOT_CHECKED = {
    "CLAUDE.md", "LICENSE", "README.md",
    "scripts/check_blocked_sources.py", "scripts/test_check_blocked_sources.py",
}
MAX_FILE_BYTES = 2 * 1024 * 1024
MAX_REPORTS = 50


def is_linked(path):
    return path.is_symlink() or path.is_junction()


def tracked_files(root):
    result = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], capture_output=True, check=False)
    if result.returncode or not result.stdout:
        raise OSError("could not list the tracked files")
    return os.fsdecode(result.stdout).rstrip("\0").split("\0")


def is_checked(relative):
    is_document = relative.parts[0] == "docs" and relative.suffix == ".md"
    return not is_document and relative.as_posix() not in NOT_CHECKED


def check(root, files=None):
    violations = []
    for relative in sorted(map(Path, tracked_files(root) if files is None else files)):
        if not is_checked(relative):
            continue
        path = root / relative
        if any(is_linked(root / parent) for parent in relative.parents):
            raise OSError("linked source directory")
        if is_linked(path) or not path.is_file():
            raise OSError("source is not a regular file")
        with path.open("rb") as handle:
            data = handle.read(MAX_FILE_BYTES + 1)
        if len(data) > MAX_FILE_BYTES:
            raise OSError("source exceeds scan limit")
        # Without its zero bytes, UTF-16 text reads like UTF-8. Bytes that are not text match nothing.
        source = data.replace(b"\0", b"").decode("utf-8", errors="replace")
        for label, pattern in RULES.items():
            last_offset = 0
            number = 1
            for match in pattern.finditer(source):
                number += source.count("\n", last_offset, match.start())
                last_offset = match.start()
                violations.append((relative.as_posix(), number, label))
                if len(violations) >= MAX_REPORTS:
                    return sorted(set(violations))
    return sorted(set(violations))


def diagnostic(path, line, label):
    displayed = ascii(path).replace("#", r"\x23").replace(":", r"\x3a")
    return f"Blocked source at {displayed}:{line} ({label})"


def main():
    try:
        violations = check(Path(__file__).resolve().parents[1], sys.argv[1:] or None)
    except OSError:
        print("Blocked-source check could not read project source.", file=sys.stderr)
        return 1
    for path, line, label in violations:
        print(diagnostic(path, line, label), file=sys.stderr)
    return int(bool(violations))


if __name__ == "__main__":
    sys.exit(main())
