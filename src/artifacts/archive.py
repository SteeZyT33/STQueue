"""STQueue's copy-only main build archive. No extraction or execution of package content."""
import concurrent.futures as futures
import contextlib
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import zipfile

DAY = 86400
GIB = 1024**3
MAX = 257 * 1024**2
ROOT = Path(os.environ.get("LOCALAPPDATA", Path.home() / ".local" / "share")) / "STQueue" / "archives"
PACKAGES = {
    "sm-host-linux-amd64": ("sm-host-linux-amd64.tar.gz", "SHA256SUMS.linux"),
    "sm-host-windows-amd64": ("sm-host-windows-amd64.zip", "SHA256SUMS"),
}
FLOW = ".github/workflows/sm-host-release.yml"
KEYS = "repo rid id name run sha bytes stamp created expires".split()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def progress(message):
    print(json.dumps({"progress": message}), flush=True)


def timestamp(s):
    return int(dt.datetime.fromisoformat(s).timestamp())


def check_scope(repo, rid):
    check(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9-]*/[a-zA-Z0-9_.-]+", repo)
          and repo.split("/")[1] not in (".", "..") and type(rid) is int and rid > 0,
          "Invalid repository")


def directory(path, create=False):
    check(path.is_absolute() and path.resolve() == path and
          all(not (p.exists() and getattr(p.lstat(), "st_file_attributes", 0) & 1024)
              for p in (path, *path.parents)), "Archive directory is redirected")
    if create:
        path.mkdir(parents=True, exist_ok=True)
    check(not path.exists() or path.is_dir(), "Expected an archive directory")
    return path


def stable(path, limit):
    info = path.lstat()
    check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and
          not getattr(info, "st_file_attributes", 0) & 1024 and 0 < info.st_size <= limit,
          "Unexpected local file type or size")
    return [info.st_ino, info.st_mtime_ns, info.st_size]


def read_json(path):
    stable(path, 256 * 1024)
    return json.loads(path.read_bytes())


def dump(path, data):
    with path.open("x", encoding="utf-8") as f:
        json.dump(data, f, indent=2, sort_keys=True)
        f.flush()
        os.fsync(f.fileno())


def policy(rid):
    p = directory(ROOT / str(rid)) / "policy.json"
    options = {"min_days": 7, "max_gib": 50}
    if p.exists():
        options.update(read_json(p))
    check(set(options) == {"min_days","max_gib"} and type(options["min_days"]) is int
          and options["min_days"] in (7,14,30,60) and type(options["max_gib"]) is int
          and 1 <= options["max_gib"] <= 500, "Invalid archive policy")
    return options


def validated(items, repo, rid, days=7, historical=False):
    check_scope(repo, rid)
    now = int(time.time())
    check(days in (7,14,30,60), "Invalid minimum age")
    pairs, ids = {}, set()
    for x in items:
        check(x["repo"] == repo and x["rid"] == rid and x["name"] in PACKAGES
              and all(type(x[k]) is int and x[k] > 0 for k in ("id","run","bytes","created","expires"))
              and x["bytes"] <= MAX and x["id"] not in ids
              and re.fullmatch("[0-9a-f]{40}", x["sha"])
              and re.fullmatch("sha256:[0-9a-f]{64}", x["stamp"])
              and x["created"] <= now - DAY * days
              and (historical or (x["expires"] > now and x.get("branch") == "main"
                   and x.get("source") == "github" and not x.get("pr") and not x.get("verified"))),
              "Invalid, young or changed main package")
        ids.add(x["id"])
        pairs.setdefault(x["run"], []).append({k:x[k] for k in KEYS})
    for pair in pairs.values():
        check(len(pair) == 2 and {x["name"] for x in pair} == set(PACKAGES)
              and pair[0]["sha"] == pair[1]["sha"], "Expected a complete pair on one commit")
        pair.sort(key=lambda x:x["name"])
    return pairs


class GitHub:
    """Use the user's authenticated CLI. Never log auth headers or signed URLs."""
    def __init__(self, repo):
        self.repo = repo

    def get(self, path, output=None):
        endpoint = "repos/" + self.repo + ("/"+path if path else "")
        env = {k:v for k,v in os.environ.items() if not k.startswith("GH_DEBUG")}
        env.update(GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1", NO_COLOR="1")
        for retry in range(3):
            if output:
                output.seek(0)
                output.truncate()
            try:
                p = subprocess.run(["gh","api","--hostname","github.com","--method","GET",endpoint],
                    stdin=subprocess.DEVNULL, stdout=output or subprocess.PIPE, stderr=subprocess.PIPE,
                    timeout=150 if output else 30, env=env, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
                if p.returncode == 0:
                    return None if output else json.loads(p.stdout)
                if any(s in p.stderr for s in (b"403", b"429", b"404", b"401")):
                    break
            except subprocess.TimeoutExpired:
                pass
            time.sleep(1 + retry)
        raise ValueError("GitHub read failed. Check access, rate limits and network.")

    def pages(self, path):
        for n in range(1,101):
            rows = self.get(f"{path}?per_page=100&page={n}")
            check(isinstance(rows,list), "Incomplete release list")
            yield from rows
            if len(rows)<100:
                return
        raise ValueError("Release list exceeds limit")

    def protected(self, rid):
        r = self.get("")
        check(r["id"] == rid and r["full_name"] == self.repo, "Repository identity changed")
        tags = {x["commit"]["sha"] for x in self.pages("tags")}
        for release in self.pages("releases"):
            ref = release["target_commitish"]
            if re.fullmatch("[0-9a-fA-F]{40}",ref):
                tags.add(ref.lower())
            if release.get("draft") and ref == "main":
                raise ValueError("Draft release on main requires manual review")
        return tags

    def assess(self, pair, protected):
        x = pair[0]
        run = x["run"]
        if x["sha"] in protected:
            return "tagged or release commit"
        api = f"actions/runs/{run}"
        r = self.get(api)
        if not (r["id"] == run and r["repository"]["id"] == r["head_repository"]["id"] == x["rid"]
                and r["repository"]["full_name"] == self.repo and r["head_sha"] == x["sha"]
                and r["path"] == FLOW and r["event"] == "push" and r["head_branch"] == "main"
                and r["status"] == "completed" and r["conclusion"] == "success" and r["run_attempt"] == 1):
            return "requires a successful first-attempt main push"
        result = self.get(api+"/jobs?filter=all&per_page=100")
        jobs = result["jobs"]
        required = {"linux-amd64":"success", "windows-amd64":"success", "publish":"skipped"}
        if not (len(jobs)==result["total_count"] and len(jobs)==len({j["name"] for j in jobs})
                and all(j["status"]=="completed" and j["run_id"]==run and j["head_sha"]==x["sha"]
                        and j["run_attempt"]==1 and j["name"] in {*required,"map-vote-plugin"} for j in jobs)
                and all(any(j["name"]==name and j["conclusion"]==status for j in jobs)
                        for name,status in required.items())):
            return "publication, retry or unexpected jobs"
        result = self.get(api+"/artifacts?per_page=100")
        docs = result["artifacts"]
        check(len(docs)==result["total_count"], "Incomplete run inventory")
        files = [a for a in docs if a["name"] in PACKAGES]
        check(len(files)==2, "Missing or ambiguous pair")
        for pin in pair:
            a = next((v for v in files if v["id"]==pin["id"]), None)
            check(a and not a["expired"] and a["name"]==pin["name"] and a["digest"]==pin["stamp"]
                  and a["size_in_bytes"]==pin["bytes"] and timestamp(a["created_at"])==pin["created"]
                  and timestamp(a["expires_at"])==pin["expires"], "Live metadata differs from selection")
            if a.get("workflow_run"):
                w = a["workflow_run"]
                check((w["id"],w["repository_id"],w["head_sha"],w["head_branch"]) ==
                      (run,x["rid"],x["sha"],"main"), "Artifact origin mismatch")
        return ""


def filename(pin):
    return str(pin["id"])+"-"+pin["name"]+".zip"


def verify_file(path, pin):
    before = stable(path,MAX)
    check(before[2]==pin["bytes"], "Length mismatch")
    with path.open("rb") as source:
        outer = hashlib.file_digest(source,"sha256").hexdigest()
        check("sha256:"+outer==pin["stamp"], "GitHub SHA-256 mismatch")
        package, sums = PACKAGES[pin["name"]]
        with zipfile.ZipFile(source) as archive:
            check(len(archive.namelist())==2 and set(archive.namelist())=={package,sums}
                  and 0 < archive.getinfo(package).file_size <= MAX
                  and archive.getinfo(sums).file_size <= 4096, "Unexpected ZIP structure")
            checksum = archive.read(sums).decode("utf-8-sig").strip()
            match = re.fullmatch(r"([a-fA-F0-9]{64})[ \t]+\*?(?:\./)?"+re.escape(package),checksum)
            check(match, "Unexpected checksum file")
            with archive.open(package) as reader:
                payload = hashlib.file_digest(reader,"sha256").hexdigest()
            check(match[1].lower()==payload, "Inner package checksum mismatch")
    check(before==stable(path,MAX), "Archive changed during verification")
    return {"payload_sha256":payload, "file":filename(pin), "stat":before}


def manifest(folder, repo, rid, run, expected=None, deep=False):
    directory(folder)
    path = folder / "manifest.json"
    m = read_json(path)
    check(m["schema"]==1 and m["run"]==run and m["workflow"]==FLOW and m["event"]=="push"
          and m["ref"]=="refs/heads/main" and m["publish"]=="skipped" and m["attempt"]==1,
          "Invalid archive manifest")
    check(set(p.name for p in folder.iterdir())=={"manifest.json",*(filename(p) for p in m["files"])},
          "Unexpected archive contents")
    pairs = validated(m["files"],repo,rid,historical=True)
    check(list(pairs)==[run] and (expected is None or expected==pairs[run]), "Pinned identity mismatch")
    for pin in m["files"]:
        path = folder / filename(pin)
        check(pin["file"]==path.name and stable(path,MAX)==pin["stat"] and pin["stat"][2]==pin["bytes"]
              and re.fullmatch("[0-9a-f]{64}",pin["payload_sha256"]), "File changed since verification")
        if deep:
            check(verify_file(path,pin)["payload_sha256"]==pin["payload_sha256"], "Manifest mismatch")
    return m

@contextlib.contextmanager
def writer_lock():
    directory(ROOT,True)
    lock=ROOT / ".writer"
    check(not lock.is_symlink() and (not lock.exists() or
          (stat.S_ISREG(lock.lstat().st_mode) and lock.lstat().st_nlink==1)), "Invalid archive lock")
    with lock.open("a+b") as f:
        f.seek(0)
        if os.name=="nt":
            import msvcrt
            msvcrt.locking(f.fileno(),msvcrt.LK_NBLCK,1)
        else:
            import fcntl
            fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB)
        yield


def capacity(folder, limit, needed):
    used = sum(p.stat().st_size for p in folder.rglob("*") if p.is_file())
    check(used+needed <= limit*GIB, "Archive cap reached. Review the local archive policy.")
    check(shutil.disk_usage(folder).free >= needed+20*GIB, "Preserve at least 20 GiB free")


def store_pair(gh, root, pair):
    run=pair[0]["run"]
    final=root / str(run)
    if final.exists():
        manifest(final,pair[0]["repo"],pair[0]["rid"],run,pair,True)
        return False
    with TemporaryDirectory(prefix=".copy-",dir=root) as temp:
        stage=Path(temp)/"pair"
        stage.mkdir()
        entries=[]
        for pin in pair:
            path=stage/filename(pin)
            with path.open("xb") as out:
                gh.get(f'actions/artifacts/{pin["id"]}/zip',out)
                out.flush()
                os.fsync(out.fileno())
            entries.append({**pin,**verify_file(path,pin)})
        dump(stage/"manifest.json",dict(schema=1,run=run,ref="refs/heads/main",event="push",
             publish="skipped",workflow=FLOW,attempt=1,checked=int(time.time()),files=entries))
        manifest(stage,pair[0]["repo"],pair[0]["rid"],run,pair)
        stage.rename(final)
    return True


def inventory(repo,rid,root,deep=False,pairs=None):
    items,issues=[],[]
    ids=list(pairs) if pairs is not None else (
        [int(p.name) for p in root.iterdir() if re.fullmatch("[1-9][0-9]{0,19}",p.name)] if root.exists() else [])
    verified=0
    for run in ids:
        try:
            m=manifest(root/str(run),repo,rid,run,pairs[run] if pairs else None,deep)
            for x in m["files"]:
                items.append({**{k:x[k] for k in KEYS}, "branch":"main","source":"archive",
                              "expires":0,"runner":"Verified main","verified":False,
                              "archived_at":m["checked"],"payload":x["payload_sha256"]})
            verified+=1
        except (OSError, KeyError, TypeError, ValueError, RuntimeError, zipfile.BadZipFile, EOFError):
            issues.append(run)
    return dict(items=items,issues=issues,runs=verified,bytes=sum(x["bytes"] for x in items),
                checked=int(time.time()) if deep else 0)


def process(req):
    repo,rid,op=req["repo"],req["rid"],req["op"]
    check_scope(repo,rid)
    root=directory(ROOT/str(rid)/"main")
    if op in ("inventory","verify"):
        pinned = None
        if op=="verify" and "items" in req:
            pinned=validated(req["items"],repo,rid,historical=True)
            check(pinned,"Empty selection")
        return inventory(repo,rid,root,op=="verify",pinned)
    check(op in ("plan","copy"), "Unknown archive command")
    options=policy(rid)
    days=req.get("days",7)
    if op=="plan":
        days=max(days,options["min_days"])
        req["items"]=[x for x in req["items"] if x["created"]<=time.time()-days*DAY]
        # A pair straddling the cut-off waits for its younger package.
        ids=[x["run"] for x in req["items"]]
        req["items"]=[x for x in req["items"] if ids.count(x["run"])==2]
        if not req["items"]:
            return dict(eligible=[],blocked=[],policy=options)
    else:
        days=max(days,options["min_days"])
    pairs=validated(req["items"],repo,rid,days)
    check(0<len(pairs)<=100, "Choose 1 to 100 complete builds")
    gh=GitHub(repo)
    progress("Reading tags and releases")
    protected=gh.protected(rid)
    eligible=[]
    blocked=[]
    with futures.ThreadPoolExecutor(max_workers=2) as pool:
        for run,reason in zip(pairs,pool.map(lambda pair:gh.assess(pair,protected),pairs.values())):
            if reason:
                blocked.append({"run":run,"reason":reason})
            else:
                eligible.append(run)
            progress(f"Checked {len(eligible)+len(blocked)} of {len(pairs)} builds")
    if op=="plan":
        return dict(eligible=eligible,blocked=blocked,policy=options)
    check(not blocked, "Selection includes a release or protected run. Review again.")
    with writer_lock():
        directory(root,True)
        needed=sum(p["bytes"]+4096 for run,ps in pairs.items() if not (root/str(run)).exists() for p in ps)
        capacity(root.parent,options["max_gib"],needed)
        copied=0
        for n,(run,pair) in enumerate(pairs.items(),1):
            progress(f"Copy and verify {n} of {len(pairs)} - run {run}")
            try:
                copied+=int(store_pair(gh,root,pair))
            except (OSError, ValueError, RuntimeError, zipfile.BadZipFile) as exc:
                raise ValueError(f"Stopped at run {run}: {exc}") from exc
        progress("Reopening all packages and verifying both SHA-256 checksums")
        audit=inventory(repo,rid,root,True,pairs)
        check(not audit["issues"] and audit["runs"]==len(pairs), "Final local verification failed")
        return dict(runs=len(pairs),files=len(pairs)*2,copied=copied,bytes=audit["bytes"],
                    checked=audit["checked"],issues=[])


if __name__=="__main__":
    try:
        result=process(json.load(sys.stdin))
        print(json.dumps({"result":result},separators=(",",":")))
    except ValueError as err:
        print(json.dumps({"error":str(err)[:240]}))
        sys.exit(1)
    except Exception as err:
        print(json.dumps({"error":"Archive stopped ("+type(err).__name__+"). Check storage and access."}))
        sys.exit(1)
