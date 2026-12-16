"""Shared timestamped evidence log and check result recording for the Void lab.

Both `compositor_check.py` and `desktop_session.py` write timestamped evidence
logs and track pass/fail check results through `EvidenceLog`.
"""
import json
from pathlib import Path
import time


class EvidenceLog:
    """Timestamped log file + structured check results for one lab run."""

    def __init__(self, path, separator=" — ", *, echo=True):
        self.echo = echo
        self.path = Path(path)
        self.separator = separator
        self.stream = self.path.open("w", buffering=1)
        self.results = []

    def log(self, message=""):
        line = f"[{time.strftime('%H:%M:%S', time.gmtime())}] {message}"
        if self.echo:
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

    def check(self, name, condition, detail="", fatal=False):
        passed = self.record(name, condition, detail)
        if fatal and not passed:
            raise AssertionError(name)
        return passed

    def failed(self):
        return [row["name"] for row in self.results if not row["passed"]]

    def write_json(self, path):
        Path(path).write_text(json.dumps(self.results, indent=2) + "\n")

    def summary(self, not_evidence=False):
        failed = len(self.failed())
        mark = " (NOT EVIDENCE)" if not_evidence else ""
        return f"RESULT{mark}: {len(self.results) - failed} passed, {failed} failed"

    def close(self):
        self.stream.close()
