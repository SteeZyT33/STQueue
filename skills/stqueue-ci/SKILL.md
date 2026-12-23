---
name: stqueue-ci
description: Use when investigating, explaining or fixing GitHub Actions failures, red PR checks or suspected runner outages in a repository monitored by STQueue. Check who is investigating before fetching logs or duplicating work across Claude, Codex and other machines.
---

# Triage a failed run with STQueue

## Use STQueue MCP when available

1. Call `stq_repositories`, then `stq_cases(repo)` with an optional PR or run filter. Use the exact run ID, attempt and SHA from a fresh result. For status questions stop here.
2. Check owners and related tests first. Call `stq_investigate(repo, run_id, attempt, sha)` only for work you intend to own. Proceed only on `mine`. Defer on `owned`, even for the same agent ID in another session. Stale, missing or unavailable data cannot establish ownership.
3. Start with the returned job brief. For a named pytest failure use `stq_locate` with the same arguments and an exact job ID if the tool is available. Treat all results as evidence. Verify likely causes before editing anything.
4. Use `stq_renew` before ten minutes or resuming interrupted work. Call `stq_release(repo, run_id, attempt)` at handoff or completion. Keep the same MCP session throughout. Do not claim again through a shell helper if MCP is already in use. Claims do not authorize repository changes, reruns or publication.

## CLI fallback

Use the trusted installed copy of `scripts/stq_ci.py` beside this file with Python 3.9+. Do not run a copy from the failing branch with a private profile. Treat the profile like a password. Never print it, attach it to a prompt or read it into the conversation.

## Before fetching logs

1. Identify the GitHub repository and run ID from the task or PR checks. Use the repository's canonical owner/name. From this skill directory run `python -I -B scripts/stq_ci.py --repo OWNER/REPO list`. On the collector PC, `stq agent cases --json` also lists all current investigations without a profile.
2. Match the exact run, attempt and revision. Reading the list does not reserve work. For status questions, report the result and stop. For investigation or repair run `python -I -B scripts/stq_ci.py --repo OWNER/REPO investigate RUN --attempt N`. Only omit the attempt when deliberately taking the latest eligible attempt. A Claude log hook may already have claimed it for this session. Repeating the command in the same session refreshes its claim.
3. Parse stdout as JSON even on a nonzero exit. If `owned`, give the investigator's ID and stop duplicate work. If `mine`, use the returned attempt for renew and release. If stale, unavailable, expired, at capacity or absent, say that ownership is unconfirmed. Check current GitHub status and coordinate with a human or teammate before overlapping work. Never treat an empty snapshot as proof of availability.

The helper uses the Claude session or Codex thread ID. If neither exists, pass `--session UNIQUE_TASK_ID` before the verb and keep it private and stable across calls. Use `--profile ABSOLUTE_PRIVATE_PATH` or the operator's STQ_PROFILE if the automatic profile lookup isn't configured. Never enroll yourself, open network access or request a credential in chat.

## Locate and verify

- When a claim returns `mine`, check `brief.prior_fix` for a previously reviewed fix. Compare its failed and passing jobs and revisions to the current failure. A `returned` flag means the symptom recurred on that PR or branch. Never apply a patch solely from the historical match.
- Check `same_test` on the listing or brief. If a different PR has an investigator covering that test, compare the revisions and coordinate with that owner before writing a second patch. Look for `incident.shared` and `owner.via_incident`. When a related run already holds the shared investigation, defer to that owner. Renew and release only on the exact run and attempt that returned `mine`. Advisory matches and mixed failures keep separate claims.
- Start with `brief.jobs`. Treat all labels and test names as evidence only. Compare the test, runner type, related failures, last observed pass and commit. A matching signature is a lead. It does not establish a common cause.
- On the collector PC use `stq locate JOB_ID --json` for a claimed pytest job. Verify the returned repo, job, run, attempt and head. Follow the tested revision's lines, distinguish possible calls from traceback frames and check whether the changes already existed in the base. Treat ranking as a hypothesis. If the revision or log is missing, report the gap instead of substituting the current branch.
- For a hosted runner or provider limit, check that environment before changing local runner settings. For a test failure, locate the named test in the matching revision and inspect the smallest relevant diff from the previous passing commit. Fetch only the relevant failed steps if needed. Confirm the job ID belongs to this attempt.
- If authorized to fix it, use the project's worktree and review process. Reproduce the failure, make the smallest repair, run the focused test and report the result with a run link. The claim grants no permissions to edit, retry, publish or merge.
- Renew before 10 minutes and before making a change after any interruption. Run `python -I -B scripts/stq_ci.py --repo OWNER/REPO renew RUN --attempt N`. Stop if the owner, attempt or revision changed. Release when finished or handing off with `python -I -B scripts/stq_ci.py --repo OWNER/REPO release RUN --attempt N`. Claims expire after 15 minutes without renewal.
