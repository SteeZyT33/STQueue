# This suffix is included only after host approval. Use the same in-memory
# dependency graph for validation and commit. Do not resolve packages again.
import time
request = json.load(sys.stdin)
if os.geteuid() != 0 or changes != request["packages"] or time.time() >= request["until"]:
    raise SystemExit(3)
os.environ["DEBIAN_FRONTEND"] = "noninteractive"
os.environ["NEEDRESTART_MODE"] = "l"
if not cache.commit(allow_unauthenticated=False):
    raise SystemExit(4)
cache.open()
if any(cache[row["name"]].installed.version != row["version"] for row in changes):
    raise SystemExit(5)
