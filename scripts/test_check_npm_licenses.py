from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from check_npm_licenses import LOCK_FILES, ROOT, main, problems

CHECKSUM = f"sha512-{'A' * 86}=="


def package(**changes):
    entry = {
        "version": "1.0.0",
        "resolved": "https://registry.npmjs.org/example/-/example-1.0.0.tgz",
        "integrity": CHECKSUM,
        "license": "MIT",
    }
    entry.update(changes)
    return {name: value for name, value in entry.items() if value is not None}


def lock(entry, name="node_modules/example"):
    return {"lockfileVersion": 3, "packages": {"": {"name": "own"}, name: entry}}


class LicenseTests(unittest.TestCase):
    def test_accepts_the_permissive_licenses(self):
        for name in ("MIT", "Apache-2.0", "BSD-3-Clause", "ISC", "Python-2.0", "(MIT OR CC0-1.0)"):
            with self.subTest(license=name):
                self.assertEqual(problems(lock(package(license=name))), [])

    def test_refuses_every_other_license(self):
        for name in ("MPL-2.0", "GPL-3.0-only", "UNLICENSED", "SEE LICENSE IN LICENSE", "(MIT AND GPL-2.0)",
                     "mit", "", None, ["MIT"], {"type": "MIT"}):
            with self.subTest(license=name):
                self.assertEqual(problems(lock(package(license=name))), [f"example has the license {name}"])

    def test_refuses_another_place(self):
        for place in ("https://registry.npmjs.org.example.com/a.tgz", "http://registry.npmjs.org/a.tgz",
                      "https://example.com/registry.npmjs.org/a.tgz", "git+ssh://git@example.com/a.git",
                      "file:../a", None):
            with self.subTest(place=place):
                self.assertEqual(problems(lock(package(resolved=place))), [f"example comes from {place}"])

    def test_refuses_a_package_without_a_good_checksum(self):
        # npm does not check a package if it cannot read the checksum.
        for checksum in (None, "", "none", "sha512-example", f"sha1-{'A' * 27}=", f"{CHECKSUM} sha1-{'A' * 27}="):
            with self.subTest(checksum=checksum):
                self.assertEqual(problems(lock(package(integrity=checksum))), ["example has no SHA-512 checksum"])

    def test_names_a_package_inside_of_another_one(self):
        name = "node_modules/first/node_modules/@scope/second"
        self.assertEqual(problems(lock(package(license="MPL-2.0"), name)), ["@scope/second has the license MPL-2.0"])

    def test_refuses_a_file_that_it_cannot_judge(self):
        for text in ({}, {"lockfileVersion": 1, "dependencies": {}}, {"lockfileVersion": 3, "packages": {"": {}}}):
            with self.subTest(lock=text):
                self.assertEqual(problems(text), ["it is no lock file of format 3 with packages"])

    def test_says_each_problem_with_its_file(self):
        with TemporaryDirectory() as directory:
            good, bad = (Path(directory, name) for name in ("good.json", "bad.json"))
            good.write_text(json.dumps(lock(package())), encoding="utf-8")
            bad.write_text(json.dumps(lock(package(license="MPL-2.0", resolved=None))), encoding="utf-8")
            for files, code, said in (
                ([good], 0, ["All 1 packages of npm have a permissive license. 0 are installed and say the same."]),
                ([good, bad], 1, ["bad.json: example has the license MPL-2.0", "bad.json: example comes from None"]),
            ):
                output = io.StringIO()
                with redirect_stdout(output), redirect_stderr(output):
                    self.assertEqual(main(files), code)
                lines = [line.replace(f"{directory}/", "").replace(f"{directory}\\", "")
                         for line in output.getvalue().splitlines()]
                self.assertEqual(lines, said)

    def test_compares_the_lock_file_with_the_installed_packages(self):
        # Somebody can change a license in the lock file by hand, and npm says nothing.
        with TemporaryDirectory() as directory:
            file = Path(directory, "package-lock.json")
            file.write_text(json.dumps(lock(package())), encoding="utf-8")
            installed = Path(directory, "node_modules", "example", "package.json")
            installed.parent.mkdir(parents=True)
            for own, code, said in (
                ({"version": "1.0.0", "license": "MIT"}, 0,
                 "All 1 packages of npm have a permissive license. 1 are installed and say the same."),
                ({"version": "1.0.0", "license": "MPL-2.0"}, 1, "example 1.0.0 is installed with the license MPL-2.0"),
                ({"version": "1.0.1", "license": "MIT"}, 1, "example 1.0.1 is installed with the license MIT"),
                ({"version": "1.0.0"}, 1, "example 1.0.0 is installed with the license None"),
            ):
                with self.subTest(installed=own):
                    installed.write_text(json.dumps(own), encoding="utf-8")
                    output = io.StringIO()
                    with redirect_stdout(output), redirect_stderr(output):
                        self.assertEqual(main([file]), code)
                    self.assertEqual(output.getvalue().strip(), f"{file}: {said}" if code else said)

    def test_knows_every_lock_file_of_the_project(self):
        self.assertEqual(LOCK_FILES, sorted(ROOT.glob("*/package-lock.json")))


if __name__ == "__main__":
    unittest.main()
