import json
import re

import github_wait
import stub_http


def next_part(request):
    if not request.get("tools"):
        return {"text": "Pull request checks"}
    messages = request["contents"]
    said = [part["functionResponse"]["response"].get("output", "").replace("\r\n", "\n")
            for message in messages for part in message["parts"] if "functionResponse" in part]
    call, answer = github_wait.step("antigravity", json.dumps(messages), said, [])
    if not call:
        return {"text": answer}
    name, args = call["name"], call["arguments"]
    if name == "set_wait":
        server = re.search(r"# (crowbar_[0-9a-f]+)", json.dumps(request["systemInstruction"]))
        if not server:
            return {"text": "No Crowbar server offered."}
        args = {"ServerName": server[1], "ToolName": name, "Arguments": args}
        name = "call_mcp_tool"
    return {"functionCall": {"name": name, "args": args}}


class Gemini(stub_http.Handler):
    def do_POST(self):
        part = next_part(json.loads(self.body()))
        result = {"candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
                  "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}}
        self.reply(b"data: " + json.dumps(result).encode() + b"\n\n", "text/event-stream")


stub_http.serve(Gemini, None, ())
