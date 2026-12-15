# Contributing to STQueue

Start with a fork and a focused branch. Describe the behavior you changed, explain how you tested it, and call out any effect on permissions, host state, workflows or network access. Use fictitious repository names and synthetic data in fixtures.

Open a pull request against `main`. The maintainer reviews changes, including changes to policy files and the service broker. Resolve review conversations before merging. We use squash merges. Direct pushes, force pushes and branch deletion are restricted.

## Local checks

Use Windows with the tools listed in the [README](README.md). The Python fixture tests use Python 3.12. From the repository root, run these checks.

```powershell
cargo fmt --check
cargo clippy --release --locked --all-targets -j 2 -- -D warnings
cargo test --release --locked -j 2
python -B -m unittest test_reporter
python -B src/artifacts/test_local.py
python -B src/artifacts/test_archive.py
```

For dashboard changes, check a narrow phone-sized viewport as well as desktop. Test both fresh and unavailable data. For host changes, include a fixture that demonstrates refusal when the request is stale, unauthorized or mismatched.

## Reviewing other people's code

A single GitHub-hosted Windows job checks formatting, Rust, JavaScript syntax, PowerShell syntax and Python fixtures. External contributor workflows require approval. Review the diff, build scripts, workflows, dependency changes and generated assets before approving a run. Building Rust can run code from build scripts and procedural macros. Use a disposable environment without a signed-in GitHub CLI, linked agents, secrets, private checkouts or runner services for untrusted contributions.

Keep live tests opt-in. Do not attach raw job logs, real package archives, audit snapshots, enrollment profiles or pairing URLs. Follow [private reporting instructions](SECURITY.md) for sensitive findings.

## Preparing a release

The repository owner can run **Actions → CI → Run workflow** on `main` with **Create an unpublished Windows release** selected. Verify that the Cargo version is new. After checks pass, a separate job builds the three executables, packages an explicit file list and creates a draft with a SHA-256 sidecar. Review the draft, checksum and release notes in GitHub before publishing. No push, tag or pull request publishes a release.

Add release notes in `releases/v<version>.md` before merging the version bump. The draft and the ZIP use that file when present. Packaging collects license files from the locked Windows dependencies into `THIRD-PARTY-NOTICES.txt` and stops if a dependency lacks a notice.

To inspect a package locally, use PowerShell 7 after a locked release build. Run `.\scripts\package.ps1` from a trusted checkout with a clean `dist` directory.
