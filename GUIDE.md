# STQueue operator guide

[Installation and safety](README.md) · [Agent setup](AGENT-PREFLIGHT.md) · [Security](SECURITY.md)

STQueue (S. Taylor Queue) is a Windows dashboard for GitHub Actions. It shows runner activity, queues, failures, worktrees, releases and storage. Monitoring is read-only. Changes require separate controls on the local PC.

## v0.37 · Resolution history

Open [Inbox → Incidents](http://127.0.0.1:47871/attention#view=incidents) and choose **To review**. The two short revisions open the failed and passing jobs. **Compare changes** opens their GitHub comparison, which can include multiple commits. Check that the failing behavior was exercised again and that the relevant change explains the pass.

- **Passed after a change** means a later job passed on a different revision. A skipped test, an unrelated commit or an environment change could explain the result.
- **Passed on the same SHA** records a recovery without attributing it to a commit. It does not establish flakiness.
- **Verified** means a local operator reviewed the pair and chose a fix category. Use **Review fix** on the collector to confirm, or **Undo review** to withdraw it. The next scan updates the view. Both actions recheck the displayed job IDs and full revisions against SQLite. A late import can invalidate a pair. The paired viewer is read-only for these reviews. The local API trusts processes on the collector PC.
- **Returned** warns that the same symptom showed up again on this PR or branch. Always check whether a past fix applies to the current revision.

The collector looks up to seven days ahead of each recorded failure for a matching completed job that started after the failure ended. It requires the same repository, workflow and job names, event, branch, base, PR number where applicable, pool and hosting. Local infrastructure errors must match the runner. Only pull requests with known IDs and pushes without PRs qualify. Cancelled and skipped jobs are ignored. Intervening failures, incomplete evidence and overlapping passes can leave a job unmatched.

Incident counts cover seven days. Resolution evidence can reach back through the retained audit ledger (up to 90 days or 20,000 jobs). A first recurrence can retrieve an older review. The view shows up to eight recent pairs per category and reports totals before truncation. Reviews are local to this collector, expire after 90 days and require both jobs to remain available. No raw log or review text is saved with the decision.

`stq agent incidents --json` includes `resolutions` per incident. `prior_matches` counts recent failures with an earlier changed-revision pass for that symptom. This is a retrospective estimate of possible reuse. It does not measure confirmed fixes, prevented investigations or token savings.

## v0.36 · Incidents

Open [Inbox → Incidents](http://127.0.0.1:47871/attention#view=incidents) or run `stq agent incidents --json` on the collector. Choose a group to see its evidence, seven daily counts from oldest to newest, current owners and links to the latest 20 failed jobs. Select **View** to inspect an active run. Paired viewers can review the same information. The previous 24-hour Inbox rules still determine which runs can be claimed.

The collector groups at least two matching failures from the last seven days. From v0.37 a single recent failure also appears when the collector has a matching recovery. It compares repository, workflow, job, hosting and pool. Local infrastructure errors also require the same runner. A local SQLite table keeps each identity and the first and latest observations, expiring after 90 days without another matching group. The timeline is rebuilt from existing audit records. Session-only history, partial scans and retention limits can reduce coverage. Up to 64 groups appear, newest first with active rows promoted. Counts include superseded attempts. Only current runs can carry an investigation. **History** means there is no linked current run. It does not certify a fix.

- **Shared investigation.** A single failed job can share an owner for a high-confidence provider limit, disk error, Windows privilege issue, PowerShell policy or Docker availability error. Named pytest failures additionally require one recorded failing case and a matching specific signal for a fixture source mismatch, socket length or dependent database objects. Confirm the cause on each revision.
- **Compare separately.** A test name alone, an older test record without a count, and runs with multiple failed jobs retain separate ownership. Unknown failures stay in their individual runs.
- **Handoff.** Claude or Codex claims the original run as usual. A second session receives `owned` and the original run ID and attempt. Only the original session can renew or release against that run. Release, expiry, loss of eligibility or revocation allows a sibling to take over. Always refresh and claim before starting work. Incidents never trigger reruns, model calls, edits or GitHub comments.

## v0.35 · Automatic PR reports

From **Inbox → PR reports** on the collector, choose a repository. **Preview only** checks a current failure against GitHub and shows the Markdown without publishing. **Enable for future failures** lets the collector post and update comments on private, same-repository pull requests as the signed-in GitHub account. GitHub can notify subscribers and run comment-triggered automation. Use one publishing collector per repository.

```powershell
.\stq.exe reports preview OWNER/REPO 123
.\stq.exe reports enable OWNER/REPO
.\stq.exe reports status --json
.\stq.exe reports disable OWNER/REPO
```

- New failed jobs qualify by completion time after opt-in, including reruns of old PRs. There is no historical backfill. The collector must be running and able to read a fresh Inbox. Only failures from the last 24 hours qualify.
- STQueue waits at least 45 seconds to group failures. It verifies the current head, repository identity, open PR, failed job, latest completed workflow attempt and signed-in account with GitHub. Stale, ambiguous and inconclusive results are skipped.
- Each comment shows up to six findings, with links to the jobs. Reports support named pytest failures and selected high-confidence infrastructure diagnoses. The locator adds a source link only with matching revision evidence. A suggested commit is a lead to reproduce. Separate jobs can have different causes.
- STQueue updates its own comment for the latest qualifying set. If a retry succeeds on the same head, it can mark the previous report as passed after rechecking all reported workflows. A new head with no qualifying failures may leave the old report in place. Always check the linked SHA.
- **Recent activity** shows the last outcome for each PR. A write with an uncertain response pauses further posting on that PR until STQueue can verify it. Edits to the comment stop automatic updates. **Disable reports** stops future publication without removing existing comments. It cannot recall an in-flight request.

The **Post to PR** manual draft, agent claims and paired viewer are separate. Automatic reporting never asks an agent to make changes, starts a rerun or assigns a user.

## v0.34 · Bug locator

In **Inbox** choose a failed pytest job and **Locate bug**. The same action appears in **Investigate** from run history. On the collector, use `stq agent cases --json` to find a job ID, then run `stq locate JOB_ID` or `stq locate JOB_ID --json`. The number identifies one job, distinct from its workflow run ID. For a shared investigation, reserve the run with [the skill](skills/stqueue-ci/SKILL.md) first. Looking up evidence never takes a claim.

The collector reads the selected job log on demand and matches its recorded test to a tracked Python file. It verifies merge parents when the checkout log identifies a PR merge. Otherwise the analysis is labeled **Recorded head**. Follow the file links to the exact revision. A separate local checkout of the monitored repository must be beside the STQueue directory with a matching GitHub origin. Make sure the required Git history and tested objects are present. A missing object or ambiguous filename can prevent attribution.

**How to read the ranking**

- A traceback line is observed in the job. Fixtures and possible calls come from a limited scan of the named test file. Dynamic dispatch, parameter values and complete cross-module call graphs are outside this scan.
- Each candidate is the most recent Git edit of a relevant line. The strongest site determines its score. Traceback frames weigh more than test definitions. Membership outside the base or after a verified passing ancestor adds evidence. Many old lines from a single commit do not add up to many votes. Scores are relative, with no probability interpretation.
- For a Unix socket length error the locator looks for a sourced shell script setting a matching temporary directory. If the test binds a literal socket filename, the longest observed fixture directory plus that filename gives an estimate. A matching script with an overlong estimate is a strong lead. Verify it with a shorter temporary directory and an unchanged test.
- The report shows at most 40 distinct failed test names from the matching file. Source attribution depends on the available traceback, local history and recognizable Python syntax. Reproduce the issue before proposing a fix.

The collector accepts only job IDs in its monitored failures snapshot at `GET /api/locate/JOB_ID`. Reports are cached in memory for ten minutes. They include repository-relative source links, identifiers and line history. Raw logs, file contents, full host paths and assertion values stay out of the report. The locator never executes repository code, switches branches, fetches Git objects, edits files, posts comments or retries workflows. Use the updated paired phone viewer to review the same results remotely.

## v0.33 · Shared CI investigations

Open **Inbox** or run `stq agent cases --json` to check who is investigating each failed run. The [agent setup guide](AGENT-PREFLIGHT.md#share-ci-investigations) covers the skill, private forwarding and optional Claude Code hook. The same claims appear in the phone Inbox with the updated viewer.

- STQueue uses the recent failures visible in the Inbox. These cover the last 24 hours on current PR heads and the latest observed default-branch push. Samples can miss older runs, other branches, new pushes or changes between polls. Check freshness when a repository scan is incomplete.
- One agent session can claim each repository, run and attempt. The database serializes competing requests. The dashboard is a snapshot and may lag by a few seconds. A profile may hold six current claims. Each lasts 15 minutes and can be renewed. A retry has a new attempt number. Superseded cases drop out of the Inbox.
- The brief includes up to eight failed jobs, a possible pytest location, other matching failures in retained history and a previous passing job when the same workflow, job, branch and PR were observed. **Same test** identifies up to six other open attempts in the same repository that name the same pytest case. Claimed attempts come first so you can coordinate a shared fix. A similar error can have several causes. Hosting distinguishes runner storage problems on GitHub from those on your own hardware.
- The collector uses local rules and history for this feature. It does not send logs to a model, edit source, start a rerun or post to GitHub. The owning agent can use the brief to choose a focused test and prepare a reviewed fix within its own permissions.

## v0.32.1 · Runner display names

STQueue uses the machine, operating system and slot in a name such as `STQ-DEV01-WIN-01`. Live cards, history, run details, failure handoffs, health checks, worktree activity and local cache summaries share these labels. A configured runner can keep its original GitHub registration and service name. Find those identifiers in **Manage runners** when comparing STQueue with GitHub or Windows Services.

Job records keep `runner` for the GitHub name and add `runner_display` when an alias applies. STQueue checks the job's repository, runner name and registration ID when available. Older records without an ID require a unique match in that repository. Hosted and unmatched jobs retain their original names. Local package cleanup still uses the original cache directory.

## v0.32 · Benchmark local decisions

Start the collector, then run the CLI on the same PC. The benchmark reads the current repository list over loopback and the matching local audit databases in read-only mode. It does not fetch logs, call a model, execute Pi tools, authorize investigations or populate the answer cache.

```powershell
.\stq.exe benchmark decisions
.\stq.exe benchmark decisions --days 7 --tokens --json
```

Choose 1–14 days. The default is seven rolling days. Only recorded jobs are available. The benchmark can see older failures beyond the dashboard's per-repository list. Use JSON to review the proposed answer and verification question for each rule that matched. The report omits job identities, repository names, prompts and recorded model answers.

**Read the groups separately.** These views can cover the same jobs.

- **Completed local reviews** reconstructs calls from completed 9B and Pi receipts. Incomplete reviews are outside this sample. The excluded count covers other completed modes and incompatible receipts. A Pi review has a selector call and an explanation call. If the operator approved only one read, Rust can choose it directly. The replay keeps the final explanation and every selector with multiple choices.
- **Cold-cache projection** skips superseded attempts and pending scans. It models one successful quick review for each unique prompt per repository, sharing results just as the collector does. It assumes capacity to finish the full queue. No manual Pi sessions are invented. Existing retries, interruptions and busy periods can change actual volume.
- **With existing cache** uses the same projection after removing matches from the current on-disk answer cache. This row requires a valid local AI configuration and cache. A match depends on prompt facts, repository, model and executable stamps, and instruction text. The cache can include answers produced after a failure occurred.

Three high-confidence rules cover Actions budget, artifact storage quota and exhausted disk space. Three experimental pytest rules require a specific log marker for a fixture mismatch, socket path length or schema dependency. Conflicting signals, bare assertions, timeouts and inconclusive scans stay with 9B. These are proposed explanations of the observed symptom. Review the sample answers before treating any match rate as a quality result.

**Token counting** requires the trusted `llama-tokenize.exe` alongside the configured `llama-completion.exe`. STQueue passes each distinct prompt to the offline tokenizer over standard input with the current quick GGUF. Results cover raw prompt text only. Chat formatting, schemas, generated tokens, latency and monetary savings are outside this measurement. Without `--tokens`, token counts are null. A tokenizer failure stops measurement. The live queue, permission checks and 27B path are unchanged.

## v0.31 · Connect an iPhone away from home

**STQueue Remote.cmd** runs a dedicated viewer behind [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve). The Wi-Fi viewer and its pairing codes still work separately. Only use a trusted PC account and a phone you control.

1. Install [Tailscale for iOS](https://tailscale.com/docs/install/ios). Sign in and allow the VPN. On the PC, launch **STQueue Remote.cmd**. It offers to install the [Windows client](https://tailscale.com/docs/install/windows) if necessary. Use the same personal Tailscale login on both devices.
2. Confirm the intended iPhone by name and Tailscale address. A connected device in the selected account can be enrolled even when it is currently away. Select only a personal, untagged iOS device. This grants that device access to the mobile dashboard, including AI prompts and CI data, and the ability to enable Pi approvals.
3. Review the private URL before enabling HTTPS. The certificate can publish the PC's full Tailscale DNS name in [certificate transparency logs](https://tailscale.com/docs/how-to/set-up-https-certificates). Rename the PC in Tailscale first if that name is sensitive. Enable MagicDNS and HTTPS in your tailnet if prompted. The launcher refuses a conflicting Serve or Funnel route on port 8443.
4. With Tailscale connected on the phone, open the printed HTTPS URL in Safari. Turn Wi-Fi off temporarily to test cellular access. You can save the site to your Home Screen. If access fails, check that both devices are connected and tailnet policy permits the phone to reach the PC on TCP 8443.
5. Go to **History → Failures → a job → AI Inspector → Enable Pi for 1 hour**. Choose the reads and confirm the one-time investigation. **End Pi access** ends this grant. Reloading also drops the key in this tab. You can start a new grant from the enrolled phone while away. The remote viewer has no file approvals, PC pairing, admin controls or desktop API routes.

Keep the PC awake. Leave the collector, remote viewer and Tailscale running. If you restart the PC, relaunch **STQueue Remote.cmd** and select your phone again. To remove access, use **Stop STQueue Remote.cmd**. It stops this viewer and removes the matching Serve mapping if it can verify it. Check `tailscale serve status` if the PC was disconnected. For a lost phone also remove the device from Tailscale.

The remote phone backend binds to `127.0.0.1:47875` only. Port 47874 belongs to agent check-ins. Stop any older remote viewer with its matching launcher before upgrading. The new launcher refuses to replace a different Serve route. It checks forwarded HTTPS host, identity and source address against the selected phone and PC node IDs in Tailscale status. Identity lookups are cached for up to 15 seconds. A change to the DNS name or addresses may require restarting setup. The loopback interface is trusted. Never forward the PC dashboard, pairing listener, agent API or Wi-Fi viewer through Serve. Do not enable Funnel.

## v0.30 · Review AI output and approve Pi from a phone

On the same trusted private Wi-Fi, [pair the phone](#review-on-an-iphone) and choose **History → Failures → a job → AI Inspector**. The phone Inbox also links to the inspector on jobs with AI details. The regular QR lets you compare previous answers and expand prompts, selected reads, evidence, host samples and validated output. Treat this history as private.

To authorize one investigation, follow these steps.

1. On the PC, open [Connect](http://127.0.0.1:47872/connect) and choose **Pair for Pi investigations → Show Pi approval QR**. Scan that code in Safari and use the tab it opens.
2. On the phone, open a failed job's **AI Inspector → Research with Pi**. Select the timing, recurrence or classifier summaries to allow. No boxes are preselected.
3. Choose **Review selection**. Verify the repository, job, attempt and reads, then tap **Approve once & run** within 90 seconds. Choose **Back** to change the scope or close the inspector to discard the confirmation.
4. Check the live history for a review marked **Approved once from a paired phone**. Both 9B model calls run on the PC. A busy runner, a stale snapshot or changed evidence can prevent the review. If a reply is lost, check history before submitting again.

The Pi code grants up to one hour of Pi approvals, limited by the viewer session. Refreshing the tab drops this privilege. Showing a new Pi code replaces the previous Pi pairing. **Revoke Pi access** blocks new approvals without revoking the separate file-decision key or stopping a running investigation. Use **Stop review** on the PC to interrupt one. The phone cannot refresh 9B, run 27B or stop reviews. The viewer serves the page over HTTP on trusted private Wi-Fi only. Keep the QR private.

## v0.29 · Audit local reviews

Open a failed job on the PC and choose **AI Inspector** beside the local explanation. The picker shows the most recent 12 matching reviews. Expand a step to see the input STQueue sent to llama.cpp, the model settings and the validated output. The hardware figures are sampled across the PC and include concurrent workloads. A stopped or rejected review records its status without storing rejected text. Model reasoning is disabled.

**Refresh 9B** requests a fresh explanation, useful when an older cached answer has no recorded history. A reused result shows its source job. An exact match requires the same repository, model configuration and normalized facts. The collector keeps up to 2,000 review records in the local explanation database. It prunes records older than 14 days on startup and on new reviews. The records are local troubleshooting history, editable by anyone with write access to that database.

### Optional Pi investigations

On a PC configured for local explanations, expand **Research with Pi**. Select the summary reads for this job attempt and choose **Approve once & run**. Nothing is selected by default.

- **Timing** compares the job duration with the median and sample count.
- **Recurrence** counts matching failures in this repository's diagnostic window and reports retry status.
- **Signals** returns only the classifier's diagnostic markers.

The first local 9B call selects one approved read or all approved reads. Pi Agent Core dispatches them in order. STQueue checks each request and supplies the selected results alongside the basic finding to a second 9B call. Expand the timeline to compare approved reads, actual reads and the result. A Pi review has its own history and leaves the automatic and 27B answers intact.

The **Review local CI summaries** preflight preset must match. Pi reviews require idle runners throughout and check the 9B GPU and 6 GiB host-memory requirements before each model call. The 27B review still requires 16 GiB. **Stop review** interrupts a running Pi or 27B review. Closing the inspector leaves it running. Paired phones can inspect the audit history. Starting Pi from a phone requires [separate approval pairing](#v030--review-ai-output-and-approve-pi-from-a-phone).

### Installing the Pi adapter

Pi is optional. Install trusted Windows x64 Node.js 26.15 or later in the 26.x series with npm. From the matching trusted STQueue source checkout, provision the locked packages in a dedicated directory.

```powershell
$runtime = Join-Path $env:LOCALAPPDATA 'STQueue\pi\runtime'
New-Item -ItemType Directory -Path $runtime -Force | Out-Null
Copy-Item -LiteralPath 'integrations\pi\package.json','integrations\pi\package-lock.json' -Destination $runtime
npm ci --prefix $runtime --omit=optional --ignore-scripts --no-fund
node --test integrations/pi/review.test.mjs
```

Add `"pi": "D:/TrustedNode/node.exe"` with the real absolute Node executable path to the local AI settings below, then restart the collector. Remove that key to disable Pi. The release embeds the adapter code, while Node and the Pi dependencies are installed separately. The adapter uses a cleared environment, the Node permission model and a fixed pipe protocol. It reads its runtime folder and receives structured data from STQueue. It has no checkout tools, GitHub credential, shell or provider connection. Node permissions are guardrails for trusted code. Protect the entire runtime directory and configuration from other users and workflow jobs.

## v0.28 · Explain a failed job locally

Open **Details → Diagnostics → Failures** and pick a job. The original finding and suggested next check stay visible. **Local explanation · 9B** appears when the automatic analysis finishes. Choose **Dig deeper · 27B** while the runners are idle to compare a second explanation with the first. The longer review includes the attempt, job duration, historical median when available and frequency of similar failures. Verify both against the failed step before acting.

The same control appears on failed jobs in the PC Inbox and run details. In the terminal or Windows viewer, press **6** to open Diagnose, **I** for the run or **L** to open that failure in the browser. A paired phone shows completed explanations in job details. Manual 9B refreshes and 27B reviews require the local dashboard. The `stq diagnose --json` command includes `failures[].ai` when configured. Neither model writes to GitHub, changes the finding, takes remediation actions or adds its answer to an agent handoff.

### Optional setup for Windows and NVIDIA

The default installation does not run or download models. To opt in, use a trusted Windows x64 CUDA build of llama.cpp with the matching runtime DLLs, an NVIDIA driver with `nvidia-smi.exe` in System32 and the text GGUF weights. Tested with llama.cpp b12977, Qwen3.5 9B Q4_K_M and Qwen3.8 27B UD-Q4_K_M on an 8 GiB GPU and 32 GiB of RAM. The launch options target this setup. Verify each download and keep the files outside monitored checkouts and runner workspaces.

Create `%LOCALAPPDATA%\STQueue\local-ai.json` as UTF-8 without a BOM. Replace the example paths with trusted absolute paths. This setting allows execution of the specified binary. Protect the settings and binaries from other users and workflow jobs. Omit `deep` for 9B only. Include `wsl` when this host runs Linux workers inside WSL. Restart the collector to pick up changes.

```json
{
  "completion": "D:/LocalModels/llama/llama-completion.exe",
  "quick": "D:/LocalModels/Qwen3.5-9B-Q4_K_M.gguf",
  "deep": "D:/LocalModels/Qwen3.8-27B-UD-Q4_K_M.gguf",
  "wsl": "Ubuntu-24.04"
}
```

The collector runs one below-normal-priority inference at a time. It checks host load, available RAM, GPU temperature and free video memory. 9B waits for at least 6 GiB of available RAM. 27B requires at least 16 GiB, current runner data, all monitored runners online and idle, and an empty queue. It checks Windows worker processes and the configured WSL distribution. If work starts or the snapshot goes stale, it stops the review when detected. You can request it again when idle. Polling can briefly overlap new work.

Automatic reviews cover the current diagnostic window and skip jobs replaced by retries. Identical 9B inputs from one repository can reuse a result. On upgrade, the collector can refresh up to 24 test failures from the last seven days by reading two older jobs per poll. When a deep review lacks diagnostic signals, STQueue may read that job's log or annotations again via the GitHub CLI. Only built-in signal names, controlled labels, context keywords and numeric or Boolean facts enter the local prompt. Model responses are suggestions. They can miss context and contain mistakes.

Results are cached locally in `%LOCALAPPDATA%\STQueue\explanations.sqlite`. Entries older than 14 days are pruned on startup. To turn off inference, remove or rename the local settings file and restart the collector. You can discard the explanation cache with the collector stopped. The normal history database remains independent.

## v0.27 · Hand off a PR

Choose an individual PR item in **Inbox** or a failure in **Details → Failures**. **Copy for agent** keeps the full report on your clipboard. **Post to PR…** opens a separate draft for one PR. The default draft uses identifiers, fixed diagnostic labels and GitHub links. Review any text you add for sensitive information.

- Choose **Comment only** for a regular conversation comment.
- Choose **Mention PR author** to address the account that opened the PR. A shared account may represent several agents. When a unique local Codex thread matches the repository, branch and PR, its link appears separately in the preview.
- Choose **Mention agent or user** and enter the exact handle configured by your repository. The mention goes at the start of the comment. It can trigger a workflow or incur costs. Delivery to a specific session depends on that integration.
- **Comment and add assignee** adds one eligible GitHub account and preserves existing assignees. **Add assignee only** skips the comment. If the comment succeeded but assignment was unconfirmed, check the PR before using this second option.

Choose **Review handoff** to check the repository visibility, account, target and final text. The preview makes read requests only. The final action uses GitHub CLI credentials and requires the relevant repository permissions. STQueue checks the open PR head and sender again before sending. The preview expires after two minutes and can be submitted once. If confirmation is missing, check GitHub before retrying.

In the terminal, select a failure under **6 Diagnose**, then press **M** for the local draft or **X** to copy. From **Worktrees**, use the control on an individual PR. In **Conflict trace**, choose the relevant side. On a paired phone, choose **Copy PR draft** and open the PR to review and post in GitHub. The phone server has no handoff write route.

## v0.26 · Choose how much to see

- **[Daily brief](http://127.0.0.1:47871/)** opens by default. The heading counts paused actions waiting for approval. An access review means a policy deserves attention. A report from a linked conversation still needs verification. When data is stale or sampled, check the notice before acting.
- **[Inbox](http://127.0.0.1:47871/attention)** groups failed runs within each repository. High-confidence disk errors stay separate by runner type. Other failures can have different causes. Choose a PR in the diagram or a run in the list for evidence, links, handoff and snooze. Snoozing one reminder for an hour changes only this browser. A waiting approval still counts while snoozed.
- **[Live board](http://127.0.0.1:47871/#live)** shows registered runner capacity and active jobs, including GitHub-hosted jobs. Those jobs need no local runner slot. Select a job to see its steps and GitHub link. The board reports when counts exceed the displayed sample. **This PC** reports the collector host even when filtering by repository.
- **[Details](http://127.0.0.1:47871/#details)** keeps the original charts, Catch up, diagnostics, usage, queues and history. **Tools** opens runner management, agents, worktrees, conflict traces, artifacts and releases.

In the **Rust terminal**, press **W** for the browser or **N** for the grouped Inbox. The terminal shows the collector’s item count before browser snoozes. Amber on the Inbox shortcut indicates a paused agent. On a paired phone, choose **Home** for Daily brief, Live board and Details. Tap the bell for Inbox. Only the approval-enabled pairing can decide a paused action.

## v0.25 · Read job history across days

In the desktop and terminal views, **Ended** and **Created** use local time in `MM/DD HH:MM` format. The same convention appears in the completed runs list, recent failures and each idle runner’s last job. Double-click a completed run for the year and seconds. **Run** and **Wait** remain durations. Live rows still show estimated time left.

## v0.24 · Install missing template tools

On the PC, open **Manage runners → Templates**, save a template with required tools and select **Review dependencies** on its card. The same review is available under **Services** when the selected template is missing tools. Check the target host, package list and versions. Expand individual rows for SHA-256 values. The preview only queries package metadata.

Type the displayed phrase, choose **Review on PC** and confirm in the native desktop prompt. Reviews expire after five minutes and can be submitted once. Versions are pinned for this transaction. A future review resolves the then-current candidates. Saving a template, viewing a phone dashboard or starting a job never triggers an install. Runner registration requires a separate review.

| Tool | Windows machine package | Ubuntu package |
| --- | --- | --- |
| Git | Git.Git | git |
| Node.js | OpenJS.NodeJS.LTS | nodejs |
| Python | Python.Python.3.13 | python3 |
| Rust | Rustlang.Rust.MSVC | rustc, cargo |
| Java | Microsoft.OpenJDK.21 | openjdk-21-jdk-headless |
| .NET | Microsoft.DotNet.SDK.10 | dotnet-sdk-10.0 |

* **Windows** uses [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/winget/install) from the local account's WindowsApps directory. STQ compares the exact source, package ID, version and manifest installer digest again before requesting each x64 machine install. WinGet verifies downloads. Upgrades and dependency expansion are disabled. Missing WinGet, PowerShell 7, unsupported or localized manifest output, and agreement prompts may need manual setup.
* **WSL** uses [Python APT](https://apt-team.pages.debian.net/python-apt/library/apt.cache.html) in the running Ubuntu guest. The guest needs Python 3, python3-apt and an up-to-date local index. STQ resolves new packages and dependencies from trusted Ubuntu archives. After approval, it rechecks the full version and digest list as root and commits that same dependency graph. It refuses upgrades, removals and unresolved dependencies. PowerShell on Linux needs manual installation. STQ does not add software sources or update indexes.
* **Scope** is the entire Windows host or selected WSL guest, including other repositories. Provision during a quiet window. STQ checks fresh fleet data, maintenance and active workers before installing. This does not reserve runners against new jobs. System installers can have side effects, including PATH changes. Completed packages remain after partial failures. Check **Change history** and **Health** before retrying. Restart affected services separately if needed.
* **Verification** checks standard locations after installation. Tools already detected are left alone. These checks do not assert per-job PATH, tool versions for pre-existing installations, or availability of other build prerequisites.

## v0.23 · Runner templates and service health

Open [Live board](http://127.0.0.1:47871/#live) → **Manage runners** on the local PC.

* **Templates** shares a library across monitored repositories. Create a template or duplicate a Linux or Windows base. Name it, choose up to five extra GitHub labels, select required system tools, and enter minimum free disk and available RAM in whole GiB. Zero disables that threshold. Save, edit, duplicate or delete here. Detach linked comparisons before deleting or changing platform.
* Choose **Use for install**, verify the intended private repository, slot and labels in **Services**, then review. A custom template needs a fresh, passing host check at review and confirmation. New installations add the template labels alongside `stq-linux` or `stq-win`. STQ keeps a comparison for the repository ID and registered name after a successful install. Base installs retain the existing defaults. Label choices can change which workflows GitHub routes to this computer.
* **Health** compares local service state to GitHub. Expand a row to see its service, process, startup setting, account and folder checks. **Compare** attaches a saved template for diagnostics. Choose **Service checks only** to detach. Editing updates all linked expectations without relabeling or restarting services. A reused name in the same repository inherits a comparison until detached. Remote runners have no local service evidence.
* Health reads Windows service metadata and systemd in the configured running WSL guest every 90 seconds. **Check now** requests another sample, limited to one start per 10 seconds. After 150 seconds, stale data cannot satisfy template requirements. Windows resources cover C: and host memory. Linux resources cover the filesystem at /opt and guest memory. Tool checks look for files in standard system locations. Per-account tool caches, executable versions and service account permissions still need verification in a job. Health checks never install tools, execute discovered files or grant privileges. Tool installation requires a separate dependency review. Templates cannot contain scripts.
* Templates and links live in `.local/runner-templates.sqlite3` beside the collector. A stale edit is rejected if another window has saved a change. The phone Health view and `service_health` in the local status and summary responses expose results for review. Template writes stay on the PC.

## v0.22 · Runner maintenance

Go to [Live board](http://127.0.0.1:47871/#live) → **Manage runners** → **Maintenance**. This panel shows host headroom and queued jobs that match local registrations across monitored repositories. A job needs a matching repository and every requested label. GitHub controls dispatch, runner groups and eligibility. An unmatched job can be intended for a GitHub-hosted runner.

Automatic changes start **off**. Select a repository, or explicitly include all repositories on this PC. Review the exact registration list, type the confirmation, then approve the desktop prompt. Each approval covers up to 32 listed runners for up to eight hours. A runner may belong to only one session. Adding a repository or installing a runner cannot expand an existing approval. Native Windows services may require Windows administrator approval for each change. Session approval grants no installation, removal, registration or routing rights.

| Control | Behavior |
| --- | --- |
| **Stop after job** in Services | Watches one busy runner until the first confirmed idle period. |
| **Drain** | Waits for each online runner in scope to become idle, then stops its service. No job cancellation or registration changes. GitHub can still assign work between checks. |
| **Recover** | Watches previously online services. After at least 90 seconds offline and sufficient headroom, attempts a start. A stop outside STQ can look like an outage. End the session first for planned downtime. |
| **Balance** | Includes recovery. Keeps a warm runner per repository, OS and identical label set. Parks idle extras after 10 idle minutes or at least 30 seconds of high load when no matching jobs are waiting. Restarts parked services for remaining compatible demand when resources permit. |
| **Resume parked** | Restarts only services STQ stopped during this collector lifetime. End the policy covering them first. |

For competing starts, queued work gets priority, followed by fewer busy local runners, least recently granted capacity, then longer wait. STQ makes one change at a time. Automatic starts and balancing have a one-minute cooldown. Existing manual choices and repository boundaries remain in force. This policy cannot move a registration between repositories or guarantee GitHub's queue order.

The collector requires two distinct observations at least ten seconds apart and pauses on stale, incomplete or failed GitHub polls. The service helper rechecks GitHub identity, idle state and local ownership. A failed change or eight changes for one runner pauses its rule. Under **Change history on this PC**, check the outcome before retrying. Host headroom uses the same CPU, disk and memory thresholds as Details, independently of how many runners are idle.

**End session** cancels future changes. Ending a session, expiration or restarting STQ leaves services in their current states. Sessions and the record of parked runners are held in memory. After a collector restart, use **Services → Start** for a stopped runner. Host startup may start services automatically. Phone Health and the local `maintenance` field of `/api/status` and `/api/summary` expose read-only status. Only the PC dashboard can submit a change.

## v0.21 · Multiple repositories and runner management

Open [Details](http://127.0.0.1:47871/#details) and choose **Manage runners** above the runner table. Select a private repository, choose Linux (WSL2) or Windows and review an unused machine slot. Check the repository, generated name and routing label. Type the displayed name, confirm on the desktop, then approve Windows elevation for native services. Changes run one at a time. If you close the panel during a change, reopen it for the result and recent change history. The helper records completed attempts in `.local/fleet-events.jsonl`. The paired phone shows status only.

- A runner is installed for **one trusted private repository**. Monitoring another repository never grants it compute access. Require admin access on GitHub. The current manager needs a complete fleet of at most 100 registrations in that repository.
- The PC needs GitHub CLI signed into github.com, PowerShell 7 under Program Files and the matching bundled `src/fleet/manage.ps1` alongside this build. For Linux, configure a running systemd WSL2 distribution with x86-64, Python, curl, runuser and runner prerequisites. Windows uses x64. STQ verifies GitHub's package SHA-256 before extraction.
- The installer provisions a dedicated service account per slot. Linux uses a locked user without Docker access. The service starts with its distribution. Windows uses a non-administrator local account. Code can still access resources available to those accounts. A persistent service is unsuitable for untrusted jobs.
- New installations use `STQ-BUILD01-LINUX-01` or `STQ-BUILD01-WIN-01` style names and the custom label `stq-linux` or `stq-win`. Choose a unique machine code per PC. Installation does not change workflows, repository variables, credentials for existing services or job dependencies. To route a trusted job, use its new label in the workflow.
- **Stop** requires idle checks, including a fresh GitHub check. It is a temporary stop. GitHub can still dispatch work between checks. **Remove** requires a separately stopped, offline STQ installation. It removes the registration and service, retains the account and working directory, and never clears workspace data. Keep retired or partially installed slots reserved. Inspect the service and GitHub registration before retrying on a failure. The installer never uses automatic replacement.
- Existing services can have local display aliases pinned to repository, registration ID, OS and original name. Existing bindings support start and stop on the original Windows and WSL service layout. Their GitHub names and labels stay intact. STQ blocks removal of these pre-existing registrations.

### Universal defaults

Run and job history allocate space per repository. GitHub's default branch guides recovery and investigation. Repositories with no artifacts remain selectable. GitHub inventory is read-only unless a supported storage provider has been enabled on this machine. An unknown or absent provider grants no cleanup rights. The optional `stats-magic-v1` adapter is limited to the original main-branch host pairs and verified PR cache format. All previous review, age, identity and checksum checks remain. The local profile must match the full repository name and numeric GitHub ID. After a rename, review local settings before re-enabling management.

Use `.stq/workstreams/*.md` for cross-project intent notes. The comparison engine recognizes simple numeric version changes in VERSION, version.txt, package.json, Cargo.toml and pyproject.toml, and source constants ending in _VERSION. This is advisory diff analysis. Missing context, dynamic declarations and nonstandard indentation can prevent detection. The optional minimum phrases only apply to their configured version key.

Copy the relevant settings from `integrations.example.json` to `.local/integrations.json` beside STQ and restart to change the machine code or opt into extra note directories. Profiles are local. Never trust repository-controlled configuration to grant execution or cleanup access. Version sources for release review remain separate in `.local/release-sources.json`.

## v0.20 · Releases across repositories

Open **Tools → Releases** from Daily brief. With **All repositories** selected, STQueue shows a page of up to six monitored projects at a time. Pick a row to inspect a project. Use the repository selector to jump to another project. A single configured repository opens directly. **Release review** on a paired phone uses the same read-only data.

GitHub's designated latest publication has priority. Without that pointer, the detail view shows the most recently published stable release in the sample, if available. Pre-releases, drafts, and Git tags remain separate. Tags without a matching sampled release do not establish a publication date. STQueue groups common version prefixes such as `cli/v1.0`, `api-v2.3`, and `@team/client@3.0.0`. These groups are inferred from tag names. Previous-release comparisons use an earlier published tag in the same group. The exact ref commit is used when available. A moving target branch never establishes which commit shipped.

The default branch and its revision come from GitHub. When possible, the source card reports the commit distance from the latest published tag. STQueue checks root `VERSION`, `version.txt`, `package.json`, `Cargo.toml` and `pyproject.toml` for literal versions at that revision. Dynamic or ambiguous values can be missing. A declaration is source evidence only. The panel lists matching deployment tags, recent CI by exact SHA, and active workflows whose names or filenames suggest release, publishing or deployment. **All workflows** is available for custom names.

Optional mappings belong in `.local/release-sources.json` beside the installed executables. No repository requires a mapping. Each repository may have up to four entries. Use a recognized manifest path or a Python `version.py` or `*_version.py` with a literal `VERSION` or `*_VERSION` assignment. STQueue never executes the source file. The optional `series` field associates the label with a tag prefix.

```json
{
  "example/project": [
    {"label": "CLI", "series": "cli", "path": "tools/cli/Cargo.toml"},
    {"label": "Service", "series": "service", "path": "app/version.py", "key": "SERVICE_VERSION"}
  ]
}
```

Views are fetched on demand and cached for three minutes. The overview checks the latest pointer and can inspect up to 20 releases for a fallback. Details sample up to 50 releases plus GitHub's latest, 100 tags, 100 workflows, six version files and 50 deployments across five environments. Open `/api/releases/0` for the first overview page or `/api/review/0` for the first configured project. Both indices start at zero.

## v0.19.1 · Add a repository

Press **+** on the PC or choose **+ Repo** beside the repository filter in [Daily brief](http://127.0.0.1:47871/#repositories). Enter `owner/repo`, paste an HTTPS GitHub repository URL or browse up to 50 recently pushed repositories using the PC's signed-in GitHub CLI. Selecting a suggestion checks access. Review the repository name, visibility, Actions access and runner count before choosing **Add repository**. A zero runner count is allowed.

STQueue appends the verified repository to the active config and starts monitoring it on the next poll. **View** selects it once the first sync completes. Existing repository selections remain available. Audit history is carried forward to the expanded repository list. Paired phones receive the new repository's activity automatically. Configuration changes are available on the PC only. This does not clone a repository, register a runner, grant permissions or change any workflows.

Starts with `--repo` overrides are read-only. An external settings edit during review requires a restart to avoid overwriting it. The add flow supports active repositories where the signed-in account can read both Actions runs and the repository runner list. The check expires after five minutes.

## v0.19 · Git graph, release review and investigation

Open **F3 → G** or [Git graph](http://127.0.0.1:47871/worktrees#graph/0) to follow real commit parents. Choose a checkout to highlight its ancestry. Search by branch, PR, subject or SHA, then press Enter to advance. Select a commit to inspect its parents, linked checkouts and recent CI. The graph reads up to 80 commits from HEAD, local worktree tips and their cached base. STQueue checks the origin and leaves the refs untouched. Remote tips outside that history appear separately.

Use **F3 → L**, **Tools → Releases** on Daily brief, or [Release review](http://127.0.0.1:47871/worktrees#review/0) to compare GitHub's latest release with the default branch. Select a tag for release notes and comparisons. Deployment records show the latest attempt per exact environment name, plus an earlier success where available. GitHub status alone cannot verify the running software. Publishing and deployment remain in the existing workflows.

Review opens on demand and caches GitHub metadata for three minutes. The sample includes up to 50 recent releases plus the latest pointer and up to five environments from 50 deployments. For each environment it reads the newest status and checks at most two older attempts when needed. Missing permissions, failed lookups and absent records leave evidence gaps.

Use **Investigate** from Catch up, failure details or a linked agent. Each timeline uses the recorded repository, run ID, attempt and commit. It includes recent permission changes and tool events when available, and marks possible links from earlier edits to paths in the commit. An approval alone cannot confirm execution. A shared branch or file cannot establish authorship. The collector checks local Git first and can request one commit from GitHub when necessary. It returns up to 60 filtered filenames, without patch text, alongside the event summary. A later PR head is shown separately.

The read-only endpoints are `GET /api/graph/{repo-index}`, `GET /api/review/{repo-index}` and `GET /api/investigate/{run}/{attempt}`. Repository indices start at zero in `/api/status`. Run selection uses the last 24 hours of completed runs, keeping the most recent completed attempt for each run. On a paired phone, open **Queue** or **Worktrees**. The phone viewer uses the existing authenticated, encrypted feed protocol and supports the same review tools. Run **STQueue Phone.cmd** on the PC to activate a staged viewer update and pair again.

## v0.18 · Catch up

Press **U** in the desktop viewer, open [Catch up](http://127.0.0.1:47871/#catchup), or expand **Last 12 hours** on the phone's Queue. The chart divides the displayed period into 24 equal time intervals. Red marks failures in each interval. The first visit uses a rolling 12 hours. **Mark caught up** saves a timestamp and history position on this browser, separately for each repository selection and All repositories. **Undo** restores the previous position until you leave the selection or reload. Reading or refreshing does not advance it. **1h**, **12h** and **24h** are temporary views.

- **Inbox** shows currently open items, including older ones, with the same snoozes as the inbox. Checking in leaves requests and permissions untouched.
- **Failed** links to the latest completed attempt. If a matching job diagnosis is available, select it to inspect the evidence in STQueue.
- **Runs** counts each repository and workflow run ID once. Passed excludes recovered runs. Recovered means a successful result followed a failed attempt of the same run. Inspect both attempts on GitHub. Other includes cancellations and skips.
- **Agents** shows recent permission changes, file reviews, reported completions and linked turn completions. Select a row to inspect that agent's audit trail. A turn can end while the overall task continues.

The collector builds a read-only snapshot at `/api/catchup` from the local run history. It covers up to 24 hours within the existing 5,000-attempt retention limit. A newly imported result may appear after check-in even if it ended earlier. A retry still in progress can leave its last completed result visible. The viewer reuses the compact agent feed described below, including its history limits. Results can be incomplete during downtime or missed polls. Marking is unavailable during stale or failed syncs. Browser bookmarks are independent between devices and contain no agent messages, filenames or pairing credentials.

## v0.17 · Agent audit trail

Press **A** on the PC or open **Agents & access** on the phone. Each agent has **Access**, **Changes** and **Audit** views. A pending permission change opens first. **Observation only** and **Reports only** describe where evidence comes from. **File scope configured** means the collector has a rule. Confirm the runtime hook separately.

Open [Audit trail](http://127.0.0.1:47871/agents#audit) for all agents, or choose **Audit** on one agent. Search by agent, node, repo, path or outcome. Combine words such as `docs denied`. Filter by **Requests**, **Changes** or **Activity**. Expand a record for its source and timing. **View agent** opens the latest known policy. Search stays in memory in this view.

File requests show one row per exception, ordered by the most recent recorded timestamp. Expand it to see the scope check, request time, phone decision and when STQueue released approval, if applicable. A release cannot prove the tool ran. A phone decision identifies the channel only. STQueue does not identify the person holding the phone. Earlier requests may lack a recorded rule. Self-reported activity comes from the agent. Observed results come from the linked session.

This is a recent history. Per agent the PC shows up to 20 file requests created in the past day, 32 permission changes and 24 activities. The paired viewer receives up to 6 requests, 6 changes and 8 activities for each of up to 80 priority agents. These limits describe visibility. Local request rows are pruned on subsequent exceptions or removed at revocation. In-scope tools, checks rejected before a request was created and operations outside the hook can leave no request record. No historical row can approve a tool.

## v0.16 · Worktrees and phone decisions

Press **F3** for one row per checkout. Use **1** Local, **2** Open PRs, **3** Alerts and **4** Shared. Arrow keys change the tab or selection. **Enter** expands the selected details, **Esc** returns, and **F3** closes. Worktree states and comparisons use the latest scan. Red marks conflicts, amber marks review and blue marks shared paths.

See [Connect another computer and pause file actions](AGENT-PREFLIGHT.md#connect-another-computer-and-pause-file-actions). An enrolled agent running the optional pre-tool hook can wait for a one-time decision on a specific file. A normal phone QR is read-only. **Pair for file approvals** on the PC creates a separate, temporary decision key. No hook, remote agent, SSH service or permission is enabled automatically.

## v0.15 · Permission drift

Press **A** or open [Agents](http://127.0.0.1:47871/agents). Choose **Drift** for agents with unreviewed access changes. Select **Changes** on an agent for a timeline and **Compare** to see the latest settings against the first observation or your reviewed reference. **Inbox** also flags expansions, new sensitive indicators and changes that need review.

The PC can set a reviewed reference. This updates STQueue’s comparison only and keeps the timeline. Existing broad-access warnings remain visible. The phone’s drift timeline is read-only. Run `stq agent drift --json` for agent-readable history and pending counts. See [history, review and coverage](AGENT-PREFLIGHT.md#permission-drift).

## v0.14 · Permission preflight

Press **A** and choose [New preflight](http://127.0.0.1:47871/agents) for a proposed agent, or **Check access** on an existing agent. Pick the intended task and compare file reads, writes, network access, administrator rights and credentials with the task target. **Preview target** simulates that setup. **Reset** restores the original. **Copy for agent** prepares a short handoff without private paths or credential values.

**Hold** flags excess access or possible exposure. **Review** means a question remains. **Matches preset** describes a proposal only. Confirm runtime permissions separately. These checks never start, block or change an agent by themselves.

The PC can check filenames in a known local worktree. Phones compare settings locally using the paired session. [CLI examples and limits](AGENT-PREFLIGHT.md) cover independent proposals, recorded policies and the optional launch gate.

## v0.13 · Agents & access

Press **A** or open [Agents](http://127.0.0.1:47871/agents). On the paired phone tap **Agents & access** on Queue or Worktrees. Open **Review** to see broad permissions and possible secret exposure. **Quiet** includes missing or expired check-ins. The latest snapshot shows the agent's location, source, reported objective, associated PR, permissions, and recent activity.

**Linked Codex sessions** use the most recently observed sandbox policy in the linked local event stream. Broad read and write rules, drive roots, more specific read-only paths, network policy and approval mode can coexist. An administrator label requires explicit evidence. The collector cannot infer effective Windows access or all temporary approvals. A completed turn can still show its last policy.

**Reporting agents** have an enrolled provider, location and repository. Their resource access and activities are self-reported. Only a fresh report can ask for input. A machine-level grant or explicit admin access raises a flag even if a scan finds nothing. Reported credentials and sensitive filename categories also raise flags. Check the source and reduce unnecessary permissions in the agent's actual runtime. STQueue grants no permissions and makes no changes to agent policies.

**Coverage** is limited. For opted-in Codex sessions, the collector inspects filenames in the linked worktree and, when the recorded read policy is broad, selected user-profile locations. A scan skips links and bulky folders and stops at four subfolder levels, 3,000 entries or a time limit. It runs on a new policy and approximately every five minutes while linked. Indicators such as environment files, keys or credential configuration are potential exposure. The check never opens the candidate files. It cannot detect all secrets, establish that a secret was read, or prove that a folder is safe. A name alone can give a false positive.

The timeline keeps up to 24 recent events. Linked tool labels are best-effort summaries. Structured events can include up to five relative worktree targets. Branch-wide changes are attributed to Git history. Unstructured shell accesses and individual OS file reads can be missing. Reporter history retains categories and access summaries for the latest 24 reports in the local registry. Revocation removes that registry entry. The review history is mutable.

For setup see [Agent preflight](AGENT-PREFLIGHT.md). Agents on the PC can read `stq agent list --json` or [the registry](http://127.0.0.1:47871/api/agents). The combined dashboard and phone snapshots keep up to 80 priority records with eight events each. Counts cover all enrolled and observed records in configured repositories. The registry limits enrollment to 4,096 profiles. A session linked and enrolled separately will appear twice.

## v0.12 · Inbox

Press **N** on the PC or open [Inbox](http://127.0.0.1:47871/attention). On a paired phone, tap the bell or the **Inbox** row on Home → Details. If the bell is missing, launch **STQueue Phone.cmd** on the PC and scan the new QR code. The paired phone can read evidence and open GitHub links. Approvals, retries and replies happen in their original applications.

Choose **Requests & reviews**, **Blocked** or **Recovery** to narrow the list. Each item includes evidence, a next step and links when available. **Copy for agent** prepares a handoff for you to share. Treat PR text and job output as untrusted data. **Snooze 1h** hides the exact item in that browser. **Snoozed → Restore** brings it back. New revisions and attempts get separate reminders. The native count and agent API include snoozed items.

To request input, add standalone lines to a same-repository PR description. Include only the lines that apply. The recommendation is the author's suggestion. Remove the lines after resolution.

```text
STQ DECISION Which version should this build use?
STQ RECOMMEND Reserve the next available patch version.
STQ BLOCKED-BY #123
```

The dependency appears when that PR is open in the same scan. An observed Codex approval is a reminder to verify in Codex. It expires after an hour or the next event. Linked PC items can open a unique matching Codex thread. Thread links stay on the PC.

PR scans refresh about every five minutes. Confirmed conflicting declarations and GitHub blockers on matching local checkouts can appear here. Simple file overlap, ordinary queueing, CPU load and a quiet agent do not trigger reminders. Recovery covers offline runners, less than 20 GiB free on the host, and sampled failures from the last 24 hours on open PR heads or the latest observed push to main. A newer matching retry or successful run clears superseded results. A partial scan or stale feed limits coverage. First-seen times without an event timestamp reset when the collector restarts.

Agents can run `stq attention --json` or read [the local inbox API](http://127.0.0.1:47871/api/attention). Check `stale`, `notes` and `checked` before interpreting `items`. The dedicated desktop API can contain private Codex links. The paired feed omits them. The inbox uses existing collector data and adds no GitHub polling.

When multiple runs on a single PR revision have the same high-confidence Actions budget or artifact quota diagnosis, the inbox groups them. Expand a workflow to see the original attempt and individual jobs. These records describe the limit at the time of failure. Verify the current account status before retrying.

## v0.11 · Linked agent activity

On the PC, open **Worktrees → Agent activity**. On the paired phone, choose **Worktrees → Agent map** and tap a linked branch for its event history. The mobile sheet updates even while open. If an older viewer is already running, open **STQueue Phone.cmd** on the PC and pair again to load this version.

Only explicitly linked Codex sessions on this PC provide events. STQueue checks for new records approximately every two seconds, checks working tree counts every eight seconds and refreshes the phone feed every five seconds while visible. GitHub PR and conflict scans run on their own slower schedule. Git counts include staged and untracked changes, with untracked directories counted as one entry. A recorded command can be a combined operation. Its category is a best-effort label. A nonzero exit can be an expected diagnostic result.

To opt in, add a JSON array to `.local/agent-links.json` in the install folder. Each entry needs `repo` (owner/name), `branch`, `pr` (number), `thread` (local Codex thread UUID) and `day` (the session folder date in YYYY-MM-DD). Use a linked Git worktree under the configured repo. Remove the entry to stop collection. Up to eight linked sessions are sampled. Keep this file private.

The collector reads only the selected local session file under the user's Codex sessions folder. It recognizes recorded turn and tool events and matches command directories to the worktree. The feed contains fixed summaries, timings, Git counts, abbreviated revisions, branch and PR identifiers. It excludes thread IDs, chat text, command lines, local paths and terminal output. It does not stream the model's private reasoning. Session formats can change. A quiet or unavailable source is not proof the agent stopped.

An optional `approval_seen` timestamp records a known pending approval observed in Codex. It is cleared from the timeline by subsequent activity. Codex remains the authoritative source of current approvals. The phone is read-only.

## v0.10 · Worktree tools and agent activity

Open **Worktrees** on the PC. The map links agent labels to open PRs and local branches. Select an agent to highlight its work, then a branch to inspect the reason for each connection. Follow **Trace connections** to see source evidence and older scans. Blue means shared paths, amber calls for review and red indicates a conflict. **Rescan** reads local Git state and GitHub again. It does not fetch Git branches.

- **New worktree** creates a local `codex/name` or `claude/name` branch at the cached default branch after checking that commit against GitHub. It uses `%USERPROFILE%\.codex\worktrees\name\repo`. If the base is stale, fetch origin and rescan. It never pushes.
- Expand a row to assign the checkout, record an intended change and list relative paths. Use **Check in**, **Edit or hand off** or **Release** as the work changes. A check-in older than 24 hours prompts a review. It never frees the checkout automatically. Other agents on this PC can read the latest assignment via the worktree API or preflight. Local assignments are advisory. Share intent in the repo workstream entry or PR for agents on another computer.
- An assigned label comes from this PC. A declared label comes from a PR or workstream. An inferred label uses the branch prefix. Times show GitHub updates, commit times and manual check-ins. STQueue does not watch agent processes or infer that someone is online.
- **Remove checkout** requires a clean linked checkout under the managed root, an exact merged PR head, no open PR on the branch and no local assignment. Locked, detached, untracked, ignored or edited work requires manual review. Verify the checkout is idle before confirming. Git uses ordinary worktree removal and retains both local and remote branches.
- A change needs a two-minute single-use preview and typed confirmation on the loopback dashboard. Local assignment data stays in the STQueue SQLite database. Keep sensitive data out of agent labels and task notes.

On a paired phone choose **Worktrees** and switch between **Checkouts**, **Agent map** and **Conflicts**. Tap a branch for details or a finding for the two revisions and next step. This read-only view includes current findings and excludes absolute checkout paths, raw patches, controls and the historical database. It shows up to 80 tasks and 60 findings per repository. Older sessions keep the viewer they started with. If there is a staged update, opening **STQueue Phone.cmd** installs it and starts a fresh pairing.

## v0.9.1 · Worktree inventory

Press **F3** then **T** on the PC or open [Worktrees](http://127.0.0.1:47871/worktrees). Expand a branch for its folder, tracking status, PR and commit links. **Needs attention** highlights edits, stale base checkouts, missing links, Git conflicts and blocked checks. A PR can merge cleanly in Git and still be blocked by required reviews. The lower list shows open PRs without a matching local checkout and links to their conflict traces.

Behind and branch-only counts compare each checkout with the locally cached `origin/HEAD` branch, falling back to `origin/main`. This is independent of PR review state and of the branch's own upstream. The inventory scan never fetches or changes a checkout. The review state is checked for up to 12 local branches per scan. A merged label requires the same repository, branch and head SHA. Inspect ignored files, active use and ownership before cleanup, particularly after a squash merge.

With a plan and `--own-branch`, the CLI JSON includes `branch_flags` for current work alongside `flags` for the proposal. The CLI gate itself keeps its proposal scope. The shared Python preflight checks both lists. No extra GitHub jobs are required.

## v0.9 · Conflict trace

On the PC, press **F3** then **V** or visit [Conflicts](http://127.0.0.1:47871/conflicts). Pick a connection, choose **Follow link** to move between the changes, or step with **← / →**. **First seen** returns to the earliest retained snapshot of that connection. Select a source, commit or PR to check the evidence. Removed functions lead to the diff. The **Function example** is fictional and separate from saved history.

The collector checks configured repositories at startup and about every five minutes. The desktop reuses those reports. In F3, **R** requests a fresh scan. Browser **Refresh** rereads saved history. Each repository retains its last 48 distinct snapshots in `%LOCALAPPDATA%\STQueue\conflicts-v1.sqlite3`. The snapshot includes private PR titles, branch names, source locations and explanations. Keep it private. Identical observations extend a snapshot's last check. Time of first observation is limited by scan frequency and retention. Missing findings can reflect a changed head, omitted evidence or a closed PR. Verify resolution independently.

The desktop collector exposes read-only `/api/conflicts`, `/api/conflicts/<id>` and `/api/worktrees/<owner>/<repo>` on its existing loopback address. The phone proxy does not expose the conflict history. The [agent guide](AGENT-PREFLIGHT.md) explains how to record source pairs reviewed by Claude or Codex. No external model service is configured by the collector.

## v0.8 · Worktrees, conflicting requirements and workflow controls

Press **F3** or click the flag count to compare the selected repository’s worktrees, open PRs and ownership notes. **R** refreshes, **X** copies the findings for an agent and **F3** closes the view. In the all-repositories view, choose a repository with **B**.

Red means two stated requirements disagree. Amber means a possible dependency break, migration collision, release mismatch or incomplete scan needs review. Blue means paths overlap. A clean report cannot guarantee compatible behavior. See [Agent preflight](AGENT-PREFLIGHT.md) for CLI examples, handoffs and coverage.

**Ctrl+K** or **F2** opens commands. Type to filter, use the arrows to move and press Enter to select. On a job or its details, available actions include retrying that job with dependents, retrying failed jobs, rerunning an attempt’s workflow or cancelling the entire active run. A selection stays pinned while the board refreshes.

For **Run workflow**, select an active workflow and enter a branch. STQueue loads its manual trigger and fields at the resolved commit. Use **Ctrl+U** to clear a field, **Ctrl+V** to paste a single line on Windows, and **← / →** to change choices. Enter a required `reviewed_sha` yourself only after reviewing the code. Never enter secrets. Inputs are visible on the review screen and go to GitHub.

Check the repository, branch, commit, attempt, inputs and scope. Confirm by typing **RUN**, **RETRY** or **CANCEL** within two minutes. Escape discards an unsubmitted review. STQueue uses the local GitHub CLI identity and rechecks the target before sending a single request. An accepted request can incur charges or start deployments. Branches can still move between the final check and GitHub accepting the request. After a timeout, check GitHub before trying again. The browser and phone have no workflow control endpoints.

## v0.7.2 · Failure highlights and storage breakdown

Failed jobs, failed steps, offline runners and collector errors use a red accent. A long wait or overdue runtime stays amber. The local [Artifacts page](http://127.0.0.1:47871/artifacts) has a **GitHub storage by package** section. Expand it to see each category's size, share and scheduled expiry over seven days, using the selected repository scope and the last inventory. It is independent of the file search and cleanup selection. The forecast excludes new uploads and changes to retention.

## v0.7.1 · Run details

Double-click a job or completed run to inspect its workflow attempt, branch, PR, commit, runner timings and steps. On the desktop and in the terminal, **I** opens the selected job's run, **↑/↓** scroll, **G** opens that attempt on GitHub and **Esc** returns. In the local browser, use **Enter** on a focused row. Artifact rows also open their run and show its files. When a package has no recorded attempt, the panel labels the latest attempt.

The panel is a snapshot. Reopen it to update. STQueue uses the live board first and can request missing details from GitHub on demand. Skipped jobs are omitted, as on the board. Inspecting a row does not change artifact selections or start a workflow.

## v0.7 · Main build archives

Open [Artifacts](http://127.0.0.1:47871/artifacts) on the PC. **Cache** contains temporary runner copies. **Archive** contains complete Linux and Windows pairs in `%LOCALAPPDATA%\STQueue\archives\<repository ID>\main\<run ID>`. These files are outside the runners' seven-day cleanup folders. Neither archived copies nor their GitHub originals are eligible for the PR deletion command.

1. Pick one repository and a minimum age. **Review main builds** screens up to 100 recent unarchived pairs against GitHub. Only first-attempt, successful pushes to main from `.github/workflows/sm-host-release.yml` qualify. Both platform builds must pass and publication must be skipped. Tags, release commits, dispatches, ambiguous jobs and unrecognized packages stay protected. Empty or incomplete inventory cannot authorize a copy.
2. Select pairs and choose **Copy and verify** within ten minutes. STQueue checks the selected runs again and downloads the original GitHub ZIPs. It verifies the declared size, GitHub SHA-256, ZIP members, CRCs and the enclosed package checksum. Only after both files pass does their directory become visible. The worker reopens every copy for a second pass. Existing verified pairs are reused. Damaged pairs are never overwritten.
3. Click **Verify on disk** to hash the archive again. Inventory scans check file identity, size and timestamps between deep checks. The archive is a debugging copy on one disk. Keep independent backups of anything irreplaceable. Never sign or ship from these folders. Verification establishes integrity against the supplied manifests, not build provenance beyond GitHub's metadata.

The aggregate API, desktop and phone separate archive files from GitHub storage. The forecast assumes no new uploads. Duplicate counts compare whole GitHub ZIP digests and local inner package digests separately. Estimated savings for eligible PR cleanup use the remaining time until expiry at $0.25 per decimal GB per 30 days before allowances. The archive never removes a GitHub file.

The default cap is 50 GiB per repository. Each batch reserves 20 GiB of free disk space. Customize `%LOCALAPPDATA%\STQueue\archives\<repository ID>\policy.json` with `{"min_days":7,"max_gib":50}`. Allowed minimum ages are 7, 14, 30 and 60 days. The cap accepts 1–500 GiB. The worker stops before a batch would exceed its limit. It never evicts copies.

Agents can use `stq archive --json` or `artifacts.storage` on the status API. For a pinned selection, save the desired pairs of GitHub item objects from `/api/artifacts` as a JSON array. Keep it outside the archive on a trusted disk. The CLI accepts 1–100 complete pairs.

```powershell
.\stq.exe archive plan --selection selected-pairs.json
.\stq.exe archive copy --selection selected-pairs.json
.\stq.exe archive verify --selection selected-pairs.json
.\stq.exe archive verify --repo OWNER/REPOSITORY --id 12345
```

The selection check compares every file with the original pins, including after GitHub expiry. The repository check covers the pairs present on disk. The desktop collector picks up CLI copies at the next local scan. Python 3.12 and the signed-in GitHub CLI are required for online checks. The archive worker uses only GitHub GET requests. Run `python -B src/artifacts/test_archive.py` for isolated tests.

## v0.6 · Local runtime and cost

The runner and health screens show the **99% local runtime** target over the last seven days. Open [Details](http://127.0.0.1:47871/#details) and expand **Details** under usage, or tap **Local runtime** under **Home → Details** on the phone. Choose 24 hours, seven days or month to date (UTC). The repository selector also applies to usage.

Run `stq.exe usage` for a quick report or `stq.exe usage --json` for agents. The same data is in `usage` on `/api/summary` and `/api/status`. The first scope combines all repositories. Subsequent scopes are per repo. Each has `day`, `week` and `month` results. Inspect `local_pct`, `local_job_pct`, `on_target`, `compute_usd`, `top_hosted`, `unpriced_jobs` and `missing_attempts` together. The timestamp `as_of` is the local calculation time. Check `current.stale` and `github_at` on the summary before relying on the numbers.

- **Sample coverage** uses the existing local audit without additional GitHub requests. Each recorded job ID counts once in the window containing its completion. Retries with new IDs count separately. The local share divides self-hosted job seconds by all assigned job seconds, including unknown runners. Concurrent jobs contribute their own durations. The goal uses the unrounded percentage. Unassigned, budget-blocked and skipped jobs contribute no runtime. Attempts without job records, incomplete history and zero-duration jobs can limit the estimate. A dash means the value is unavailable.
- **Compute estimate** uses [GitHub's standard runner prices](https://docs.github.com/en/billing/reference/actions-runner-pricing), in USD before allowances. Each hosted job rounds up to whole minutes. Standard public jobs and [Dependabot updates](https://docs.github.com/en/code-security/concepts/supply-chain-security/dependabot-on-actions) are free. Ordinary CI triggered by Dependabot PRs follows normal rates. Unknown visibility assumes private pricing. Unknown runners and unsupported images are marked unpriced. The details link opens the highest estimated hosted job, or the longest free one.
- **GitHub artifact estimate** prices the current inventory at $0.25 per decimal GB for one month. Local files contribute zero. The estimate is unavailable during the initial scan or if the inventory is stale or incomplete. [GitHub billing](https://docs.github.com/en/billing/concepts/product-billing/github-actions) accrues storage hourly. STQueue cannot see your plan allowances, previously accrued charges, cache, Packages or account balance. Keep the storage projection separate from compute for the selected window.

## v0.5 · Artifacts

Press **8** for storage totals by runner and package. Use **Enter** or **W** on that tab to open [Artifacts](http://127.0.0.1:47871/artifacts) on the PC. The paired phone shows counts and sizes under **Artifacts** and has no deletion endpoint.

Both PR and unsigned `main` packages count toward local space. STQueue protects `main` packages from manual cleanup regardless of age.

1. Click a row or its checkbox to see the selected count and total size. Space toggles a focused row. The header checkbox selects the page, up to 100 files across pages. Recent, protected and inventory-only files can all be selected for inspection. Double-click a linked row or press Enter to inspect its run.
2. For cleanup, choose one managed repository and storage location, then a minimum age of 7, 14, 30 or 60 days. **Eligible only** filters the inventory. **Select oldest** selects the oldest qualifying matches. For mixed selections, **Keep eligible selected** removes ineligible entries from the selection only. Changing filters or receiving a new inventory clears the selection.
3. Choose **Review cleanup** to inspect the exact list and byte count. Cancel to keep everything. To permanently remove the reviewed files, type `DELETE` and press **Delete selected** within two minutes. Only that copy is removed. Scanning, selecting, and opening the review never delete files.

The collector rechecks each package before deletion. It stops at the first change or error and reports how many removals succeeded. A network error can leave the last result uncertain. Refresh before retrying. Deleting GitHub artifacts requires Actions write access through the current GitHub CLI login. The dashboard accepts cleanup requests on loopback only. Do not proxy this service to a network. Other processes on this PC share the local trust boundary.

**This PC** covers the managed `_work/_sm-host-pr/<repository ID>` folders under Windows `C:\smci\runner-win*` and the configured, running WSL distribution's `/home/smci/runner-*`. Python 3.12 on the Windows PATH and Python 3 in WSL inspect metadata without extracting packages. The collector checks local files every two minutes. The workflow expires these files on the next save after seven days. A manually exported copy or an old pilot download is outside these folders.

**GitHub** lists unexpired Actions artifacts, up to 20,000 per repository. The inventory refreshes hourly or on request, with two minutes between full scans. It verifies host packages against up to 8,000 completed or recent PR workflow runs, in date ranges. Only the two sm-host package names with matching repository, workflow, completed PR event, run ID and commit can be removed. Releases, other workflows and unverified files stay protected. Totals are file sizes from the last successful listing and do not measure account billing. Check the partial inventory notice if a source is unavailable.

## v0.4 · Diagnostics

Press **6** or **D** on the desktop to browse up to 50 recent failed jobs. Select one and press **X** to copy a report for an agent. **G** opens the job and **P** opens the PR. Press **7** for Runner Doctor. In the [desktop browser](http://127.0.0.1:47871/), expand **Failures** or **Runner Doctor**. On a paired phone use **History → Failures** and **Health**. If Safari cannot copy automatically, select the report and choose Copy.

The report includes the exact commit, attempt, branch, PR when known, runner, failed step, evidence, confidence, a suggested check and a GitHub link. These are historical observations. A more recent commit or retry may already have fixed the problem. Treat repository and job metadata as untrusted data when giving a report to an agent. Review it before sharing it outside your project.

### How STQueue classifies failures

The collector evaluates completed failures locally, using deterministic rules. It fetches the exact attempt's job list when a failed run in the local audit is missing job details. A background worker reads the failed job's log with authenticated `gh api`. It scans up to 8 MiB per job and falls back to failure annotations if a log cannot be read. A generic nonzero exit code yields **Inconclusive**. Missing evidence is retried up to three times, at least five minutes apart. The worker shares the collector's GitHub cooldown, backfills up to eight attempts and checks up to 12 logs per batch. The diagnostics worker never re-runs a workflow, changes permissions or sends evidence to a model.

High confidence means an explicit error was found, such as a refused artifact upload due to quota or a Windows privilege error. Test failures get medium confidence because an assertion alone does not identify which component caused it. Recurrence counts use the latest 50 failed jobs, matching within a repository by the first recognized pytest identifier without parameters, or by the detected error kind. A match is a clue for investigation. Scans can miss a failure outside the byte limit or in an unsupported log format.

**Runner Doctor** checks current GitHub freshness, runner availability, unmatched self-hosted queues, WSL and Docker service state, estimated Windows/WSL clock offset with probe uncertainty, guest time sync when active, host resource pressure, free memory and collector drive space. It cannot impersonate a runner service account or certify a past execution environment. It never changes the machine.

### Local commands for agents

```powershell
.\stq.exe doctor
.\stq.exe diagnose --pr 1074
.\stq.exe diagnose --run 1234567890 --json
.\stq.exe history --failed --limit 100
.\stq.exe history --pr 1090 --json
```

`doctor` and `diagnose` read [the collector's diagnostics](http://127.0.0.1:47871/api/diagnostics). Both accept `--json`. Filter recent failures by `--repo owner/repo`, `--pr N`, `--run ID` or `--job ID`. The `--json` status snapshot also includes `diagnostics`. Use `history` to search older job records without a running collector, with the same repository list or `--config` used at collection time. History accepts `--pr`, `--run`, `--failed`, `--limit` (1 to 1000, default 50) and `--json`.

The collector uses a separate SQLite file per repository list in `%LOCALAPPDATA%\STQueue`. It retains up to 20,000 completed jobs and 5,000 attempts, pruning records older than 90 days on ingestion. Coverage is limited to sampled jobs plus backfilled failures. If the file cannot be opened, the viewer reports session-only history. Stored data includes private CI metadata, test identifiers and structured findings. Raw logs, stack traces, assertion values and pytest parameters are excluded. The paired viewer receives summary data for the configured repositories. The database and diagnostics API remain on the PC.

## Desktop, terminal and browser

- Open **STQueue.exe** for the Windows desktop window with the custom taskbar icon. It renders the same view as the terminal. Use **Ctrl + plus**, **Ctrl + minus**, or **Ctrl + 0** to zoom or reset. **F1** opens help.
- Open **stq.exe** for the Windows Terminal version. The terminal application supplies its own window icon.
- Press **W** in either view for [the browser dashboard](http://127.0.0.1:47871/). Click a job or PR to open GitHub. **Completed** switches between workflow runs, jobs and failed jobs. **Load history** shows average and peak host load grouped by Linux and Windows concurrency. Hover over a chart for a reading. Gaps mean no sample was recorded.
- On a wide display, job names and branches get extra room. The live progress meter is capped at 22 cells. At 33 rows or taller the runners view includes the last three completed workflows.

The first window hosts the dashboard unless you started a background collector. Other windows with the same repository configuration attach to the collector. **Q** closes the current window. Closing a window that hosts the collector also stops data collection. When attached to an existing collector, **R** refreshes the local copy.

## Review on an iPhone

The optional mobile viewer reads the existing collector. The collector, desktop dashboard, agent API and pairing code stay on the PC's loopback interface. The viewer does not need GitHub credentials or a second GitHub poller.

1. Connect your iPhone and PC to the same **trusted private Wi-Fi**. The Windows launcher expects the Wi-Fi adapter name `Wi-Fi` and a private IPv4 /24 network.
2. On the PC, double-click **STQueue Phone.cmd**. Windows may ask for administrator approval to allow inbound TCP 47873 on this Wi-Fi interface for the viewer executable and current subnet. The launcher requests the active policy store only. The collector and viewer run as the signed-in user.
3. On the PC, open [Pair iPhone](http://127.0.0.1:47872/connect). Use the iPhone Camera to scan the QR code, then open it in Safari. The [PC preview](http://127.0.0.1:47872/) also works in a browser on this computer.
4. Choose Queue, PRs, History, Health, Artifacts or Worktrees. Tap a check for branch, step, timing and GitHub links. The PR screen groups sampled checks. GitHub remains authoritative for merge readiness.

For access away from home, use [STQueue Remote](#v031--connect-an-iphone-away-from-home). Keep the QR code private. It grants access to anyone with the code on your Wi-Fi for the current 12-hour session. There is no public tunnel. For early revocation, stop the `stq-mobile.exe` process for this session. Reopen the launcher for a new code after expiry, a network change or a restart. If Safari opens a new tab without the pairing key, scan again. A home screen launch may need a fresh scan too.

To review enrolled file actions, select **Pair for file approvals** in the local Connect page and scan the new code on trusted private Wi-Fi. This second QR grants one-time file decisions for up to one hour. It expires when the viewer ends. **Revoke approval access** prevents further decisions. Reloading the phone tab removes its decision key. See [the agent guide](AGENT-PREFLIGHT.md#connect-another-computer-and-pause-file-actions) for coverage and limitations.

The mobile service binds only the selected LAN address and accepts peers in the same /24. Its short-lived pairing code includes a random access token and separate 256-bit decryption key in the URL fragment. The browser keeps the key in the tab session, strips the fragment from the address bar, and decrypts the snapshot locally. No QR secret is printed to the console. Only the independent access token is sent with feed requests. Private CI data is inside a NaCl secretbox. The initial app page and browser code travel over **HTTP**. This protects the data from passive inspection but cannot protect against active tampering with the web page on an untrusted network. Do not port-forward or publicly publish this preview.

For local development, running `stq-mobile.exe` without arguments serves only the PC preview on 127.0.0.1 port 47872. `stq-mobile.exe --wifi PRIVATE_IPV4` also starts the paired LAN viewer on port 47873. This does not configure a Windows firewall rule on its own. For an installed build, keep the mobile binary and both phone launcher files beside the other STQueue executables. The browser library is the unmodified public-domain `tweetnacl@1.0.3` file `nacl-fast.min.js` from npm. Its license is in `src/mobile/vendor`.

## Background operation and agents

To keep the dashboard available after closing the desktop window, start the collector before opening a viewer. Run these commands from the installation directory. Only one collector can own the local port.

```powershell
$collector = Start-Process -FilePath .\stq.exe -ArgumentList '--serve' -WindowStyle Hidden -PassThru
.\stq.exe --summary
.\stq.exe --json
```

The collector runs for the Windows session. It does not install a system service or startup task. To stop a collector you launched this way, use `Stop-Process -InputObject $collector` in the same PowerShell session. To find an existing collector, check the owner of the listener on 127.0.0.1 port 47871 and verify its path and command line.

| GET endpoint | Contents |
| --- | --- |
| [/api/summary](http://127.0.0.1:47871/api/summary) | Small status for agents, same as `stq.exe --summary`. Includes current host counters, GitHub timestamp, stale flag, advice and per-pool headroom |
| [/api/status](http://127.0.0.1:47871/api/status) | Same as `--json`. Includes runners, job and PR links, up to 40 waiting jobs, 50 recent jobs, 50 completed workflow attempts and five minutes of samples |
| [/api/audit](http://127.0.0.1:47871/api/audit) | Local minute history and up to 150 recently observed workflow attempts |

```powershell
$s = Invoke-RestMethod http://127.0.0.1:47871/api/summary
$s.capacity
$s.capacity.windows
(Invoke-RestMethod http://127.0.0.1:47871/api/status).jobs |
    Where-Object status -eq 'failure' | Select-Object job, pr, step, url
```

The listener accepts local reads only. Any process on this computer can read these endpoints, including private CI metadata. No GitHub credentials or job log bodies are included. Run the query on the runner PC. A separate PC has its own loopback address.

**Capacity is advisory.** Check `current.stale`, the age of `current.time` and `github_at`, plus the required pool and labels before scheduling. Counts represent the configured repositories. All matching waiting jobs are conservatively subtracted from idle slots. Counted runner IDs are deduplicated within a pool. Earlier or unrelated jobs may claim a slot before you do.

- **Check** means stale or incomplete data, or an initial sampling period of about 20 seconds.
- **Busy** means all observed slots are busy or claimed by matching waiting jobs.
- **Hold** indicates less than 20 GiB free on the current drive, less than 3 GiB free RAM, CPU or disk activity at least 95% now, or an average of at least 85% over the last minute.
- **Watch** indicates an average of at least 70% CPU or disk activity, or less than 6 GiB available RAM.
- **Ready** suggests considering one additional job on a matching idle runner. It cannot predict job cost. STQueue never queues work or changes concurrency.

Disk activity is 100 minus the Windows PhysicalDisk total idle percentage. Read and write rates use MiB/s. These are host-level load counters. They do not diagnose SSD wear. Workflow duration is from the attempt start to GitHub's last update. Minute records contain host averages and peaks with the runner counts at the end of the sample. Use sustained observations to evaluate parallelism. The chart covers up to 24 hours while the collector is running. The local cache is stored under `%LOCALAPPDATA%\STQueue` per repository list, including workflow names, refs, commit IDs, PR numbers and links. It is bounded to 1,440 minute observations and 150 workflow attempts.

## Run

Use Windows Terminal and an authenticated `gh` installation with access to workflow runs, jobs, and the repository runner list. Check the signed-in account with `gh auth status`. No tokens belong in STQueue's settings.

```powershell
.\stq.exe
.\stq.exe --once
.\stq.exe --repo your-team/your-app --repo your-team/your-library
```

Use **142 × 34** for eight runners with a second line per job. The minimum is 64 × 17. At 106 columns the branch gets its own column. Shorter terminals keep the selected job's details at the bottom.

### Repositories

Use **+ Repo** for additions. For a fresh install, start with [stq.example.json](stq.example.json) or save `{"repos":[]}` as `stq.json` beside the executable and add the first repository from Daily brief. Restart after manual edits. An empty `wsl` string disables the WSL and Docker checks. The configured WSL distribution is checked only if Windows lists it as running.

`--config path\to\settings.json` chooses another settings file. Repeated `--repo` arguments override the repository list for one session. `--once` prints a snapshot and active job URLs to standard output and exits. Treat this output as private if your repositories are private.

## Controls

| Key | Action |
| --- | --- |
| 1 | View self-hosted runners, current jobs and last known results |
| 2 | See waiting jobs, oldest first |
| 3 / F | Inspect recent history or toggle failures only |
| 4 | Check runner availability, labels, host CPU, memory, disk, WSL, Docker and sync notices |
| 5 | See running jobs outside the repository runner list |
| 6 / D | Inspect recent failure evidence and recommendations |
| X | Copy the selected diagnostic report for an agent |
| 7 | Check current host and runner conditions with Runner Doctor |
| 8 | Compare local and GitHub artifact storage. Enter opens the local cleanup view. |
| Tab / Shift+Tab | Switch views |
| B | Cycle through repositories and the combined view |
| + | Open the local GitHub repository picker |
| ↑ / ↓, J / K | Move the selection |
| PgUp / PgDn, Home / End | Move a page or jump to either end |
| G / Enter | Open the selected job on GitHub |
| P | Open the associated pull request, when present |
| C / Y | Copy the full commit SHA or the job URL |
| R / ? / Q | Request a refresh, show help, or quit |

Click a row to select it. Click a PR number or the arrow on the right to open GitHub. On an idle runner, links refer to the last sampled job. The selected job shows the workflow, event, run title, source and target branches, commit, current or failed step, job and run IDs, queue time and timing sample when available. The PR and base branch come from the first pull request GitHub associates with the run. Pushes and some other events have no associated PR.

## Reading progress

- **~** marks estimates. Elapsed time is compared with the median runtime of up to 15 recent successful jobs matching the repository, workflow, job name and labels. The detail pane shows the sample size. Small samples can be noisy.
- **late** and **+mm:ss** show time beyond the median. An overrun alone does not mean failure.
- **x/y** counts completed steps when no timing baseline is available. Steps may have very different durations.
- **WAIT** starts when GitHub creates a job. A queued job can already have a start timestamp. STQueue waits for a running status before starting the execution timer. Waiting can include dependency and approval delays.
- The banner highlights offline runners, waits of five minutes or more, and recent failures. Use **F** for failed steps and **G** for full GitHub logs.

## Refresh and limits

The clock and Windows metrics update once per second. WSL and Docker checks run once per minute. GitHub polling adapts to request volume, starting at 12 seconds during activity and 60 seconds when idle. The app slows down near the API rate limit. A stale banner indicates an incomplete or delayed snapshot.

Live job history is sampled and supplemented with SQLite records. Completed workflow summaries are cached locally. STQueue checks the latest 100 runs per repository plus up to 100 running and 100 queued runs. It warms recent job history over several polls. At high load it rotates through 45 active workflows per poll. It lists up to 100 runners per repository and up to 1,000 jobs per run attempt. A runner shared across repositories may appear under each repository. CPU and memory are for the computer running STQueue. Runner availability comes from GitHub.

## Build from source

Use current stable Rust with the Windows MSVC build tools and Windows SDK resource compiler. The build generates a multi-size icon and embeds it into both executables. Set the RC environment variable if rc.exe is outside the normal SDK location. Limit Cargo to two build jobs on a busy runner host.

```powershell
cargo fmt --check
cargo test --release --locked -j 2
cargo clippy --release --locked --all-targets -j 2 -- -D warnings
cargo build --release --locked -j 2
.\target\release\stq.exe --config .\stq.json
```

Run `python -B src/artifacts/test_local.py` for disposable cleanup fixtures. The optional `cargo test --release --locked --lib live_inventory -- --ignored --nocapture` scans the first configured repository and previews up to ten candidates without deleting them. Agents can read [artifact totals and scan status](http://127.0.0.1:47871/api/artifacts/state) and [the current file list](http://127.0.0.1:47871/api/artifacts).

For an optional read-only replay of the last eight failed workflow attempts, start the collector and run `cargo test --release --locked --lib replay_recent_failures -- --ignored --nocapture`. This requires a signed-in GitHub CLI with log access and at least one failed attempt in the local audit. Test output includes private test names.

To upgrade, close the viewers with **Q** and stop the collector and optional phone viewer before copying `target\release\stq.exe`, `target\release\STQueue.exe` and `target\release\stq-mobile.exe` next to your settings. The local settings, compiled binaries and build outputs are ignored by Git.
