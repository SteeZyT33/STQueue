# Security

## Report a vulnerability privately

Use [GitHub private vulnerability reporting](https://github.com/SteeZyT33/STQueue/security/advisories/new). Include the STQueue version or commit, affected component, expected behavior and a minimal example using synthetic data. Omit credentials, signing keys, enrollment profiles, pairing URLs, local paths and private repository details. Keep sensitive reports out of issues and pull requests.

The current development branch is the security maintenance target. Older builds may lack fixes.

## Operating boundaries

- Run the collector only on a trusted Windows account and host. Local processes can reach loopback services. Leave dashboard, pairing and agent endpoints off the public internet.
- Keep access to GitHub, service accounts, package managers and local storage limited to what you need. Review host-wide operations and their target every time.
- Automatic PR reports require per-repository opt-in on the collector. They use the signed-in GitHub CLI identity for private, same-repository PRs. Protect the local account and `%LOCALAPPDATA%\STQueue\pr-reports.sqlite3`, which contains settings, comment bodies and delivery receipts. Published reports can include test identifiers and source links. They exclude raw logs, model answers and mentions. Review repository automations listening for issue comments before enabling.
- A viewer pairing can read AI prompts, evidence and answers. A separate Pi pairing permits one-time summary reads for an exact job after confirmation. File decisions have a different key. Revoke each approval type on Connect. Stop the viewer to revoke all paired access. The page loads over HTTP, so use a network and devices you trust.
- Tailscale access is optional. Only publish the dedicated viewer through private Serve. It trusts the PC's loopback interface and Serve identity headers, checks the selected iOS device and permits that device to enable one-hour Pi reviews. Other local processes are trusted. Use Stop STQueue Remote to withdraw access and remove a lost phone from your tailnet. HTTPS issuance may put the PC's full DNS name in a public certificate ledger.
- Pair phones only on trusted networks. Treat pairing URLs and agent profiles as credentials. Revoke access when a device is lost or changes hands.
- An agent report describes what the integration observed. Preflight decisions cover only participating tools and do not sandbox other processes.
- Avoid self-hosted runners for untrusted pull requests. This repository runs checks on GitHub-hosted Windows machines with a read-only token. All external contributor workflows require approval. Only a manual owner run on main can enter the draft release job. Review changes to the automation directory, CODEOWNERS, local service helper, package sources and updater with particular care.

If you suspect compromise, stop using the affected integration, revoke exposed credentials from a trusted device, and preserve a private record of relevant activity.
