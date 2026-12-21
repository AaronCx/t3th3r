"""Check every file Git tracks, and every new file it does not ignore, for blocked subscription sources.

Optional arguments name the files to check instead, relative to the repository root.
"""
import os
from pathlib import Path
import re
import subprocess
import sys

# Report labels and relative locations only. Never echo source text.
RULES = {
    "stored credentials": re.compile(
        r"\.credentials\.json|claude\s+code-credentials"
        r"|codex[\s\S]{0,80}?auth\.json|['\"]codex\s+auth['\"]", re.I
    ),
    "private web backend": re.compile(
        r"backend[-_]api|oauth/+usage|chatgpt\.com|chat\.openai\.com|claude\.ai", re.I
    ),
    "browser session or page scraping": re.compile(
        r"cookies\.sqlite|binarycookies|login\s+data|(?:network|storage)\W+cookies"
        r"|(?:chrome|chromium|brave|edge|claude|chatgpt|codex)\s+safe\s+storage"
        # A Chromium profile path, in one string or joined piece by piece.
        r"|(?:default|profile\s\d+)['\"/\\]\W*(?:join\W+)?cookies\b"
        r"|\b(?:chrom(?:e|ium)|brave|(?:ms)?edge)[^\n]{0,120}['\"/\\]cookies\b"
        # Packages and helpers that read cookies out of a browser.
        r"|(?:browser|chrome|firefox|safari)[-_]?cookie|\brookie|bench[-_]scraper"
        r"|decrypt[-_]cookies|pycookiecheat"
        r"|document\.cookie|storageState\s*\(", re.I
    ),
    "terminal usage scraping": re.compile(
        r"(?:send[-_]keys|sendline|capture[-_]pane|screen[-_ ]?scrap)"
        # Follow argument continuations and directly wrapped slash commands.
        # Match each continuation atomically so overlapping forms cannot backtrack.
        r"(?>[\\,([{`^][ \t]{0,160}+\r?\n"
        r"|\r?\n(?=[ \t]{0,160}+(?:['\"`]?/|[.-]|\r?\n))|[^\r\n]){0,160}?"
        # Require a standalone command token, including when it is quoted.
        r"(?<![^\s'\"`(\[,])/(?:usage|status)(?=$|[\s'\"`)\]},;]|\\[nr])"
        # A program launch that names Claude or Codex, then the slash command in the same
        # call, or in a list, argument or launch call soon after. A web route is neither.
        r"|(?:command|spawn|popen|exec|run|program|cmd|bin)[^\n]{0,80}?"
        r"\b(?:claude|codex)(?:\.exe|\.cmd)?['\"`]"
        r"(?:\s*\]|[\s\S]{0,160}?(?:\b(?:args?|command|spawn|popen|exec|run)\s*\(|\[))?"
        r"(?:[^()\];]|(?:from|format!)\(|\([^()]{0,80}\)){0,160}?"
        r"(?<![^\s'\"`(\[,])/(?:usage|status)(?=['\"`]|\\[nr])"
        # The slash command typed into a terminal, with or without its Enter key.
        r"|(?<![^\s'\"`(\[,])/(?:usage|status)\\[nr]"
        r"|\bwrite(?:_all|_str|ln|line)?!?\s*\([^\n]{0,60}?['\"`]/(?:usage|status)['\"`]"
        r"|\bsend\s*\(\s*b?['\"`]/(?:usage|status)['\"`]\s*\)"
        # A shell line. Each flag may take one value. Never retry a flag, and stop after 40, to stay fast.
        r"|\b(?:claude|codex)(?:[ \t]+(?:-[\w=.-]+(?:[ \t]+\w[\w.:=/-]*)?|exec)){0,40}+"
        r"[ \t]+['\"]?/(?:usage|status)(?=$|[\s'\"`)])"
        r"|/(?:usage|status)['\"]?[ \t]*\|[ \t]*(?:claude|codex)\b", re.I
    ),
}
# The only files left out. They name the blocked sources in order to forbid them.
# Never skip by folder name or file type.
NOT_CHECKED = {"scripts/check_blocked_sources.py", "scripts/test_check_blocked_sources.py"}
MAX_FILE_BYTES = 2 * 1024 * 1024
MAX_REPORTS = 50


def is_linked(path):
    return path.is_symlink() or path.is_junction()


def project_files(root):
    # Untracked files count too, so a local run before a commit sees what the commit would add.
    command = ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard"]
    result = subprocess.run(command, capture_output=True, check=False)
    if result.returncode or not result.stdout:
        raise OSError("could not list the project files")
    return os.fsdecode(result.stdout).rstrip("\0").split("\0")


def read_source(root, relative):
    path = root / relative
    if any(is_linked(root / parent) for parent in relative.parents):
        raise OSError("linked source directory")
    if is_linked(path) or not path.is_file():
        raise OSError("source is missing or not a regular file")
    with path.open("rb") as handle:
        data = handle.read(MAX_FILE_BYTES + 1)
    if len(data) > MAX_FILE_BYTES:
        raise OSError("source exceeds scan limit")
    # Without its zero bytes, UTF-16 text reads like UTF-8. Bytes that are not text match nothing.
    return data.replace(b"\0", b"").decode("utf-8", errors="replace")


def check(root, files=None):
    violations = []
    for relative in sorted(map(Path, project_files(root) if files is None else files)):
        if relative.as_posix() in NOT_CHECKED:
            continue
        try:
            source = read_source(root, relative)
        except OSError as error:
            # The system's own message can hold the full local path. Keep only its reason.
            raise OSError(f"{displayed(relative.as_posix())}: {error.strerror or error}") from error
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


def displayed(path):
    return ascii(path).replace("#", r"\x23").replace(":", r"\x3a")


def diagnostic(path, line, label):
    return f"Blocked source at {displayed(path)}:{line} ({label})"


def main():
    try:
        violations = check(Path(__file__).resolve().parents[1], sys.argv[1:] or None)
    except OSError as error:
        print(f"Blocked-source check could not read project source: {error}", file=sys.stderr)
        return 1
    for path, line, label in violations:
        print(diagnostic(path, line, label), file=sys.stderr)
    return int(bool(violations))


if __name__ == "__main__":
    sys.exit(main())
