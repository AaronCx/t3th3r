# T3TH3R

A local-first fleet monitor in Rust. The [README](README.md) covers what the agent reports today and what is planned. [docs/m1-accuracy.md](docs/m1-accuracy.md) covers the accuracy procedure.

## Checks

Run these from the repository root before you commit. They need stable Rust, a C compiler for SQLite, Python 3.12 or later and Node.js 22.18 or later. Build once without `--offline` on a new machine. The browser tests need two browsers, once: `npm exec --prefix web -- playwright install --only-shell chromium webkit`.

```sh
npm ci --prefix scripts --ignore-scripts --no-audit --no-fund
npm ci --prefix web --ignore-scripts --no-audit --no-fund
npm run build --prefix web
npm test --prefix web
npm run check --prefix web
cargo fmt --all -- --check
cargo build --offline --locked --workspace -j 1
npm run browser --prefix web
cargo clippy --offline --locked --workspace --all-targets -j 1 -- -D warnings
cargo test --offline --locked --workspace -j 1 -- --test-threads=1
python3 -B -m unittest discover -s scripts
python3 -B scripts/check_blocked_sources.py
python3 -B scripts/check_npm_licenses.py
node scripts/check_snapshot_schema.cjs
```

The page of the hub is in `web/`. `npm run build` writes its files into `crates/hub/src/server`, and they are in Git. After a change in `web/` or in `docs/openapi.json`, build it first, because the tests and the hub use the built files, and commit those too.

The browser tests and the schema check run the debug binary, so build first. The [CI workflow](.github/workflows/ci.yml) runs the same checks, most of them on macOS, Windows and Linux. It adds a few that need Windows, a real install of the background agent on macOS and Windows and of the hub on macOS, a look for model servers on their usual ports, a real agent that asks an invented model server on macOS and Windows, and a check of the licenses of all Rust dependencies. The browser tests run there on macOS, and one test of the layout in Edge on Windows.

## Fixed rules

- **Documented sources only.** Never read stored Claude or Codex credentials, browser cookies or sessions. Never call private web endpoints or scrape terminal output. `scripts/check_blocked_sources.py` enforces this. If it flags your code, change the code, not the check.
- **No elevated access.** Collectors run without root or administrator rights. Do not add a driver or a privileged helper.
- **No real data in Git.** Keep real readings, captures, host names and other machine details out of code, tests, docs and commit messages. Tests use synthetic data.
- **Ask first about licenses.** Get the owner's approval before you add a dependency with a non-permissive license. `deny.toml` lists the licenses that are allowed, and `scripts/check_npm_licenses.py` does it for npm.
