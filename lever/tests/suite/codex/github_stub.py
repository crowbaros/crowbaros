import json
from pathlib import Path
import sys

import stub_http


WORK = Path(sys.argv[1])


class GitHub(stub_http.Handler):
    def do_POST(self):
        request = json.loads(self.body())
        if self.path != "/graphql" or request.get("variables") != {"owner": "example", "repo": "book", "pr_number": 42}:
            return self.send_error(404)
        snapshot = (WORK / "snapshot").read_text()
        with (WORK / "reads").open("a") as reads:
            reads.write(snapshot)
        pr = json.loads(snapshot)
        for field in ("comments", "reviews"):
            pr[field] = {"nodes": pr[field]}
        rollup = {"contexts": {"nodes": pr["statusCheckRollup"]}}
        pr["statusCheckRollup"] = {"nodes": [{"commit": {"statusCheckRollup": rollup}}]}
        self.reply(json.dumps({"data": {"repository": {"pullRequest": pr}}}).encode())


stub_http.serve(GitHub, WORK, ("api.github.com",))
