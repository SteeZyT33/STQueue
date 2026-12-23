# STQueue MCP for Codex and Claude

The server connects an agent to an existing STQueue collector. It uses the official Python MCP SDK over standard input and output. There is no listening MCP port, new dashboard, model call or GitHub token in the client setup.

## First use

Ask your agent to list STQueue repositories and check the open failures for a PR. It should start with `stq_repositories` and `stq_cases`. For an actual investigation it should claim the case before reading the logs.

| Tool | Behavior |
| --- | --- |
| `stq_repositories` | Show configured repositories, investigator IDs and locator availability. This reads configuration only. |
| `stq_cases` | Check ownership, freshness, failed job IDs and matching tests on other PRs. Optional filters are `pr`, `run_id` and `offset`. |
| `stq_investigate` | Reserve the current run attempt. A successful claim includes the job diagnosis, hosting, previous pass, related tests and evidence links. |
| `stq_renew` | Extend a current claim for this session. |
| `stq_locate` | On a collector installation, renew the lease and trace a named pytest failure to possible changes. Requires the job log and exact Git objects in the verified sibling checkout. |
| `stq_release` | End this session's lease, including after recovery. |

Use the exact `repo`, `run_id`, `attempt` and `sha` from a current case for investigation and renewal. Add `job_id` for location. Release takes only the first three fields. A missing revision cannot be claimed through MCP. The collector is authoritative. `mine` is permission to investigate only. On `owned`, defer to the displayed owner. On any other result, ownership is unconfirmed. Never infer a shared cause from a shared test name alone.

From v0.37, `incident.has_prior_fix` can flag available evidence. A successful single-job claim can include `brief.prior_fix` with the local review category, timestamps, PR and the failed and passing job IDs, attempts, runs and revisions. Only reviewed pairs whose passing job predates this failure qualify. Treat these as historical evidence. If `returned` is true the symptom recurred on the original PR or branch. The MCP bridge has no review action. Restart an existing stdio session to load an updated helper.

Each claim starts on one repository, run ID and attempt. A v0.36 collector can share it with closely matching open failures across PRs. On `stq_cases`, `incident.id` links the history and `incident.shared` indicates eligibility. On a covered run the owner includes `via_incident`, `run_id` and `attempt` pointing to the original claim. An `owned` result always means defer, even for the same agent on another run. Renew and release only the original claim. A mixed failure can list `related_incidents` but its claim stays separate.

Renew the claim within ten minutes. It expires after fifteen minutes without renewal. The server uses the client's runtime session ID when supplied and otherwise generates a private process identity. Keep a separate stdio process per investigation session. A restarted client may have to wait for expiry. Avoid mixing the CLI hook and MCP when the client does not pass the same session ID to both.

## On the Windows collector

1. Use a trusted copy of STQueue v0.35 or later with the collector running. Follow [collector enrollment](AGENT-PREFLIGHT.md#collector-setup) once per repository and client. Existing CI-enabled profiles work unchanged.
2. Store each profile under `~/.stqueue/ci/CLIENT/owner/repo.json`. Use lowercase folder and file names. CLIENT is `codex` or `claude`. Claude Desktop and Claude Code can share a Claude profile on the same machine.
3. Run these commands from a trusted STQueue distribution with Python 3.11 or later. Choose only the clients you have. Setup installs the pinned Python MCP SDK in a private virtual environment, checks each profile, and refuses to replace conflicting registrations.

```powershell
$setup = '.\skills\stqueue-ci\scripts\setup_mcp.py'
python -I -B $setup --collector --client codex
python -I -B $setup --collector --client claude
```

For Claude Desktop use **Settings → Developer → Edit Config** to find the actual file. Quit Claude Desktop before updating its configuration. Store installations can use a virtualized profile folder. Replace the path below with the absolute path from the app.

```powershell
python -I -B $setup --collector --client claude-desktop --desktop-config 'C:\path\to\claude_desktop_config.json'
```

Open a new Codex or Claude session after setup. The standalone Claude Code CLI has a separate registration from Claude Desktop. Use `--check-only` to install or refresh the local runtime and check enrollments without editing client settings. The CLI registrations use the supported [Codex MCP](https://developers.openai.com/codex/mcp/) and [Claude Code MCP](https://code.claude.com/docs/en/mcp) commands.

## From another computer

**Full tools through existing SSH.** This option runs the same server on the Windows collector. The other computer only needs the setup script, Python 3.11+, its agent client and SSH. It needs no STQueue database, API token or clone of the monitored project.

1. Use an existing trusted SSH alias to the collector account with its normal Windows home as the starting directory. Verify the host fingerprint independently. SSH must already work noninteractively. Do not expose a new shell or public port for this feature. An unrestricted SSH account grants wider access than the MCP tools.
2. On the collector, provision **distinct** remote enrollments with `--location remote` and enable CI access. Use a short peer name such as `pc2`. Keep these profiles on the collector under `~/.stqueue/mcp/peers/pc2/CLIENT/owner/repo.json`. The profile sets are independent. Never copy a local enrollment merely to reuse its identity.
3. On the second computer replace `stq-collector` with the trusted SSH alias. Run the check first. It uses strict host key checking, starts the remote process and lists access for each profile. It does not reserve any work.

```sh
python -I -B setup_mcp.py --via-ssh stq-collector --peer pc2 --client codex --client claude --check-only
python -I -B setup_mcp.py --via-ssh stq-collector --peer pc2 --client codex
python -I -B setup_mcp.py --via-ssh stq-collector --peer pc2 --client claude
```

For Claude Desktop substitute `--client claude-desktop --desktop-config ABSOLUTE_PATH`. A peer name selects credentials on a trusted host. It does not authenticate the remote machine. Use SSH to control access. Never enter a password, private key or token in a chat, a command argument or a repository.

**Forwarded check-in port only.** When you have a limited private tunnel to the [check-in port](AGENT-PREFLIGHT.md#2-start-one-private-tunnel), install the three trusted Python scripts together on the client. Use its own corresponding CI profiles at `~/.stqueue/ci/CLIENT/owner/repo.json` and run setup without `--collector` or `--via-ssh`. This mode exposes five tools. Leave the dashboard, phone and locator ports private.

## Verification and removal

On each computer list cases for the same repository. Have one session claim a test investigation. The other should see the first owner's ID, receive `owned` if it attempts a claim and receive `not_owner` if it tries to release it. Release from the first session and verify availability on the second. Check the Inbox as an independent view.

The release ZIP does not include `test_mcp.py`. For synthetic tests, open a source checkout of the same version and run it from the repository root with the installed virtual environment's Python. On Windows use `& "$HOME\.stqueue\mcp\venv\Scripts\python.exe" -I -B test_mcp.py`. These tests do not touch live profiles or contact GitHub.

Remove a CLI registration with `codex mcp remove stqueue` or `claude mcp remove --scope user stqueue`. For Claude Desktop remove only the `stqueue` entry in `mcpServers` and restart. On the collector run `stq agent ci ID disable` to disable CI access and clear that enrollment's leases. Use `stq agent revoke ID` only to revoke the whole profile and its history.
