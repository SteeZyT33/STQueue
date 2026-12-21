![STQueue — GitHub Actions on Windows and WSL](assets/stqueue.svg)

[![Windows checks](https://github.com/SteeZyT33/STQueue/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/SteeZyT33/STQueue/actions/workflows/ci.yml) · [Quick start](#start-on-windows) · [Operator guide](GUIDE.md) · [Agent setup](AGENT-PREFLIGHT.md) · [MIT license](LICENSE)

**Which job is holding up the queue? Can this PC take another build?** STQueue puts GitHub Actions next to the Windows and WSL services doing the work. Follow a job back to its PR, compare queue time with run time, and check CPU, memory and disk pressure before adding another runner.

![Dashboard with four busy Linux and Windows runners, two idle slots, resource charts and recent runs](assets/dashboard.png)

_The Details view with simulated job and resource data. The examples use fictional repositories._

## A day with STQueue

- **A PR is waiting.** Match its requested labels to idle runners. In **Manage runners → Health**, check whether GitHub and the host agree about the local service.
- **A build failed overnight.** Open **Inbox** to inspect related errors. For a time window, open **Details → Catch up**, separate recovered runs from outstanding failures, then follow the failing step back to GitHub.
- **Has this failed before?** [Resolution history](GUIDE.md#v037--resolution-history) links failed and passing jobs to the changes between them. Verify a fix locally to include that evidence in future agent investigations.
- **Several PRs are failing together.** Open [Inbox → Incidents](GUIDE.md#v036--incidents) to compare seven days of evidence, see who owns the investigation and follow each failure back to its job.
- **The same test fails on several PRs.** Preview a diagnosis in **Inbox → PR reports**. For private repositories you can opt into one automatic comment per PR with job links, related failures and source evidence where available.
- **You want a second opinion.** [Optional local models](GUIDE.md#v028--explain-a-failed-job-locally) explain failures automatically with 9B. Choose **Dig deeper · 27B** when the runner pool is idle. Open [AI Inspector](GUIDE.md#v029--audit-local-reviews) on the PC to check the evidence, prompt, host load and answer, or authorize an optional Pi investigation.
- **Would a rule save model calls?** Run [the local decision benchmark](GUIDE.md#v032--benchmark-local-decisions) to compare completed AI reviews with a replay of recent failures. The optional tokenizer counts raw input without generating answers.
- **A project needs a new runner.** Save a template for its platform, labels, tools and capacity. Review any host-wide dependency changes before registering a runner for a trusted private repository.

One Rust collector powers the terminal and browser. A paired phone can show progress, [inspect AI reviews and approve Pi investigations](GUIDE.md#v030--review-ai-output-and-approve-pi-from-a-phone). [Connect from outside your home network](GUIDE.md#v031--connect-an-iphone-away-from-home) through Tailscale Serve. File decisions use a separate Wi-Fi pairing. GitHub still schedules jobs.

## What you can do

| View | Useful for |
| --- | --- |
| Daily brief | See pending agent approvals, the highest priority review and a short list of issues. |
| Inbox | See who's investigating, compare similar failures and previous passes, or review a PR handoff. |
| [Bug locator](GUIDE.md#v034--bug-locator) | Trace a named pytest failure to source lines, rank commits and see which changes were already in the PR base. |
| [Agent skill](AGENT-PREFLIGHT.md#share-ci-investigations) | Reserve a failed attempt across machines. An optional Claude Code hook catches duplicate log reads. |
| [MCP for Claude and Codex](MCP.md) | Find failures, check who owns a run, inspect the evidence and hand off the investigation across computers. |
| Live board | Watch running and queued jobs, estimated completion times, runner availability and host load. |
| Details | Inspect resource history, diagnostics, usage, completed runs and recoveries. |
| Runner manager | Compare GitHub availability with Windows services and WSL systemd units. Review template requirements, package versions and maintenance actions. |
| Worktrees | Trace branches, linked PRs, shared files and potential conflicts between agents. |
| Releases and artifacts | Inspect releases, deployment activity and storage. Local archiving and cleanup require a compatible storage integration. |
| Agent audit | Review declared access, activity, permission changes and requests from agents using STQueue hooks. |

## Start on Windows

**Using a [release ZIP](https://github.com/SteeZyT33/STQueue/releases)** — Install [GitHub CLI](https://cli.github.com/), verify the ZIP against its SHA-256 file and extract the whole folder. The Windows binaries are unsigned. Keep the bundled helper in its original subdirectory. Open PowerShell in the extracted folder and skip to **Start the collector** below. The ZIP includes release notes and third-party notices.

**Building from source** — Use a trusted checkout on Windows 11 with [Git](https://git-scm.com/), [GitHub CLI](https://cli.github.com/), stable [Rust](https://rustup.rs/) with the MSVC toolchain, the Visual Studio C++ build tools and the Windows SDK. Sign in with an account that can read Actions data for the repositories you monitor. Some runner details require additional GitHub permissions.

From a fresh checkout, run these commands in PowerShell.

```powershell
git clone https://github.com/SteeZyT33/STQueue.git
Set-Location STQueue
cargo build --release --locked -j 2
Copy-Item .\target\release\stq.exe, .\target\release\STQueue.exe, .\target\release\stq-mobile.exe -Destination .
```

**Start the collector** from either the extracted release or the source folder.

```powershell
gh auth status
if (!(Test-Path -LiteralPath .\stq.json)) {
    '{"repos":[],"wsl":""}' | Set-Content -Encoding utf8 .\stq.json
}
.\stq.exe --serve
```

If GitHub CLI needs authentication, run `gh auth login` on your own PC. Keep the collector running. Open [Daily brief](http://127.0.0.1:47871/) and choose **+ Repo**. Enter a repository as `owner/name`. In a second terminal, use `.\stq.exe --summary` for a compact status report or `.\stq.exe --json` for the full snapshot.

For the interactive terminal, run `.\stq.exe` and press **?** for keys or **W** for the browser. Use **Q** to exit. To enable Linux checks, set `wsl` to the name of a running WSL distribution as shown in [stq.example.json](stq.example.json), then restart the collector. Windows service diagnostics and runner management use PowerShell 7. WSL tools require a running guest with systemd.

## Ask the collector

In another PowerShell window, check the same data the dashboard uses. A second GitHub poll is unnecessary.

```powershell
.\stq.exe doctor
.\stq.exe agent cases --json
.\stq.exe agent incidents --json
.\stq.exe locate --help
.\stq.exe reports status --json
.\stq.exe --summary | ConvertFrom-Json | Select-Object -ExpandProperty capacity
(Invoke-RestMethod http://127.0.0.1:47871/api/summary).service_health.rows |
    Select-Object display, status, online, issues
```

Keep reports private when they refer to private projects. A healthy service can still lack job-specific permissions or a required tool version.

## Trust and safety

- Keep the dashboard on loopback. Its snapshots may contain private repository names, branches, workflow details and host information. Never put a token in `stq.json`.
- **PR reports** is off by default. Enabling a repository authorizes future automatic comments under your signed-in GitHub account. Use one publishing collector per repository. [Review the controls and limits](GUIDE.md#v035--automatic-pr-reports).
- **Post to PR** uses the signed-in GitHub CLI account. Review the repository, revision, visibility, recipient and exact text. A mention can trigger automation. The phone viewer can copy a draft for GitHub.
- Use the runner manager only for trusted private workflows. Jobs can run code on the host. Runner registration, package installation, service changes and agent decisions can affect other projects on that machine.
- Keep local settings, pairing profiles, archives, audit databases and runtime state out of Git. Store agent credentials outside the checkout.
- This project checks pull requests on GitHub-hosted Windows runners with a read-only token. External contributors need maintainer approval to run workflows. Never test an untrusted fork on a live runner or a computer with production credentials.

## Documentation

- [Operator guide](GUIDE.md) covers the browser, terminal, mobile pairing, runner templates, storage, workflow controls and API.
- [Agent setup](AGENT-PREFLIGHT.md) explains check-ins and opt-in permission reviews. Hooks cover the operations routed through them.
- [Contributing](CONTRIBUTING.md) includes the local test commands and PR process.
- [Security](SECURITY.md) explains private reporting and operational limits.

## License

STQueue is available under the [MIT License](LICENSE). The bundled TweetNaCl.js library retains its [upstream license](src/mobile/vendor/LICENSE).
