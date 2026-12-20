"""Check project code and configuration for blocked subscription sources."""
from pathlib import Path
import re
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
CODE_EXTENSIONS = {
    ".bat", ".c", ".cc", ".cjs", ".cmake", ".cmd", ".cpp", ".h", ".js", ".jsx",
    ".m", ".mjs", ".mk", ".mm", ".ps1", ".py", ".rs", ".sh", ".swift", ".ts", ".tsx",
}
BUILD_FILES = {
    ".clippy.toml", ".rustfmt.toml", "Cargo.toml", "CMakeLists.txt", "Dockerfile",
    "GNUmakefile", "Justfile", "Makefile", "build.toml", "build.yaml", "build.yml",
    "clippy.toml", "compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml",
    "jsconfig.json", "package-lock.json", "package.json", "pyproject.toml", "rust-toolchain",
    "rust-toolchain.toml", "rustfmt.toml", "setup.cfg", "tsconfig.build.json", "tsconfig.json",
}
GITHUB_SOURCE_DIRS = (".github/workflows", ".github/actions")
SOURCE_DIRS = (
    "crates", "scripts", "web", "src", "lib", "app", "include",
    "test", "tests", "examples", "benches", *GITHUB_SOURCE_DIRS,
)
SOURCE_FILES = (".cargo/config", ".cargo/config.toml")
SKIP_DIRS = {
    ".agents", ".aws", ".cache", ".claude", ".codex", ".git", ".mypy_cache", ".nox",
    ".pytest_cache", ".ruff_cache", ".ssh", ".tox", ".venv", ".yarn", "__pycache__",
    "credentials", "data", "node_modules", "private", "secrets", "target", "vendor", "venv",
}
THIS_SCRIPT = Path("scripts/check_blocked_sources.py")
MAX_FILE_BYTES = 2 * 1024 * 1024
MAX_REPORTS = 50


def fail_walk(error):
    raise error


def is_linked(path):
    return path.is_symlink() or path.is_junction()


def is_source_file(relative):
    return (
        relative.suffix.lower() in CODE_EXTENSIONS
        or relative.name in BUILD_FILES
        or (relative.parent.name == ".cargo" and relative.name in {"config", "config.toml"})
        or (
            relative.suffix.lower() in {".yaml", ".yml"}
            and "/".join(relative.parts[:2]) in GITHUB_SOURCE_DIRS
        )
    )


def source_paths(root):
    if is_linked(root):
        raise OSError("linked source root")
    for path in sorted(root.iterdir()):
        if is_source_file(path.relative_to(root)):
            yield path
    for relative in SOURCE_FILES:
        path = root / relative
        if is_linked(path.parent):
            raise OSError("linked source root")
        if is_linked(path) or path.exists():
            yield path
    for relative in SOURCE_DIRS:
        start = root / relative
        if is_linked(start.parent) or is_linked(start):
            raise OSError("linked source root")
        if not start.exists():
            continue
        for directory, subdirs, files in start.walk(on_error=fail_walk):
            subdirs[:] = sorted(name for name in subdirs if name.lower() not in SKIP_DIRS)
            for name in subdirs:
                if is_linked(directory / name):
                    raise OSError("linked source directory")
            for name in sorted(files):
                path = directory / name
                relative = path.relative_to(root)
                if relative == THIS_SCRIPT or name.lower() in SKIP_DIRS:
                    continue
                if is_source_file(relative) or is_linked(path):
                    yield path


def check(root):
    violations = []
    for path in source_paths(root):
        if is_linked(path) or not path.is_file():
            raise OSError("source is not a regular file")
        relative = path.relative_to(root)
        with path.open("rb") as handle:
            data = handle.read(MAX_FILE_BYTES + 1)
        if len(data) > MAX_FILE_BYTES:
            raise OSError("source exceeds scan limit")
        source = data.decode("utf-8")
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
        violations = check(Path(__file__).resolve().parents[1])
    except (OSError, UnicodeError):
        print("Blocked-source check could not read project source.", file=sys.stderr)
        return 1
    for path, line, label in violations:
        print(diagnostic(path, line, label), file=sys.stderr)
    return int(bool(violations))


if __name__ == "__main__":
    sys.exit(main())
