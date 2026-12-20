import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from check_blocked_sources import MAX_FILE_BYTES, check, diagnostic


class GuardTests(unittest.TestCase):
    def test_rejects_each_blocked_source_without_echoing_value(self):
        examples = [
            ".credentials" + ".json",
            "Claude Code-" + "credentials",
            "/backend" + "-api/",
            "document" + ".cookie",
            "Cookies" + ".sqlite",
            "tmux send-" + "keys /usage",
            "sendline('/" + "status')",
        ]
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "crates").mkdir()
            (root / "crates/fixture.rs").write_text("\n".join(examples), encoding="utf-8")
            results = check(root)
        self.assertEqual([line for _, line, _ in results], list(range(1, len(examples) + 1)))
        self.assertEqual({path for path, _, _ in results}, {"crates/fixture.rs"})
        self.assertTrue(all(example not in str(results) for example in examples))

    def test_allows_public_usage_paths_and_ignores_documentation(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "crates").mkdir()
            (root / "crates/fixture.rs").write_text("/organization/usage/completions\n", encoding="utf-8")
            (root / "crates/README.md").write_text(".credentials" + ".json", encoding="utf-8")
            self.assertEqual(check(root), [])

    def test_checks_windows_scripts_actions_and_cargo_config(self):
        paths = ("scripts/.fixture.ps1", ".github/actions/fixture.yml", ".cargo/config.toml")
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True)
                path.write_text("document" + ".cookie", encoding="utf-8")
            self.assertEqual({path for path, _, _ in check(root)}, set(paths))

    def test_checks_root_code_build_files_and_standard_source_directories(self):
        paths = (
            "build.rs", "entry.py", "Makefile", "package.json", "src/main.rs",
            "tests/test_collector.py", "examples/collector.rs", "benches/collector.rs",
            "crates/demo/build.toml", "crates/demo/.cargo/config.toml", "scripts/build.yml",
            "web/build.yaml",
        )
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("document" + ".cookie", encoding="utf-8")
            self.assertEqual({path for path, _, _ in check(root)}, set(paths))

    def test_ignores_data_private_files_and_dependency_caches(self):
        paths = (
            ".credentials" + ".json", "settings.json", "tests/fixtures/snapshot.json",
            "crates/demo/settings.toml", "scripts/log.yaml", "web/example-data.yml",
            "scripts/data/import.py", "scripts/private/setup.sh", "scripts/.aws/fixture.py",
            "scripts/.git/hooks/build.sh", "scripts/target/build.rs",
            "scripts/node_modules/dependency/index.js", "scripts/.venv/lib/fixture.py",
        )
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"\xff")
            self.assertEqual(check(root), [])

    def test_rejects_multiline_terminal_commands_at_their_start(self):
        commands = (
            "send" + "line(\n    '/status'\n)",
            "tmux send-" + "keys -t fixture \\\r\n    /usage",
            '["tmux", "send-' + 'keys",  \n    "fixture",\n    "/usage"]',
            '.arg("send-' + 'keys")\n    .arg("/status")',
            "tmux send-" + "keys\n    -t fixture\n    /usage",
            "send" + "line(\n    '/status\\r\\n'\n)",
        )
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for index, command in enumerate(commands):
                name = f"fixture_{index}.rs"
                (root / name).write_bytes(f"fixture\n{command}\n".encode("utf-8"))
            self.assertEqual(
                check(root),
                [(f"fixture_{index}.rs", 2, "terminal usage scraping") for index in range(len(commands))],
            )

    def test_allows_normal_urls_near_terminal_references(self):
        paths = (
            "https://example.test/usage", "https://example.test?path=/status",
            "https://example.test/#/status", "/status/health", "/status.json", "/usage-report",
            "/organization/usage/completions",
        )
        source = "\n".join("send" + f"line(\n    '{path}'\n)" for path in paths)
        source += "\n" + "capture-" + "pane\npublic_endpoint = '/status'\n"
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "fixture.py").write_text(source, encoding="utf-8")
            self.assertEqual(check(root), [])

    def test_allows_repeated_continuations_without_a_slash_command(self):
        source = "send" + "line(\n" + ".,\n" * 100 + ")"
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "fixture.py").write_text(source, encoding="utf-8")
            self.assertEqual(check(root), [])

    def test_rejects_linked_sources_and_oversized_files(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates"
            source.mkdir()
            target = root / "fixture.rs"
            target.touch()
            (source / "linked.rs").symlink_to(target)
            with self.assertRaisesRegex(OSError, "regular file"):
                check(root)
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates"
            source.mkdir()
            (source / "large.rs").write_bytes(b"x" * (MAX_FILE_BYTES + 1))
            with self.assertRaisesRegex(OSError, "scan limit"):
                check(root)

    def test_rejects_linked_source_roots(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "unused"
            target.mkdir()
            (root / ".github").symlink_to(target, target_is_directory=True)
            with self.assertRaisesRegex(OSError, "linked source root"):
                check(root)

    def test_rejects_junctions_before_reading_their_contents(self):
        cases = (
            (".", "linked source root"),
            (".cargo", "linked source root"),
            (".github", "linked source root"),
            (".github/workflows", "linked source root"),
            ("src", "linked source root"),
            ("src/nested", "linked source directory"),
        )
        for relative, message in cases:
            with self.subTest(relative=relative), TemporaryDirectory() as directory:
                root = Path(directory)
                junction = root / relative
                junction.mkdir(parents=True, exist_ok=True)
                (junction / "fixture.rs").write_bytes(b"\xff")
                with patch.object(Path, "is_junction", lambda path: path == junction):
                    with self.assertRaisesRegex(OSError, message):
                        check(root)

    def test_ignores_junctions_in_excluded_directories(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            junction = root / "scripts/node_modules"
            junction.mkdir(parents=True)
            (junction / "fixture.js").write_bytes(b"\xff")
            with patch.object(Path, "is_junction", lambda path: path == junction):
                self.assertEqual(check(root), [])

    @unittest.skipUnless(hasattr(os, "mkfifo"), "requires named pipes")
    def test_rejects_nonregular_source_files(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            os.mkfifo(root / "source.py")
            with self.assertRaisesRegex(OSError, "regular file"):
                check(root)

    def test_diagnostic_escapes_filename_line_breaks_and_workflow_markers(self):
        message = diagnostic("crates/fixture\n::notice::##[notice]text.rs", 1, "stored credentials")
        self.assertTrue(message.startswith("Blocked source at "))
        self.assertNotIn("\n", message)
        self.assertNotIn("::", message)
        self.assertNotIn("##[", message)


if __name__ == "__main__":
    unittest.main()
