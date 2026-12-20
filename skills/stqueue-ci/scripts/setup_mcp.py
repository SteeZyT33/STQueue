"""Install STQueue tools under the user's home. Never installs SSH or creates profiles."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import venv

HOME = Path.home() / ".stqueue" / "mcp"
SDK = "1.30.0"


def install():
    if sys.version_info < (3, 11):
        raise SystemExit("Use Python 3.11 or newer.")
    dest = HOME / "server"
    dest.mkdir(parents=True, exist_ok=True)
    env = HOME / "venv"
    python = env / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    if not python.exists():
        venv.create(env, with_pip=True)
    cmd = [str(python), "-I", "-B"]
    if subprocess.run(cmd + ["-c", "import importlib.metadata as m; from mcp.server.fastmcp import FastMCP; "
                             f"raise SystemExit(m.version('mcp') != '{SDK}')"],
                      stderr=subprocess.DEVNULL).returncode:
        subprocess.run(cmd + ["-m", "pip", "install", "--only-binary=:all:", "--no-input",
                              "--index-url", "https://pypi.org/simple", "mcp==" + SDK], check=True)
    for name in ("stq_ci.py", "stq_mcp.py"):
        data = Path(__file__).with_name(name).read_bytes()
        replace_file(dest / name, data)
    return cmd + [str(dest / "stq_mcp.py")]


def replace_file(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        try:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        except OSError:
            f.close()
            Path(f.name).unlink(missing_ok=True)
            raise
    try:
        os.replace(f.name, path)
    finally:
        Path(f.name).unlink(missing_ok=True)


def remote(alias, peer):
    # A trusted SSH config alias to an existing Windows login, starting in its home.
    # Nothing from any MCP call is interpolated into the remote command.
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,126}", alias):
        raise SystemExit("Use an existing SSH host alias.")
    if not peer or not re.fullmatch(r"[a-z][a-z0-9_-]{0,31}", peer):
        raise SystemExit("Use --peer with a dedicated lowercase profile namespace.")
    ssh = shutil.which("ssh")
    if not ssh:
        raise SystemExit("No SSH client.")
    return [ssh, "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o",
            "ConnectTimeout=10", alias, r".\.stqueue\mcp\venv\Scripts\python.exe", "-I", "-B",
            r".\.stqueue\mcp\server\stq_mcp.py", "--peer", peer, "--collector"]


def desktop(config, cmd):
    if not config or not config.is_absolute() or config.name != "claude_desktop_config.json":
        raise SystemExit("Specify the absolute Claude Desktop configuration path with --desktop-config.")
    if config.is_symlink() or not config.parent.is_dir():
        raise SystemExit("Select Claude Desktop's existing configuration folder.")
    previous = config.read_bytes() if config.exists() else None
    data = json.loads(previous.decode("utf-8-sig")) if previous is not None else {}
    servers = data.setdefault("mcpServers", {})
    expected = {"command": cmd[0], "args": cmd[1:]}
    if servers.get("stqueue") == expected:
        return
    if "stqueue" in servers:
        raise SystemExit("A different stqueue server is already registered. Review it first.")
    servers["stqueue"] = expected
    if previous is not None:
        backup = config.with_suffix(".pre-stqueue.bak")
        with backup.open("xb") as out:
            out.write(previous)
        if config.read_bytes() != previous:
            raise SystemExit("Configuration changed, try again.")
    elif config.exists():
        raise SystemExit("Configuration changed, try again.")
    replace_file(config, (json.dumps(data, indent=2) + "\n").encode())


def register(app, cmd, path):
    if app == "claude-desktop":
        desktop(path, cmd)
        return
    cli = shutil.which(app)
    if not cli:
        raise SystemExit(f"{app} CLI not on PATH. Install it or select another client.")
    # Never remove or overwrite a registration owned by another setup.
    if subprocess.run([cli, "mcp", "get", "stqueue"], stdout=subprocess.DEVNULL,
                      stderr=subprocess.DEVNULL, timeout=45).returncode == 0:
        raise SystemExit(f"{app} already has stqueue. Check it with {app} mcp get stqueue.")
    opts = ["--scope", "user", "--transport", "stdio"] if app == "claude" else []
    subprocess.run([cli, "mcp", "add", *opts, "stqueue", "--", *cmd], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", action="append", choices=["codex","claude","claude-desktop"], required=True)
    parser.add_argument("--desktop-config", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--collector", action="store_true", help="Use all six tools on the collector")
    mode.add_argument("--via-ssh", metavar="ALIAS", help="Run on the Windows collector via existing SSH")
    parser.add_argument("--peer", help="Separate enrollment group, required for SSH")
    parser.add_argument("--check-only", action="store_true", help="Install or verify runtime, skip client registration")
    args = parser.parse_args()
    if args.peer and not args.via_ssh:
        parser.error("--peer requires --via-ssh")
    cmd = remote(args.via_ssh, args.peer) if args.via_ssh else install()
    if args.collector:
        cmd.append("--collector")
    for app in dict.fromkeys(args.client):
        launch = cmd + ["--client", "codex" if app == "codex" else "claude"]
        subprocess.run(launch + ["--check"], check=True, timeout=60)
        if not args.check_only:
            register(app, launch, args.desktop_config)
            print(f"Registered stqueue for {app}. Start a new session.")


if __name__ == "__main__":
    main()
