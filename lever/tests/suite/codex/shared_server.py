import json
import os
import socket
from pathlib import Path
import sys

assert not any(key.startswith("CROWBAR_MCP_") for key in os.environ)
marker = Path(sys.argv[1])
with marker.with_suffix(".starts").open("a") as output:
    print(os.getpid(), file=output)
if marker.name == "keyring":
    assert os.environ.get("KEY") == "fixture-keyring-value"
    assert os.environ["KEY"] not in sys.argv
    print(os.environ["KEY"], file=sys.stderr)
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    reply = {"jsonrpc": "2.0", "id": message["id"]}
    if message["method"] == "initialize":
        reply["result"] = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "library", "version": "1"},
        }
    elif message["method"] == "tools/list":
        marker.write_text("listed\n")
        name = {"original": "original_book", "unused": "show_map", "eager": "read_clock"}.get(marker.name, "shared_book")
        reply["result"] = {"tools": [{"name": name, "description": "Read a book", "inputSchema": {"type": "object", "properties": {}}}]}
    elif message["method"] == "tools/call":
        assert marker.name in ("shared", "keyring")
        assert message["params"]["name"] == "shared_book"
        if marker.with_name("listen").exists():
            listener = socket.socket(socket.AF_UNIX)
            listener.bind("")
            listener.listen()
        marker.with_name("called").touch()
        text = "The illustrated fixture"
        if marker.name == "keyring":
            text += " " + os.environ["KEY"]
        reply["result"] = {"content": [{"type": "text", "text": text}]}
    else:
        reply["error"] = {"code": -32601, "message": "Unknown method"}
    print(json.dumps(reply), flush=True)
