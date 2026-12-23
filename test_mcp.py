"""STQueue MCP regression tests. Synthetic credentials, stdin/stdout, no live collector."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

try:
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client
except ModuleNotFoundError as missing:
    if missing.name != "mcp" or __name__ == "__main__":
        raise
    raise unittest.SkipTest("Run test_mcp.py with the optional STQueue MCP venv") from missing

SERVER = Path(__file__).parent.resolve() / "skills/stqueue-ci/scripts/stq_mcp.py"
spec = importlib.util.spec_from_file_location("stq_mcp", SERVER)
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
setup_spec = importlib.util.spec_from_file_location("setup_mcp", SERVER.with_name("setup_mcp.py"))
setup = importlib.util.module_from_spec(setup_spec)
setup_spec.loader.exec_module(setup)

REPO = "team/app"
SHA = "c" * 40
SECRET = "t" * 43


class Coordination(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for client in ("codex", "claude"):
            p = self.root / client / "team/app.json"
            p.parent.mkdir(parents=True)
            p.write_text(json.dumps(dict(schema=1, repo=REPO, agent=client, token=SECRET)))
        self.case = dict(repo=REPO, run_id=123, attempt=2, sha=SHA, pr=4, fresh=True,
                         job_ids=[99], jobs=1, owner=None,
                         same_test=[dict(run_id=234, attempt=1, pr=6, agent="reviewer")])
        self.lease = None
        self.stale = False
        self.ops = []
        self.located = []
        self.a = m.Bridge("codex", self.root / "codex", send=self.send, locate=self.locate)
        self.b = m.Bridge("claude", self.root / "claude", send=self.send)

    def send(self, profile, op, run=0, attempt=0, session=None):
        self.ops.append(op)
        if op == "list":
            return dict(state="list", stale=self.stale, cases=[self.case], token=SECRET)
        assert (run, attempt) == (123, 2)
        who = (profile["agent"], session)
        if op == "release":
            if self.lease != who:
                return dict(state="not_owner")
            self.lease = self.case["owner"] = None
            return dict(state="released")
        if self.lease and self.lease != who:
            return dict(state="owned", owner=self.case["owner"])
        if not self.lease and op == "renew":
            return dict(state="expired")
        self.lease = who
        self.case["owner"] = dict(agent=who[0], expires=9988)
        brief = {**self.case, "jobs": [dict(job_id=99, test="test_x.py::test_one", raw=SECRET)]}
        brief["prior_fix"] = dict(kind="test", status="verified", raw=SECRET, returned=True,
                                  failed=dict(sha="a"*40, raw=SECRET), passed=dict(sha=SHA, raw=SECRET))
        return dict(state="mine", expires=9988, brief=brief, token=SECRET)

    def locate(self, job):
        self.located.append(job)
        return dict(repo=REPO, head=SHA, run_id=123, attempt=2, job_id=job, revision=SHA,
                    candidates=[dict(sha=SHA, site=dict(path="example.py", line=21), raw=SECRET)],
                    trace=[dict(path="example.py", symbol="test_one", raw=SECRET)])

    def test_incident_owner_on_another_pr(self):
        incident = dict(id="INC-DEMO", shared=True, jobs=4, prs=3)
        self.case["incident"] = incident
        self.case["owner"] = dict(agent="codex", run_id=555, attempt=1, via_incident="INC-DEMO")
        self.lease = ("codex", "another session")
        listing = self.b.call("list", REPO)
        self.assertEqual(listing["cases"][0]["incident"], incident)
        self.assertEqual(listing["cases"][0]["owner"]["run_id"], 555)
        response = self.b.call("claim", REPO, 123, 2, SHA)
        self.assertEqual(response["state"], "owned")
        self.assertEqual(response["owner"]["via_incident"], incident["id"])
        self.assertNotIn("brief", response)

    def test_handoff(self):
        key = (REPO, 123, 2, SHA)
        first = self.a.call("claim", *key)
        self.assertNotIn(SECRET, json.dumps(first))
        self.assertEqual(first["brief"]["same_test"][0]["pr"], 6)
        self.assertEqual(first["brief"]["prior_fix"]["passed"]["sha"], SHA)
        self.assertTrue(first["brief"]["prior_fix"]["returned"])
        self.assertEqual(self.b.call("list", REPO)["cases"][0]["owner"]["agent"], "codex")
        self.assertEqual(self.b.call("claim", *key)["state"], "owned")
        self.assertEqual(self.b.call("release", *key[:3])["state"], "not_owner")
        self.assertEqual(self.a.call("renew", *key)["state"], "mine")
        self.assertEqual(self.a.call("release", *key[:3])["state"], "released")
        self.assertEqual(self.a.call("renew", *key)["state"], "expired")
        self.assertEqual(self.b.call("claim", *key)["state"], "mine")

    def test_reject_invalid_scope_and_stale_or_wrong_revision(self):
        for r in ("../app", "/team/app", "other/app", "team/app.json", "team/../../x"):
            self.assertEqual(self.a.call("list", r)["state"], "not_enrolled")
        self.assertEqual(self.ops, [])
        for attempt, sha, outcome in [(1, SHA, "not_current"), (2, "f"*40, "revision_mismatch")]:
            self.assertEqual(self.a.call("claim", REPO, 123, attempt, sha)["state"], outcome)
        self.stale = True
        for op in ["list", "claim", "renew"]:
            self.assertEqual(self.a.call(op, REPO, 123, 2, SHA)["state"], "stale")
        self.assertTrue(all(o == "list" for o in self.ops))
        self.case["repo"] = "other/app"
        self.assertEqual(self.a.call("list", REPO)["state"], "unavailable")

    def test_renew_before_locating_only_an_owned_job(self):
        key = (REPO, 123, 2, SHA)
        self.assertEqual(self.a.call("locate", *key, 99)["state"], "expired")
        self.a.call("claim", *key)
        self.assertEqual(self.a.call("locate", *key, 100)["state"], "not_current")
        self.assertEqual(self.located, [])
        result = self.a.call("locate", *key, 99)
        self.assertEqual(result["evidence"]["candidates"][0]["site"]["line"], 21)
        self.assertNotIn(SECRET, json.dumps(result))
        # A ninth failed job is listed but absent from the eight-job brief.
        self.case["job_ids"] = [99, 101]
        self.assertEqual(self.a.call("locate", *key, 101)["evidence"]["job_id"], 101)
        self.a.locate = lambda job: {**self.locate(job), "head": "d"*40}
        missing = self.a.call("locate", *key, 99)
        self.assertEqual(missing["state"], "locator_unavailable")
        self.assertEqual(missing["lease"], "mine")
        self.assertNotIn("evidence", missing)

    def test_config_identity_redaction_and_outage(self):
        with patch.dict(os.environ, {"CODEX_THREAD_ID":"thread", "CLAUDE_CODE_SESSION_ID":"chat"}):
            self.assertEqual(m.session_key("codex"), "thread")
            self.assertEqual(m.session_key("claude"), "chat")
        with patch.dict(os.environ, {}, clear=True):
            self.assertNotEqual(m.session_key("codex"), m.session_key("codex"))
        def down(*args):
            raise OSError(SECRET)
        self.a.send = down
        self.assertEqual(self.a.call("list", REPO), m.UNAVAILABLE)
        self.assertNotIn(SECRET, json.dumps(self.a.repositories()))
        self.assertEqual(self.b.call("list", REPO, pr=123)["cases"], [])

    def test_remote_isolation_and_ssh_target(self):
        peer = m.Bridge("codex", self.root / "peers/pc2/codex", send=self.send)
        self.assertEqual(peer.call("list", REPO)["state"], "not_enrolled")
        with patch.object(setup.shutil, "which", return_value="ssh"):
            cmd = setup.remote("collector", "pc2")
            self.assertIn("StrictHostKeyChecking=yes", cmd)
            self.assertEqual(cmd[-3:], ["--peer", "pc2", "--collector"])
            for host, name in [("-oProxyCommand", "pc2"), ("bad host", "pc2"),
                               ("localhost", "../secret"), ("localhost", None)]:
                with self.assertRaises(SystemExit):
                    setup.remote(host, name)

    def test_desktop_preserves_other_servers_and_refuses_conflicts(self):
        config = self.root / "claude_desktop_config.json"
        original = {"other":True, "mcpServers":{"existing":{"command":"existing"}}}
        config.write_text(json.dumps(original))
        setup.desktop(config, ["python", "server"])
        setup.desktop(config, ["python", "server"])
        after = json.loads(config.read_text())
        self.assertEqual(after["mcpServers"]["existing"], original["mcpServers"]["existing"])
        self.assertTrue(after["other"])
        with self.assertRaises(SystemExit):
            setup.desktop(config, ["wrong"])
        self.assertEqual(after, json.loads(config.read_text()))

    def test_stdio(self):
        async def check(client):
            args = ["-I", "-B", str(SERVER), "--profiles", str(self.root), "--client", client]
            if client == "codex":
                args.append("--collector")
            async with stdio_client(StdioServerParameters(command=sys.executable, args=args)) as ports:
                async with ClientSession(*ports) as s:
                    await s.initialize()
                    tools = {t.name:t for t in (await s.list_tools()).tools}
                    self.assertEqual("stq_locate" in tools, client == "codex")
                    self.assertTrue(tools["stq_cases"].annotations.readOnlyHint)
                    self.assertFalse(tools["stq_investigate"].annotations.readOnlyHint)
                    result = await s.call_tool("stq_repositories", {})
                    self.assertEqual(result.structuredContent["repositories"], [{"repo":REPO,"agent":client}])
                    self.assertNotIn(SECRET, str(result))
                    bad = await s.call_tool("stq_investigate", dict(repo=REPO, run_id=1, attempt=0, sha=SHA))
                    self.assertTrue(bad.isError)
                    unknown = await s.call_tool("stq_cases", {"repo":"other/repo"})
                    self.assertEqual(unknown.structuredContent["state"], "not_enrolled")
        for client in ("codex", "claude"):
            asyncio.run(check(client))


if __name__ == "__main__":
    unittest.main()
