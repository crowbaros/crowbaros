"""Shared timestamped evidence log and check result recording for the Void lab.

Both `compositor_check.py` and `desktop_session.py` write timestamped evidence
logs and track pass/fail check results through `EvidenceLog`.
"""
import json
from pathlib import Path
import time


class EvidenceLog:
    """Timestamped log file + structured check results for one lab run."""

    def __init__(self, path, separator=" — "):
        self.path = Path(path)
        self.separator = separator
        self.stream = self.path.open("w", buffering=1)
        self.results = []

    def log(self, message=""):
        line = f"[{time.strftime('%H:%M:%S', time.gmtime())}] {message}"
        print(line, flush=True)
        self.stream.write(line + "\n")
        self.stream.flush()

    def record(self, name, condition, detail=""):
        passed = bool(condition)
        detail = str(detail) if detail else ""
        self.results.append({"name": name, "passed": passed, "detail": detail})
        suffix = f"{self.separator}{detail}" if detail else ""
        self.log(f"{'PASS' if passed else 'FAIL'}: {name}{suffix}")
        return passed

    def skip(self, name, reason):
        """A check that did not run where this run ran, and why: neither a
        pass nor a failure. Its row's `passed` is `None`, and `skipped` true."""
        if not reason:
            raise ValueError(f"a skip of {name!r} needs its reason")
        self.results.append({"name": name, "passed": None, "detail": str(reason), "skipped": True})
        self.log(f"SKIP: {name}{self.separator}{reason}")

    def check(self, name, condition, detail="", fatal=False):
        passed = self.record(name, condition, detail)
        if fatal and not passed:
            raise AssertionError(name)
        return passed

    def failed(self):
        return [row["name"] for row in self.results if row["passed"] is False]

    def write_json(self, path):
        Path(path).write_text(json.dumps(self.results, indent=2) + "\n")

    def summary(self, not_evidence=False):
        failed = len(self.failed())
        passed = sum(row["passed"] is True for row in self.results)
        skipped = len(self.results) - passed - failed
        mark = " (NOT EVIDENCE)" if not_evidence else ""
        return f"RESULT{mark}: {passed} passed, {failed} failed" + (f", {skipped} skipped" if skipped else "")

    def close(self):
        self.stream.close()
