# STQueue

STQueue is a Windows dashboard for GitHub Actions. See which runners are busy, which jobs are waiting, and what failed across your repositories. Follow a job back to its branch, pull request, commit and logs without opening each repository in turn.

The Rust collector serves a local web dashboard and a terminal UI. A separate paired phone view is optional.

## What you can do

| View | Useful for |
| --- | --- |
| Overview and history | Follow jobs, estimated completion times, queue pressure, recent failures and recoveries. |
| Runner manager | Compare GitHub availability with Windows services and WSL systemd units. Review template requirements, package versions and maintenance actions. |
| Worktrees | Trace branches, linked PRs, shared files and potential conflicts between agents. |
| Releases and artifacts | Inspect releases, deployment activity and storage. Local archiving and cleanup require a compatible storage integration. |
| Agent audit | Review declared access, activity, permission changes and requests from agents using STQueue hooks. |

## Start on Windows

Use a trusted checkout on Windows 11 with [Git](https://git-scm.com/), [GitHub CLI](https://cli.github.com/), stable [Rust](https://rustup.rs/) with the MSVC toolchain, the Visual Studio C++ build tools and the Windows SDK. Sign in with an account that can read Actions data for the repositories you monitor. Some runner details require additional GitHub permissions.

From a fresh checkout, run these commands in PowerShell.

```powershell
git clone https://github.com/SteeZyT33/STQueue.git
Set-Location STQueue
gh auth status
cargo build --release --locked -j 2
Copy-Item .\target\release\stq.exe, .\target\release\STQueue.exe, .\target\release\stq-mobile.exe -Destination .
if (!(Test-Path -LiteralPath .\stq.json)) {
    '{"repos":[],"wsl":""}' | Set-Content -Encoding utf8 .\stq.json
}
.\stq.exe --serve
```

If GitHub CLI needs authentication, run `gh auth login` on your own PC. Keep the collector running. Open [Overview](http://127.0.0.1:47871/) and choose **+ Repo**. Enter a repository as `owner/name`. In a second terminal, use `.\stq.exe --summary` for a compact status report or `.\stq.exe --json` for the full snapshot.

For the interactive terminal, run `.\stq.exe` and press **?** for keys or **W** for the browser. Use **Q** to exit. To enable Linux checks, set `wsl` to the name of a running WSL distribution as shown in [stq.example.json](stq.example.json), then restart the collector. Windows service diagnostics and runner management use PowerShell 7. WSL tools require a running guest with systemd.

## Trust and safety

- Keep the dashboard on loopback. Its snapshots may contain private repository names, branches, workflow details and host information. Never put a token in `stq.json`.
- Use the runner manager only for trusted private workflows. Jobs can run code on the host. Runner registration, package installation, service changes and agent decisions can affect other projects on that machine.
- Keep local settings, pairing profiles, archives, audit databases and runtime state out of Git. Store agent credentials outside the checkout.
- This project's GitHub Actions are disabled. Public pull requests do not run on the maintainer's machines. Never test an untrusted fork on a live runner or a computer with production credentials.

## Documentation

- [Operator guide](GUIDE.md) covers the browser, terminal, mobile pairing, runner templates, storage, workflow controls and API.
- [Agent setup](AGENT-PREFLIGHT.md) explains check-ins and opt-in permission reviews. Hooks cover the operations routed through them.
- [Contributing](CONTRIBUTING.md) includes the local test commands and PR process.
- [Security](SECURITY.md) explains private reporting and operational limits.

## License

STQueue is available under the [MIT License](LICENSE). The bundled TweetNaCl.js library retains its [upstream license](src/mobile/vendor/LICENSE).
