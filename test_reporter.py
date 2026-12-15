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
