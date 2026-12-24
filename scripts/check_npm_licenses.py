"""Check the license and the source of every npm package that a lock file names, as deny.toml does it for Rust.

npm copies the license into the lock file and never looks at it again. So this also compares it with the
packages that are installed. Those are real, because npm compares their checksums.
"""
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
LOCK_FILES = [ROOT / "scripts" / "package-lock.json", ROOT / "web" / "package-lock.json"]
# Ask the owner before you add another one.
ALLOWED = {"MIT", "Apache-2.0", "BSD-3-Clause", "ISC", "Python-2.0", "(MIT OR CC0-1.0)"}
REGISTRY = "https://registry.npmjs.org/"
# With another text npm would not check the package, or only with the weak SHA-1.
CHECKSUM = re.compile(r"sha512-[A-Za-z0-9+/]{86}==")


def packages(lock):
    """All packages of a lock file without the project itself."""
    return {name: entry for name, entry in lock.get("packages", {}).items() if name}


def problems(lock):
    if lock.get("lockfileVersion") != 3 or not packages(lock):
        return ["it is no lock file of format 3 with packages"]
    found = []
    for path, entry in packages(lock).items():
        name = path.rpartition("node_modules/")[2]
        terms, place = entry.get("license"), entry.get("resolved")
        if not isinstance(terms, str) or terms not in ALLOWED:
            found.append(f"{name} has the license {terms}")
        if not str(place).startswith(REGISTRY):
            found.append(f"{name} comes from {place}")
        if not CHECKSUM.fullmatch(str(entry.get("integrity"))):
            found.append(f"{name} has no SHA-512 checksum")
    return found


def compare(lock, folder):
    """How many packages are installed in this folder, and which are not as the lock file says."""
    count, found = 0, []
    for path, entry in packages(lock).items():
        file = folder / path / "package.json"
        # npm leaves out what is only for other systems.
        if not file.exists():
            continue
        count += 1
        own = json.loads(file.read_text(encoding="utf-8"))
        if any(own.get(key) != entry.get(key) for key in ("version", "license")):
            name = path.rpartition("node_modules/")[2]
            found.append(f"{name} {own.get('version')} is installed with the license {own.get('license')}")
    return count, found


def main(files):
    count, installed, is_good = 0, 0, True
    for file in files:
        lock = json.loads(file.read_text(encoding="utf-8"))
        count += len(packages(lock))
        here, differences = compare(lock, file.parent)
        installed += here
        for problem in problems(lock) + differences:
            print(f"{file}: {problem}", file=sys.stderr)
            is_good = False
    if is_good:
        print(f"All {count} packages of npm have a permissive license. {installed} are installed and say the same.")
    return int(not is_good)


if __name__ == "__main__":
    sys.exit(main(LOCK_FILES))
