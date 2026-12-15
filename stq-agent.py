#!/usr/bin/env python3
"""STQueue reporter. Python 3.9+. Connect directly on the PC or forward only 47874."""
import argparse
import http.client
import json
import os
import stat
import sys
import time
from pathlib import Path


def marker(name):
    n = name.lower()
    if n == ".env" or (n.startswith(".env.") and not n.endswith((".sample", ".example", ".template"))):
        return "Environment file"
    if n.endswith((".pfx", ".p12", ".key", ".pem")) or n in ("id_dsa", "id_rsa", "id_ed25519", "id_ecdsa"):
        return "Key material"
    if n in (".npmrc", ".pypirc", ".git-credentials", ".netrc", "secrets.json", "credentials.json",
             "secrets.yaml", "secrets.yml", "service-account.json"):
        return "Credential configuration"
    if n.startswith("agent-") and n.endswith(".json"):
        return "Agent profile"
    return None


def linked(meta):
    return stat.S_ISLNK(meta.st_mode) or bool(getattr(meta, "st_file_attributes", 0) & 0x400)


def scan(folder):
    """Inspect file names on this reporter only. Never send names, paths or contents."""
    root = Path(os.path.abspath(folder))
    found = set()
    partial, scanned = False, False
    end = time.monotonic() + 1
    count = 0
    try:
        if any(linked(p.lstat()) for p in [*reversed(root.parents), root]):
            return found, False, True
    except OSError:
        return found, False, True
    todo = [(root, 0)]
    while todo:
        path, depth = todo.pop(0)
        try:
            if linked(path.lstat()):
                partial = True
                continue
            with os.scandir(path) as files:
                scanned = True
                for entry in files:
                    count += 1
                    if count > 3000 or time.monotonic() > end:
                        return found, scanned, True
                    if linked(entry.stat(follow_symlinks=False)):
                        partial = True
                    elif entry.is_dir(follow_symlinks=False):
                        if depth >= 4 or entry.name in (".git", "node_modules", "target", "vendor", ".venv"):
                            partial = True
                        else:
                            todo.append((Path(entry.path), depth + 1))
                    elif entry.is_file(follow_symlinks=False):
                        category = marker(entry.name)
                        if category:
                            found.add(category)
        except OSError:
            partial = True
    return found, scanned, partial


def send(profile, op, revision=None, report=None):
    packet = dict(schema=1, agent=profile["agent"], op=op, revision=revision, report=report)
    conn = http.client.HTTPConnection("127.0.0.1", 47874, timeout=6)
    try:
        conn.request("POST", "/v1/report", json.dumps(packet, ensure_ascii=False).encode(),
                     {"Content-Type": "application/json", "Authorization": "Bearer " + profile["token"]})
        response = conn.getresponse()
        data = response.read(2048)
        if response.status != 200:
            raise SystemExit({400: "Invalid fields or report size.", 403: "Check enrollment and repository.",
                              409: "Expired or replaced report. Send a new report."}.get(response.status, "Receiver busy."))
        result = json.loads(data)
        if result["schema"] != 1 or type(result["revision"]) is not int:
            raise ValueError()
        return result["revision"]
    finally:
        conn.close()


def guarded_target(root, event):
    """Only inspect structured single-file inputs. Never forward the file body or patch."""
    if event.get("hook_event_name") != "PreToolUse" or not root.is_absolute():
        raise ValueError()
    tool = event["tool_name"]
    data = event["tool_input"]
    if tool == "apply_patch":
        lines = data["command"].splitlines()
        if not lines or lines[0] != "*** Begin Patch" or lines[-1] != "*** End Patch":
            raise ValueError()
        headers = [x for x in lines[1:-1] if x.lstrip().startswith("***")]
        if len(headers) != 1:
            raise ValueError()
        header = headers[0]
        if header.startswith("*** Update File: "):
            op, raw = "edit", header[len("*** Update File: "):]
        elif header.startswith("*** Add File: "):
            op, raw = "write", header[len("*** Add File: "):]
        else:
            raise ValueError()
    else:
        op = {"Read": "read", "Edit": "edit", "Write": "write"}[tool]
        raw = data["file_path"]
    if not isinstance(raw, str) or not raw or raw != raw.strip() or "\\" in raw and os.name != "nt":
        raise ValueError()
    path = Path(raw)
    cwd = Path(event["cwd"])
    if not cwd.is_absolute() or raw.startswith(("//", "\\\\")) or (path.anchor and not path.is_absolute()):
        raise ValueError()
    if any(".." in p.parts for p in (root, cwd, path)):
        raise ValueError()
    cwd.relative_to(root)
    target = path if path.is_absolute() else cwd / path
    relative = target.relative_to(root)
    name = relative.as_posix()
    if not relative.parts or len(name) > 100 or not name.isascii() or not all(c.isalnum() or c in "._-+/" for c in name):
        raise ValueError()
    for part in relative.parts:
        if (part.startswith(".") or part.endswith(".") or marker(part) or
                part.lower() in ("credentials", "hosts.yml", "stq-agent.py", "credential.json") or
                part.lower().endswith(".kdbx")):
            raise ValueError()
    for directory in [*reversed(root.parents), root, *reversed(target.parents), target]:
        try:
            meta = directory.lstat()
        except FileNotFoundError:
            if op == "write" and directory != root:
                continue
            raise
        if linked(meta) or (directory == target and (not stat.S_ISREG(meta.st_mode) or meta.st_nlink != 1)):
            raise ValueError()
    if not root.is_dir() or not cwd.is_dir() or cwd.resolve(strict=True) != cwd:
        raise ValueError()
    target.resolve(strict=False).relative_to(root.resolve(strict=True))
    return op, name


def check_action(profile, caller, action=None, target=None):
    packet = dict(schema=1, agent=profile["agent"], caller=caller, op="check" if action else "poll")
    if action:
        packet.update(action=action, target=target)
    conn = http.client.HTTPConnection("127.0.0.1", 47874, timeout=4)
    try:
        conn.request("POST", "/v1/report", json.dumps(packet).encode(),
                     {"Content-Type": "application/json", "Authorization": "Bearer " + profile["token"]})
        response = conn.getresponse()
        if response.status != 200:
            return "deny"
        result = json.loads(response.read(1024))
        return result["decision"] if result.get("schema") == 1 else "deny"
    finally:
        conn.close()


def guard(profile, workspace, event):
    action, target = guarded_target(workspace, event)
    caller = os.urandom(16).hex()
    end = time.monotonic() + 90
    decision = check_action(profile, caller, action, target)
    if decision == "within":
        return guarded_target(workspace, event) == (action, target)
    if decision != "wait":
        return False
    while time.monotonic() < end:
        time.sleep(2)
        state = check_action(profile, caller)
        if state != "wait":
            return state == "once" and time.monotonic() < end and guarded_target(workspace, event) == (action, target)
    return False


def pretool(args):
    allowed = False
    try:
        profile = json.loads(args.profile.read_text(encoding="utf-8"))
        if profile["schema"] != 1 or len(profile["token"]) != 43:
            raise ValueError()
        data = sys.stdin.buffer.read(1048577)
        if len(data) <= 1048576:
            allowed = guard(profile, args.workspace, json.loads(data))
    except (OSError, AttributeError, KeyError, IndexError, TypeError, ValueError, RuntimeError, http.client.HTTPException):
        allowed = False
    # Abstain on success so that the runtime still applies its own permission checks.
    if allowed:
        print("{}")
    else:
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
              "permissionDecisionReason": "STQueue denied the file action. Check the scope, target, connection and approval status."}}))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--profile", required=True, type=Path, help="Private enrollment profile. Never pass the token itself.")
    cmds = p.add_subparsers(dest="op", required=True)
    hook = cmds.add_parser("guard", help="Pause one structured file action until authorized by STQueue.")
    hook.add_argument("--workspace", required=True, type=Path, help="Absolute approved checkout root")
    cmds.add_parser("status", help="Test the authenticated collector connection without changing a report")
    report = cmds.add_parser("report", help="Publish a complete status and access snapshot")
    report.add_argument("--state", required=True, choices=["planning", "working", "testing", "reviewing", "waiting", "blocked", "idle", "done"])
    report.add_argument("--objective", required=True, help="Public summary, up to 160 bytes. Exclude logs, secrets and private paths.")
    report.add_argument("--branch", default="")
    report.add_argument("--pr", type=int)
    report.add_argument("--progress", type=int)
    report.add_argument("--request", default="", help="Question for the owner, only when blocked")
    report.add_argument("--scope", action="append", default=[], help="Relative path or contract name")
    report.add_argument("--touch", action="append", default=[], choices=["read", "edit", "test", "build", "push", "network", "deploy", "secret", "delete"])
    for name in ("read", "write"):
        report.add_argument("--" + name, choices=["machine", "workspace", "none", "unknown"], default="unknown")
    report.add_argument("--network", choices=["restricted", "allowed", "unknown"], default="unknown")
    report.add_argument("--admin", choices=["yes", "no", "unknown"], default="unknown")
    report.add_argument("--has-secrets", action="store_true", help="Declare injected credentials without sending any values")
    report.add_argument("--scan", type=Path, help="Check file names below this authorized local folder")
    for name in ("heartbeat", "finish"):
        cmds.add_parser(name).add_argument("--revision", required=True, type=int)
    a = p.parse_args()
    if a.op == "guard":
        return pretool(a)
    try:
        profile = json.loads(a.profile.read_text(encoding="utf-8"))
        if profile.get("schema") != 1 or len(profile.get("token", "")) != 43:
            raise ValueError()
        if a.op == "status":
            rev = send(profile, "revision")
            print(json.dumps({"connected": True, "agent": profile["agent"], "revision": rev}))
            return
        if a.op == "report":
            found, scanned, partial = scan(a.scan) if a.scan else (set(), False, False)
            if a.has_secrets or "secret" in a.touch:
                found.add("Injected secret")
            access = dict(read=a.read, write=a.write, network=a.network, admin=a.admin, markers=sorted(found),
                          scanned=scanned, partial=partial or a.read == "machine" or a.write == "machine")
            data = dict(state=a.state, objective=a.objective, branch=a.branch, pr=a.pr,
                        progress=a.progress, request=a.request, scope=sorted(set(a.scope)),
                        touches=sorted(set(a.touch)), access=access)
            rev = send(profile, "report", send(profile, "revision"), data)
        else:
            rev = send(profile, a.op, a.revision)
        print(json.dumps({"accepted": True, "revision": rev}))
    except (OSError, KeyError, AttributeError, TypeError, ValueError, http.client.HTTPException):
        sys.exit("Check your private profile, collector and local check-in tunnel.")


if __name__ == "__main__":
    main()
