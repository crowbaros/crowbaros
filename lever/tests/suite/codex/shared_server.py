import json
import os
from pathlib import Path
import sys

assert not any(key.startswith("CROWBAR_MCP_") for key in os.environ)
marker = Path(sys.argv[1])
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
        name = "original_book" if marker.name == "original" else "shared_book"
        reply["result"] = {"tools": [{"name": name, "description": "Read a book", "inputSchema": {"type": "object", "properties": {}}}]}
    elif message["method"] == "tools/call":
        assert marker.name == "shared"
        assert message["params"]["name"] == "shared_book"
        reply["result"] = {"content": [{"type": "text", "text": "The illustrated fixture"}]}
    else:
        reply["error"] = {"code": -32601, "message": "Unknown method"}
    print(json.dumps(reply), flush=True)
