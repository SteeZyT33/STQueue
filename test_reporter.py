"""Run with python -B -m unittest test_reporter. No real credentials or network."""
import http.client
import json
import runpy
from pathlib import Path
import sys
import tempfile
from unittest import TestCase, mock


class ReporterTests(TestCase):
    def test_summary_is_scoped_and_marker_only(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            profile = folder / "test.json"
            profile.write_text(json.dumps({"schema": 1, "agent": "cloud", "token": "a" * 43}))
            workspace = folder / "project"
            workspace.mkdir()
            (workspace / ".env.local").write_text("PRIVATE_FIXTURE")
            (workspace / ".env.example").write_text("IGNORED")
            (workspace / "config").mkdir()
            (workspace / "config" / "private.pem").write_text("PRIVATE_FIXTURE")
            argv = ["stq-agent.py", "--profile", str(profile), "report", "--state", "testing",
                    "--objective", "Run tests", "--read", "workspace", "--scan", str(workspace),
                    "--touch", "test", "--scope", "src/api"]
            packets = []

            class Stub:
                def __init__(self, host, port, timeout):
                    assert host == "127.0.0.1" and port == 47874
                    self.status = 200

                def request(self, method, path, payload, headers):
                    assert method == "POST" and path == "/v1/report"
                    assert headers["Authorization"] == "Bearer " + "a" * 43
                    packets.append(json.loads(payload))

                def getresponse(self):
                    return self

                def read(self, n):
                    return json.dumps({"schema": 1, "revision": len(packets)-1}).encode()

                def close(self):
                    pass

            with mock.patch.object(http.client, "HTTPConnection", Stub), mock.patch.object(sys, "argv", argv), mock.patch("builtins.print"):
                runpy.run_path(str(Path(__file__).with_name("stq-agent.py")), run_name="__main__")
            self.assertEqual(packets[0]["op"], "revision")
            self.assertEqual(packets[1]["revision"], 0)
            self.assertEqual(packets[1]["report"]["access"]["markers"], ["Environment file", "Key material"])
            for secret in (".env", "PRIVATE_FIXTURE", "private.pem", "a"*43, td):
                self.assertNotIn(secret, json.dumps(packets))


class GuardTests(TestCase):
    def setUp(self):
        self.module = runpy.run_path("stq-agent.py")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        (self.root / "src").mkdir()
        (self.root / "src" / "index.py").write_text("fixture")
        self.event = dict(hook_event_name="PreToolUse", tool_name="Edit", cwd=str(self.root),
                          tool_input={"file_path": "src/index.py", "new_string": "PRIVATE_FIXTURE"})

    def test_paused_action_is_single_file_metadata(self):
        guard = self.module["guard"]
        for result, outcome in (("once", True), ("deny", False), ("unexpected", False)):
            conn = mock.Mock(side_effect=["wait", "wait", result])
            with mock.patch.dict(guard.__globals__, check_action=conn), mock.patch("time.sleep"):
                self.assertEqual(guard({}, self.root, self.event), outcome)
            self.assertEqual(conn.call_args_list[0].args[2:], ("edit", "src/index.py"))
            self.assertEqual(conn.call_args_list[0].args[1], conn.call_args_list[2].args[1])
            self.assertNotIn("PRIVATE_FIXTURE", str(conn.call_args_list))

    def test_inputs_fail_closed(self):
        fn = self.module["guarded_target"]
        for path in ("../outside", ".env", ".git/config", "src/../src/index.py", "src/private.pem", "foo:bar", "src/id_rsa"):
            event = dict(self.event, tool_name="Write", tool_input=dict(file_path=path))
            with self.assertRaises((ValueError, OSError)):
                fn(self.root, event)
        patch = "*** Begin Patch\n*** Update File: src/index.py\n@@\n-fixture\n+change\n*** End Patch"
        change = dict(self.event, tool_name="apply_patch", tool_input={"command": patch})
        self.assertEqual(fn(self.root, change), ("edit", "src/index.py"))
        for injected in ["*** Move to: src/b", "*** Update File: b", "*** Delete File: foo"]:
            change["tool_input"]["command"] = patch.replace("@@", injected)
            with self.assertRaises(ValueError):
                fn(self.root, change)
        with self.assertRaises(KeyError):
            fn(self.root, dict(self.event, tool_name="Bash"))


class InvestigationTests(TestCase):
    def setUp(self):
        self.ci = runpy.run_path("skills/stqueue-ci/scripts/stq_ci.py")
        self.profile = dict(schema=1, agent="test", repo="team/app", token="x"*43)
        self.event = dict(hook_event_name="PreToolUse", tool_name="Bash", session_id="private-session",
                          cwd=str(Path.cwd()), tool_input={"command": "gh run view 13 --log-failed"})

    def test_hook_exact_reads_only(self):
        target = self.ci["target"]
        root = str(Path.cwd())
        event = self.event
        self.assertEqual(target(event, "team/app", root), (13, 0, 0))
        self.assertIsNone(target(event, "team/app", None))
        self.assertIsNone(target(dict(event, tool_name="Read"), "team/app", root))
        for cmd in ["gh run view 13", "gh run view 13 --log-failed -R team/other",
                    "gh run view 13 --log && echo bad", "gh run view 13 --log | tail",
                    "gh run view 13 --log\nwhoami", "gh run list --status failure",
                    "echo gh run view 13 --log", "gh run view 13 --log -a 0", "gh run view 13 --log -a 1 -a 2"]:
            event["tool_input"]["command"] = cmd
            self.assertIsNone(target(event, "team/app", root), cmd)
        event["tool_input"]["command"] = "gh run view --repo=Team/App --log-failed '13' -a 2"
        self.assertEqual(target(dict(event, tool_name="PowerShell"), "team/app", None), (13, 2, 0))
        event["tool_input"]["command"] = "gh run view -R team/app --job 92 --log"
        self.assertEqual(target(event, "team/app", None), (None, 0, 92))

    def test_job_resolution_pins_attempt(self):
        claim = self.ci["claim_read"]
        choices = dict(state="list", cases=[dict(job_ids=[92], run_id=13, attempt=2)])
        with mock.patch.dict(claim.__globals__, send=mock.Mock(side_effect=[choices, dict(state="mine")])):
            self.assertEqual(claim(self.profile, self.event, (None, 0, 92))["state"], "mine")
            claim.__globals__["send"].assert_called_with(self.profile, "claim", 13, 2, "private-session")
        with mock.patch.dict(claim.__globals__, send=mock.Mock(return_value=choices)):
            self.assertEqual(claim(self.profile, self.event, (13, 1, 92))["state"], "not_current")
            self.assertEqual(claim.__globals__["send"].call_count, 1)

    def test_no_command_or_session_in_report(self):
        with mock.patch.object(http.client, "HTTPConnection") as connection:
            client = connection.return_value
            response = client.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"schema":1,"state":"mine","run_id":13,"attempt":2}'
            result = self.ci["claim_read"](self.profile, self.event, (13, 2, 0))
            connection.assert_called_once_with("127.0.0.1", 47874, timeout=5)
            method, path, body, headers = client.request.call_args.args
            self.assertEqual((method, path), ("POST", "/v1/report"))
            self.assertNotIn(self.profile["token"], body)
            self.assertNotIn("private-session", body)
            self.assertNotIn("gh run", body)
            self.assertRegex(json.loads(body)["session"], "^[a-f0-9]{64}$")
            self.assertEqual(headers["Authorization"], "Bearer " + self.profile["token"])
            self.assertEqual(result["state"], "mine")
            response.status = 403
            self.assertEqual(self.ci["send"](self.profile, "list")["state"], "access_denied")

    def test_only_known_duplicate_denied_never_allow(self):
        reply = self.ci["hook_reply"]
        for state in ("mine", "unavailable", "not_current", "expired", "stale"):
            self.assertNotIn("permissionDecision", reply(dict(state=state))["hookSpecificOutput"])
        conflict = dict(state="owned", owner=dict(agent="other"), run_id=13, attempt=2)
        out = reply(conflict)["hookSpecificOutput"]
        self.assertEqual(out["permissionDecision"], "deny")
        self.assertIn("other", out["permissionDecisionReason"])

    def test_profile_scope_and_missing_session(self):
        with tempfile.TemporaryDirectory() as td:
            profile = Path(td) / "test.json"
            profile.write_text(json.dumps(self.profile))
            with self.assertRaises(ValueError):
                self.ci["profile"](mock.Mock(profile=str(profile), repo="team/other"))
            self.assertEqual(self.ci["profile"](mock.Mock(profile=str(profile), repo="Team/App")), self.profile)
            self.assertEqual(self.ci["send"](self.profile, "claim", 13)["state"], "session_required")
