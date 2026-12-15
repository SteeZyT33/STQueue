"""Read-only APT resolution. Called with fixed tool identifiers, never package names."""
import json
import os
import sys

import apt
import apt_pkg

PACKAGES = {
    "git": ["git"],
    "node": ["nodejs"],
    "python": ["python3"],
    "rust": ["rustc", "cargo"],
    "pwsh": ["powershell"],
    "dotnet": ["dotnet-sdk-10.0"],
    "java": ["openjdk-21-jdk-headless"],
}


def resolve(tools):
    os.chdir("/")
    apt_pkg.config.set("APT::Install-Recommends", "false")
    apt_pkg.config.set("APT::Install-Suggests", "false")
    cache = apt.Cache(memonly=True)
    if cache.broken_count or cache.dpkg_journal_dirty:
        raise SystemExit("unsettled package database")
    roots = {package for tool in tools for package in PACKAGES[tool]}
    for name in sorted(roots):
        package = cache[name]
        if package.candidate is None:
            raise SystemExit("missing candidate")
        if not package.is_installed:
            package.mark_install(auto_fix=False, auto_inst=True, from_user=True)
    if cache.broken_count:
        raise SystemExit("unresolved dependencies")
    changes = []
    for package in sorted(cache.get_changes(), key=lambda p: p.name):
        if package.is_installed or not package.marked_install or package.marked_delete:
            raise SystemExit("only new packages may be installed")
        version = package.candidate
        if not any(o.trusted and o.origin == "Ubuntu" for o in version.origins):
            raise SystemExit("not an authenticated Ubuntu archive")
        changes.append(dict(name=package.name, version=version.version,
                            sha256=version.record["SHA256"].lower(),
                            direct=package.name in roots))
    if not changes or not any(row["direct"] for row in changes) or len(changes) > 256:
        raise SystemExit("no suitable change set")
    return cache, changes


cache, changes = resolve(sys.argv[1:])
