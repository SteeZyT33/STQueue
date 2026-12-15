"""Inventory local runner packages. Only verified PR packages can be removed."""
import json
import os
from pathlib import Path
import re
import stat
import sys
import time
import zipfile

WINDOWS = os.name == "nt"
BASE = Path(r"C:\smci" if WINDOWS else "/home/smci")
RUNNER = re.compile(r"runner-win(?:-[0-9]+)?" if WINDOWS else r"runner-[0-9]+")
PLATFORM = "Windows" if WINDOWS else "Linux"
NAME = re.compile(r"(?:pr-([0-9]{1,18})|main)-run-([0-9]{1,18})-try-([0-9]{1,18})-" + PLATFORM + r"\.zip")
WEEK = 7 * 86400


def linked(info):
    return stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400


def valid(f, repo, match):
    # Only read small, stored metadata. Never extract the package or open it as code.
    try:
        f.seek(-35, 2)
        end = f.read()
        if end[:4] != b"PK\x05\x06" or int.from_bytes(end[12:16], "little") > 4096:
            return False
        with zipfile.ZipFile(f) as z:
            pair = ("sm-host-windows-amd64.zip", "SHA256SUMS") if WINDOWS else ("sm-host-linux-amd64.tar.gz", "SHA256SUMS.linux")
            if (z.comment != b"sm-host-pr-v1" or len(z.namelist()) != 3 or
                    set(z.namelist()) != {*pair, "build.json"}):
                return False
            info = z.getinfo("build.json")
            if info.file_size > 4096 or info.compress_size > 4096 or info.compress_type:
                return False
            data = json.loads(z.read(info))
            if not match[1] and data.get("ref") != "refs/heads/main":
                return False
            return [data[k] for k in ("repo", "pr", "run", "attempt", "platform")] == [
                repo, *match.groups(), PLATFORM
            ]
    except (ValueError, AttributeError, KeyError, TypeError, OSError, zipfile.BadZipFile, RuntimeError):
        return False


def identity(info):
    return f"{info.st_dev}-{info.st_ino}-{info.st_mtime_ns}-{info.st_size}"


def remove(path, repo, match, wanted):
    if not match[1] or not int(match[1]):
        raise ValueError("Only PR packages can be removed")
    # Delete by the verified open handle on NTFS, or relative to a pinned cache directory in WSL.
    def check(f):
        info = os.fstat(f.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or identity(info) != wanted
                or info.st_mtime + WEEK > time.time() or not valid(f, repo, match)):
            raise ValueError("Changed package")

    if WINDOWS:
        import ctypes as c
        from ctypes import wintypes as w
        import msvcrt
        kernel = c.WinDLL("kernel32", use_last_error=True)
        create = kernel.CreateFileW
        create.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, c.c_void_p, w.DWORD, w.DWORD, w.HANDLE]
        create.restype = w.HANDLE
        handle = create(str(path), 0x80010000, 0, None, 3, 0x00200000, None)
        if handle == w.HANDLE(-1).value:
            raise c.WinError(c.get_last_error())
        with os.fdopen(msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY), "rb") as f:
            buf = c.create_unicode_buffer(32768)
            if not kernel.GetFinalPathNameByHandleW(w.HANDLE(handle), buf, len(buf), 0):
                raise c.WinError(c.get_last_error())
            if buf.value != "\\\\?\\" + str(path) or linked(path.lstat()):
                raise ValueError("Unexpected cache path")
            check(f)
            disposition = w.BOOL(True)
            if not kernel.SetFileInformationByHandle(w.HANDLE(handle), 4, c.byref(disposition), c.sizeof(disposition)):
                raise c.WinError(c.get_last_error())
    else:
        folder = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            if os.readlink(f"/proc/self/fd/{folder}") != str(path.parent):
                raise ValueError("Unexpected cache path")
            with os.fdopen(os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder), "rb") as f:
                check(f)
                if identity(os.stat(path.name, dir_fd=folder, follow_symlinks=False)) != wanted:
                    raise ValueError("Changed package")
                os.unlink(path.name, dir_fd=folder)
        finally:
            os.close(folder)


def scan(repo, target=None):
    if not re.fullmatch("[1-9][0-9]{0,18}", repo) or (target and len(target) != 3):
        raise ValueError("Invalid cache identity")
    result = []
    if not BASE.exists():
        return result
    for runner in BASE.iterdir():
        if not RUNNER.fullmatch(runner.name) or (target and runner.name != target[0]):
            continue
        folder = runner / "_work" / "_sm-host-pr" / repo
        if not folder.is_dir() or folder.resolve() != folder or any(linked(p.lstat()) for p in (folder, *folder.parents)):
            continue
        for path in folder.iterdir():
            m = NAME.fullmatch(path.name)
            if not m or (target and path.name != target[1]):
                continue
            info = path.lstat()
            if linked(info) or not stat.S_ISREG(info.st_mode):
                continue
            if target:
                remove(path, repo, m, target[2])
                return True
            ok = False
            if info.st_nlink == 1 and 35 <= info.st_size < 257 * 1024**2:
                with path.open("rb") as f:
                    ok = valid(f, repo, m)
            result.append(dict(runner=runner.name, name=path.name, bytes=info.st_size,
                               created=int(info.st_mtime), pr=int(m[1] or 0), run=int(m[2]),
                               branch="" if m[1] else "main", stamp=identity(info),
                               verified=ok and bool(m[1])))
    return result


if __name__ == "__main__":
    print(json.dumps(scan(sys.argv[1], sys.argv[2:])))
