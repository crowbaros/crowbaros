"""Unit tests for the Claude Code Void boot check and security verification helpers."""
import json
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import patch

import claude_check
import guest


class ClaudeCheckHelperTests(unittest.TestCase):
    def test_guest_driver_compiles_cleanly(self):
        compile(claude_check.GUEST_DRIVER, "driver.py", "exec")

    def test_stub_script_covers_hello_bash_and_mcp_rules(self):
        script = claude_check.claude_stub_script()
        matches = {r["match"]: r for r in script["rules"]}
        self.assertIn("hello", matches)
        self.assertEqual(matches["run-whoami"]["tool_call"]["name"], "Bash")
        self.assertEqual(
            matches["check-desktop"]["tool_call"]["name"],
            "mcp__crowbar__desktop_context",
        )

    def test_version_at_least_parses_cli_and_semver_strings(self):
        self.assertTrue(claude_check.version_at_least("2.1.337 (Claude Code)"))
        self.assertTrue(claude_check.version_at_least("2.1.285"))
        self.assertTrue(claude_check.version_at_least("2.2.0"))
        self.assertFalse(claude_check.version_at_least("2.1.284 (Claude Code)"))
        self.assertFalse(claude_check.version_at_least("not-a-version"))
        self.assertFalse(claude_check.version_at_least(None))

    def test_inspect_proc_security_verifies_argv_env_and_private_permissions(self):
        clean_cmd = b"claude\x00--print\x00--mcp-config\x00/run/user/1003/crowbar-lever/claude-mcp/m.json\x00"
        clean_env = b"HOME=/home/crowbar\x00ANTHROPIC_BASE_URL=http://127.0.0.1:9999\x00"
        ok, _, mcp_path = claude_check.inspect_proc_security(
            clean_cmd,
            clean_env,
            0o100600,
            parent_mode=0o040700,
            forbidden_secret="SECRET_VAL",
        )
        self.assertTrue(ok)
        self.assertEqual(mcp_path, "/run/user/1003/crowbar-lever/claude-mcp/m.json")

        ok, why, _ = claude_check.inspect_proc_security(
            clean_cmd + b"CROWBAR_MCP_AUTH=abc\x00",
            clean_env,
            0o100600,
        )
        self.assertFalse(ok)
        self.assertIn("argv", why)

        ok, why, _ = claude_check.inspect_proc_security(
            clean_cmd,
            clean_env + b"CROWBAR_MCP_AUTH=secret\x00",
            0o100600,
        )
        self.assertFalse(ok)
        self.assertIn("environ", why)

        ok, why, _ = claude_check.inspect_proc_security(clean_cmd, clean_env, 0o100644)
        self.assertFalse(ok)
        self.assertIn("0600", why)

        ok, why, _ = claude_check.inspect_proc_security(
            clean_cmd, clean_env, 0o100600, parent_mode=0o040755
        )
        self.assertFalse(ok)
        self.assertIn("0700", why)

    def test_verify_turns_report_accepts_clean_run_and_flags_leaks(self):
        base_report = {
            "claude_cli_version": "2.1.337 (Claude Code)",
            "instance": {"id": "claude-code", "state": "signed-in", "version": "2.1.337"},
            "models": [{"id": "sonnet", "name": "Sonnet"}],
            "modes": [{"id": m, "name": m} for m in claude_check.EXPECTED_MODES],
            "hello_turn": {"terminal": "done", "answer": "Hello from claude-opus!"},
            "bash_turn": {
                "terminal": "done",
                "requests": [{"kind": "command", "request": "r1"}],
                "answer": "Ran as (claude-opus): crowbar\n1003",
            },
            "proc_check": {
                "pid": 4242,
                "cmdline_has_auth": False,
                "environ_has_auth": False,
                "mcp_path": "/run/user/1003/crowbar-lever/claude-mcp/m.json",
                "mcp_mode": 0o600,
                "parent_mode": 0o700,
                "cgroup_ok": True,
            },
            "mcp_turn": {
                "terminal": "done",
                "answer": "Desktop: {\"workspace\":1}",
                "requests": [],
                "acts": [{"kind": "read", "title": "crowbar_desktop_context"}],
            },
            "wire_text": '{"event":"act","title":"crowbar_desktop_context"}',
            "settings_sha_before": "abc",
            "settings_sha_after": "abc",
            "settings_unchanged": True,
            "stub_entries": 3,
            "stub_forbidden_hits": 0,
        }
        results = claude_check.verify_turns_report(base_report)
        self.assertEqual(len(results), 9)
        self.assertTrue(all(passed for _, passed, _ in results), results)
        self.assertEqual(results[0][0], "crowbar vendor-apps installed real Claude Code >= 2.1.285")
        too_old = dict(base_report, claude_cli_version="2.1.284 (Claude Code)")
        self.assertFalse(claude_check.verify_turns_report(too_old)[0][1])

        leaked = dict(base_report)
        leaked["wire_text"] = '{"title":"mcp__crowbar__desktop_context"}'
        leaked_results = dict((name, ok) for name, ok, _ in claude_check.verify_turns_report(leaked))
        self.assertFalse(leaked_results["CrowbarOS MCP tool auto-allows without prompt and normalizes to crowbar_*"])

    def test_claude_code_is_installed_first_as_the_person_through_crowbar_vendor_apps(self):
        self.assertEqual(
            claude_check.INSTALL_CLAUDE_CODE,
            "PATH=/home/crowbar/.local/bin:/usr/local/bin:/usr/bin:/bin "
            "/usr/local/bin/crowbar vendor-apps install claude-code",
        )

        class InstallFailed(Exception):
            pass

        class FakeVm:
            work = Path("/nonexistent")

            def __init__(self):
                self.sent = []

            def ssh(self, command, **options):
                self.sent.append((command, options))
                raise InstallFailed

        class FakeLog:
            def log(self, message=""):
                pass

        vm = FakeVm()
        with self.assertRaises(InstallFailed):
            claude_check.run_guest_check(vm, FakeLog())
        command, options = vm.sent[0]
        self.assertEqual(command, "su -s /bin/sh crowbar -c " + shlex.quote(claude_check.INSTALL_CLAUDE_CODE))
        self.assertEqual(options["user"], "root")
        self.assertTrue(options["check"])
        self.assertFalse(any("crowbar-install" in sent for sent, _ in vm.sent))

    def test_no_build_writes_not_evidence_results_and_discards_disk_on_pass(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        work = Path(tmp.name) / "run"
        work.mkdir()

        class FakeVm:
            def __init__(self):
                self.work = work
                self.revision = "abcdef123456"
                self.dirty = False
                self._running = True
                self.discarded = False
                self.stopped = False

            def start(self):
                pass

            def wait_ssh(self):
                pass

            def running(self):
                return self._running

            def stop(self):
                self._running = False
                self.stopped = True

            def discard_disk(self):
                self.discarded = True
                return True

        vm = FakeVm()

        def fake_run_guest(_vm, log):
            log.check("stub check", True, "ok")

        with (
            patch.object(claude_check.void_base, "preflight"),
            patch.object(guest.Guest, "create", return_value=vm),
            patch.object(guest, "build_base", return_value={}),
            patch.object(claude_check, "run_guest_check", side_effect=fake_run_guest),
        ):
            rc = claude_check.main(["--no-build"])

        self.assertEqual(rc, 0)
        self.assertTrue(vm.stopped)
        self.assertTrue(vm.discarded)
        self.assertTrue((work / "results-not-evidence.json").exists())
        self.assertIn("NOT EVIDENCE", (work / "claude.log").read_text())

    def test_failure_keeps_disk_and_writes_failing_results_json(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        work = Path(tmp.name) / "run"
        work.mkdir()

        class FakeVm:
            def __init__(self):
                self.work = work
                self.revision = "abcdef123456"
                self.dirty = False
                self._running = True
                self.discarded = False

            def start(self):
                pass

            def wait_ssh(self):
                pass

            def running(self):
                return self._running

            def stop(self):
                self._running = False

            def discard_disk(self):
                self.discarded = True
                return True

        vm = FakeVm()

        with (
            patch.object(claude_check.void_base, "preflight"),
            patch.object(guest.Guest, "create", return_value=vm),
            patch.object(guest, "build_base", return_value={}),
            patch.object(claude_check, "run_guest_check", side_effect=RuntimeError("boom")),
        ):
            rc = claude_check.main([])

        self.assertEqual(rc, 1)
        self.assertFalse(vm.discarded)
        results = json.loads((work / "results.json").read_text())
        self.assertFalse(results[-1]["passed"])


if __name__ == "__main__":
    unittest.main()
