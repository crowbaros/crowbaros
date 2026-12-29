import json
import re
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def reply(request):
    for message in request.get("contents", []):
        for part in message.get("parts", []):
            if "functionResponse" in part:
                result = part["functionResponse"]["response"]
                return {"text": "shared_book " + json.dumps(result)}
    instruction = json.dumps(request.get("systemInstruction"))
    server = re.search(r"lever_books_[a-f0-9]{12}", instruction)
    if server and any(fn["name"] == "call_mcp_tool" for tool in request.get("tools", [])
                      for fn in tool.get("functionDeclarations", [])):
        args = {"ServerName": server.group(), "ToolName": "shared_book", "Arguments": {}}
        return {"functionCall": {"name": "call_mcp_tool", "args": args}}
    return {"text": "Read a book"}


class Endpoint(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        content = {"role": "model", "parts": [reply(request)]}
        data = {"candidates": [{"content": content, "finishReason": "STOP"}]}
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(("data: " + json.dumps(data) + "\n\n").encode())


with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as server:
    print(server.server_port, flush=True)
    server.serve_forever()
