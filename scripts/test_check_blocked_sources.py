import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest
from unittest.mock import patch

from check_blocked_sources import MAX_FILE_BYTES, check, diagnostic


SCRIPT = Path(__file__).with_name("check_blocked_sources.py")
BLOCKED = "document" + ".cookie"


def write(root, files):
    for name, source in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(source if isinstance(source, bytes) else source.encode("utf-8"))


def scan(files):
    """Check exactly these files in a temporary folder, without Git."""
    with TemporaryDirectory() as directory:
        root = Path(directory)
        write(root, files)
        return check(root, list(files))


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
        results = scan({"crates/fixture.rs": "\n".join(examples)})
        self.assertEqual([line for _, line, _ in results], list(range(1, len(examples) + 1)))
        self.assertEqual({path for path, _, _ in results}, {"crates/fixture.rs"})
        self.assertTrue(all(example not in str(results) for example in examples))

    def test_allows_public_usage_paths(self):
        self.assertEqual(scan({"crates/fixture.rs": "/organization/usage/completions\n"}), [])

    # One test per item the project forbids. This file is not checked, so the examples are written plainly.
    def assert_blocked(self, label, snippets):
        files = {f"crates/usage/src/fixture_{index}.rs": source for index, source in enumerate(snippets)}
        found = scan(files)
        for name, source in files.items():
            with self.subTest(source=source):
                self.assertIn((name, label), {(path, reason) for path, _, reason in found})

    def test_forbids_stored_claude_and_codex_credentials(self):
        self.assert_blocked("stored credentials", (
            '"~/.claude/.credentials.json"',
            'home.join(".claude").join(".credentials.json")',
            'security find-generic-password -s "Claude Code-credentials"',
            '"~/.codex/auth.json"',
            r'"%USERPROFILE%\\.codex\\auth.json"',
            'home\n    .join(".codex")\n    .join("auth.json")',
            'Path(os.environ["CODEX_HOME"]) / "auth.json"',
            'Entry::new("Codex Auth", account)',
        ))

    def test_forbids_the_oauth_usage_endpoint(self):
        self.assert_blocked("private web backend", (
            "https://api.anthropic.com/api/oauth/usage",
            'format!("{base}/oauth/usage")',
        ))

    def test_forbids_private_chatgpt_and_claude_routes(self):
        self.assert_blocked("private web backend", (
            "https://chatgpt.com/backend-api/wham/usage",
            "https://chatgpt.com/api/auth/session",
            "https://chat.openai.com/api/auth/session",
            "https://claude.ai/api/organizations",
        ))

    def test_forbids_browser_cookies(self):
        self.assert_blocked("browser session or page scraping", (
            # Chrome and other Chromium browsers
            '"Library/Application Support/Google/Chrome/Default/Cookies"',
            '".config/google-chrome/Profile 2/Cookies"',
            r'"Google\\Chrome\\User Data\\Default\\Network\\Cookies"',
            'home.join("Google/Chrome").join(profile).join("Cookies")',
            'support\n    .join("Default")\n    .join("Cookies")',
            '"BraveSoftware/Brave-Browser/{profile}/Cookies"',
            'Entry::new("Chrome Safe Storage", "Chrome")',
            # Firefox and Safari
            '"Firefox/Profiles/abc.default/cookies.sqlite"',
            '"Library/Cookies/Cookies.binarycookies"',
            # Cookie crates and packages, in manifests, lock files and code
            'rookie = "0.5"', '[[package]]\nname = "rookie"', "use rookie::chrome;",
            'bench_scraper = "0.4"', 'decrypt-cookies = "0.9"', "import browser_cookie3", "import browsercookie",
            "import pycookiecheat", '"chrome-cookies-secure": "2"',
            # The page itself
            "document.cookie",
        ))

    def test_forbids_scraping_usage_or_status_from_a_terminal(self):
        self.assert_blocked("terminal usage scraping", (
            'Command::new("claude").args(["-p", "/usage"])',
            'Command::new("codex")\n    .arg("/status")',
            "pexpect.spawn('claude')\nchild.send('/usage')",
            'let program = "claude.exe";\nrun(program, &["/status"]);',
            'let bin = "codex"; run(bin, "/status");',
            'let bin = "claude";\nCommand::new(bin).arg("-p").arg("/usage")',
            'Command::new("claude").args(vec!["-p".to_string(), "/usage".to_string()])',
            'Command::new("claude").args([String::from("-p"), String::from("/usage")])',
            'exec.Command("claude", "-p", "/usage")',
            'subprocess.run(["claude"], input="/usage")',
            'writer.write_all(b"/usage\\r")',
            'writer.write_all(b"/usage")',
            'write!(pty, "/status")',
            'pty.write("/usage\\n")',
            'const KEYS: &str = "/status\\r";',
            "claude -p /usage",
            'claude "/status"',
            "echo /usage | claude",
            "codex exec --json '/status'",
            "claude --output-format json -p /usage",
            'claude --model opus -p "/usage"',
            "codex exec -m gpt-5.1 --json '/status'",
            # Typed in long after the launch line.
            'child = launch()\n' + "child.expect(PROMPT)\n" * 10 + 'child.send("/usage")',
            "pty.send( b'/status' )",
        ))

    def test_allows_documented_interfaces_and_ordinary_routes(self):
        for source in (
            "https://api.anthropic.com/v1/organizations/usage_report/messages",
            "https://api.anthropic.com/v1/organizations/cost_report",
            "https://api.openai.com/v1/organization/usage/completions",
            "https://code.claude.com/docs/en/statusline",
            'Command::new("codex").arg("app-server")', '"account/rateLimits/read"',
            'status["rate_limits"]["five_hour"]["used_percentage"]',
            'Router::new().route("/status", get(status)).route("/usage", get(usage))',
            'Router::new().route("/claude", get(claude)).route("/status", get(status))',
            # A documented app-server launch with ordinary routes right after it.
            'Command::new("codex").arg("app-server").spawn()?;\n'
            'let app = Router::new().route("/status", get(status));',
            'spawn("codex", ["app-server"])\nrouter.get("/status", status)',
            'subprocess.Popen(["codex", "app-server"])\n\n@app.get("/usage")',
            'Command::new("codex").args(["app-server"]).spawn()?;\n#[get("/status")]',
            'client.get("/status").send()', 'client.send("/status", body)', 'stream.write_all(b"GET /status HTTP/1.1\\r\\n\\r\\n")',
            "/// By default, cookies are never set.", "Codex auth is left to the vendor tool.",
            'config.join("t3th3r").join("auth.json")',
        ):
            with self.subTest(source=source):
                self.assertEqual(scan({"crates/hub/src/fixture.rs": source}), [])

    def test_skips_only_the_check_and_its_test(self):
        skipped = ("scripts/check_blocked_sources.py", "scripts/test_check_blocked_sources.py")
        checked = (
            "README.md", "CLAUDE.md", "LICENSE", "docs/usage.md", "docs/guides/usage.md",
            "crates/README.md", "crates/usage/docs/usage.md", "docs/example.sh", "web/LICENSE",
            "crates/check_blocked_sources.py", "Cargo.lock", "scripts/package-lock.json",
        )
        violations = scan(dict.fromkeys(skipped + checked, BLOCKED))
        self.assertEqual({path for path, _, _ in violations}, set(checked))

    def test_checks_windows_scripts_actions_and_cargo_config(self):
        paths = ("scripts/.fixture.ps1", ".github/actions/fixture.yml", ".cargo/config.toml")
        self.assertEqual({path for path, _, _ in scan(dict.fromkeys(paths, BLOCKED))}, set(paths))

    def test_checks_root_code_build_files_and_standard_source_directories(self):
        paths = (
            "build.rs", "entry.py", "Makefile", "package.json", "src/main.rs",
            "tests/test_collector.py", "examples/collector.rs", "benches/collector.rs",
            "crates/demo/build.toml", "crates/demo/.cargo/config.toml", "scripts/build.yml",
            "web/build.yaml",
        )
        self.assertEqual({path for path, _, _ in scan(dict.fromkeys(paths, BLOCKED))}, set(paths))

    def test_checks_every_folder_name_and_file_type(self):
        paths = (
            "crates/usage/src/credentials/mod.rs", "crates/usage/src/secrets/keychain.rs",
            "crates/hub/src/data/mod.rs", "crates/usage/src/vendor/mod.rs", "crates/build/src/target/mod.rs",
            "packages/client/src/index.ts", "tools/usage.py", "scripts/data/import.py",
            "scripts/private/setup.sh", "scripts/shim", "scripts/setup.zsh", "scripts/log.yaml",
            "web/index.html", "web/src/Usage.svelte", "web/src/Usage.vue", "web/src/x.mts", "web/src/x.cts",
            "crates/usage/src/endpoints.json", "crates/demo/settings.toml", "settings.json",
            "tests/fixtures/snapshot.json", ".claude/settings.json", ".codex/hook.sh",
        )
        self.assertEqual({path for path, _, _ in scan(dict.fromkeys(paths, BLOCKED))}, set(paths))

    def test_checks_text_that_is_not_utf8(self):
        files = {
            "scripts/little.ps1": BLOCKED.encode("utf-16"),
            "scripts/big.ps1": BLOCKED.encode("utf-16-be"),
            "scripts/latin.py": b"# caf\xe9\n" + BLOCKED.encode("ascii"),
        }
        self.assertEqual(scan(files), [
            ("scripts/big.ps1", 1, "browser session or page scraping"),
            ("scripts/latin.py", 2, "browser session or page scraping"),
            ("scripts/little.ps1", 1, "browser session or page scraping"),
        ])

    @unittest.skipUnless(shutil.which("git"), "requires Git")
    def test_checks_tracked_and_new_files_and_leaves_ignored_files_alone(self):
        tracked = ("crates/hub/src/data/mod.rs", "web/na\u00efve name.svelte")
        new = ("crates/usage/src/new.rs", "notes.txt")
        ignored = ("target/build.rs", "scripts/node_modules/dependency/index.js")
        with TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, dict.fromkeys(tracked + new + ignored, BLOCKED))
            write(root, {".gitignore": "/target/\nnode_modules/\n"})
            subprocess.run(["git", "init", "-q", directory], check=True)
            subprocess.run(["git", "-C", directory, "add", "--", *tracked], check=True)
            self.assertEqual({path for path, _, _ in check(root)}, set(tracked + new))

    def test_fails_when_the_project_files_cannot_be_listed(self):
        with TemporaryDirectory() as directory:
            write(Path(directory), {"crates/fixture.rs": BLOCKED})
            with self.assertRaisesRegex(OSError, "project files"):
                check(Path(directory))

    def test_runs_without_git_when_given_a_file_list(self):
        env = {**os.environ, "PATH": ""}
        for names, code in ((["crates/agent/src/main.rs"], 0), ([], 1)):
            with self.subTest(names=names):
                result = subprocess.run([sys.executable, "-B", str(SCRIPT), *names], env=env,
                                        capture_output=True, text=True, check=False, timeout=30)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual("could not read project source" in result.stderr, bool(code))

    def test_rejects_multiline_terminal_commands_at_their_start(self):
        commands = (
            "send" + "line(\n    '/status'\n)",
            "tmux send-" + "keys -t fixture \\\r\n    /usage",
            '["tmux", "send-' + 'keys",  \n    "fixture",\n    "/usage"]',
            '.arg("send-' + 'keys")\n    .arg("/status")',
            "tmux send-" + "keys\n    -t fixture\n    /usage",
            "send" + "line(\n    '/status\\r\\n'\n)",
        )
        self.assertEqual(
            scan({f"fixture_{index}.rs": f"fixture\n{command}\n" for index, command in enumerate(commands)}),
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
        self.assertEqual(scan({"fixture.py": source}), [])

    def test_allows_repeated_continuations_without_a_slash_command(self):
        source = "send" + "line(\n" + ".,\n" * 100 + ")"
        self.assertEqual(scan({"fixture.py": source}), [])

    def test_reads_long_flag_lists_without_repeated_backtracking(self):
        # A flag, its value and the word exec must each match in one way only.
        for words in ("-a " * 5000, "-a b " * 5000, "-a exec " * 5000, "-a claude " * 20000):
            with self.subTest(words=words[:8]):
                started = time.monotonic()
                self.assertEqual(scan({"fixture.sh": f"claude {words}/other"}), [])
                self.assertLess(time.monotonic() - started, 5)

    def test_rejects_linked_sources_and_oversized_files(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates"
            source.mkdir()
            target = root / "fixture.rs"
            target.touch()
            (source / "linked.rs").symlink_to(target)
            with self.assertRaisesRegex(OSError, "regular file"):
                check(root, ["crates/linked.rs"])
        with self.assertRaisesRegex(OSError, "scan limit"):
            scan({"crates/large.rs": b"x" * (MAX_FILE_BYTES + 1)})

    def test_rejects_a_listed_file_that_is_missing(self):
        with TemporaryDirectory() as directory:
            with self.assertRaisesRegex(OSError, "regular file"):
                check(Path(directory), ["crates/missing.rs"])

    def test_names_the_file_that_could_not_be_read(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, {"web/large.png": b"x" * (MAX_FILE_BYTES + 1), "crates/denied.rs": ""})
            (root / "crates/linked.rs").symlink_to(root / "web/large.png")
            for name in ("web/large.png", "crates/linked.rs", "crates/deleted.rs"):
                with self.subTest(name=name), self.assertRaisesRegex(OSError, f"^'{name}': "):
                    check(root, [name])
            denied = PermissionError(13, "Permission denied", str(root / "crates/denied.rs"))
            with patch.object(Path, "open", side_effect=denied):
                with self.assertRaisesRegex(OSError, "^'crates/denied.rs': Permission denied$"):
                    check(root, ["crates/denied.rs"])

    def test_reports_an_unreadable_file_on_one_escaped_line(self):
        result = subprocess.run([sys.executable, "-B", str(SCRIPT), "crates/gone\n::notice::##[notice]text.rs"],
                                capture_output=True, text=True, check=False, timeout=30)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn(r"'crates/gone\n\x3a\x3anotice", result.stderr)
        self.assertNotIn("::", result.stderr)
        self.assertNotIn("##[", result.stderr)

    def test_rejects_linked_source_directories(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, {"unused/fixture.yml": ""})
            (root / ".github").symlink_to(root / "unused", target_is_directory=True)
            with self.assertRaisesRegex(OSError, "linked source directory"):
                check(root, [".github/fixture.yml"])

    def test_rejects_junctions_before_reading_their_contents(self):
        for relative in (".", ".cargo", ".github", ".github/workflows", "src", "src/nested"):
            with self.subTest(relative=relative), TemporaryDirectory() as directory:
                root = Path(directory)
                junction = root / relative
                write(root, {f"{relative}/deeper/fixture.rs": BLOCKED})
                with patch.object(Path, "is_junction", lambda path: path == junction):
                    with self.assertRaisesRegex(OSError, "linked source directory"):
                        check(root, [f"{relative}/deeper/fixture.rs"])

    def test_ignores_junctions_that_hold_no_listed_file(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            junction = root / "scripts/node_modules"
            write(root, {"scripts/node_modules/fixture.js": BLOCKED, "scripts/fixture.js": ""})
            with patch.object(Path, "is_junction", lambda path: path == junction):
                self.assertEqual(check(root, ["scripts/fixture.js"]), [])

    @unittest.skipUnless(hasattr(os, "mkfifo"), "requires named pipes")
    def test_rejects_nonregular_source_files(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            os.mkfifo(root / "source.py")
            with self.assertRaisesRegex(OSError, "regular file"):
                check(root, ["source.py"])

    def test_diagnostic_escapes_filename_line_breaks_and_workflow_markers(self):
        message = diagnostic("crates/fixture\n::notice::##[notice]text.rs", 1, "stored credentials")
        self.assertTrue(message.startswith("Blocked source at "))
        self.assertNotIn("\n", message)
        self.assertNotIn("::", message)
        self.assertNotIn("##[", message)


if __name__ == "__main__":
    unittest.main()
