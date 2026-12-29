import json
from pathlib import Path
import signal
import subprocess
import sys
import time

def timeout(_signal, _frame):
    raise TimeoutError("Waiting for Antigravity to list the tools")


signal.signal(signal.SIGALRM, timeout)
signal.alarm(30)
home = Path.cwd()
shared = json.load(sys.stdin)
control = home / ".gemini/antigravity-cli"
control.mkdir(parents=True)
(control / "settings.json").write_text(json.dumps({"modelProvider": "gemini"}))
config = home / ".gemini/config/mcp_config.json"
config.parent.mkdir()
server = {"command": "/usr/bin/python3", "args": [str(Path(__file__).with_name("shared_server.py")), str(home / "original")]}
before = json.dumps({"mcpServers": {"books": server}})
config.write_text(before)
work = home / "project"
work.mkdir()
cli = subprocess.Popen([sys.argv[1], "acp"], cwd=work, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                       stderr=subprocess.DEVNULL, text=True)


def send(number, method, params):
    print(json.dumps({"jsonrpc": "2.0", "id": number, "method": method, "params": params}), file=cli.stdin, flush=True)
    for line in cli.stdout:
        value = json.loads(line)
        if value.get("id") == number:
            assert "result" in value, method
            return
    raise RuntimeError(method)


try:
    send(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}})
    send(2, "session/new", {"cwd": str(work), "mcpServers": shared})
    while not all((home / marker).exists() for marker in ("shared", "original")):
        time.sleep(0.01)
    assert config.read_text() == before
finally:
    cli.kill()
    cli.wait()
