"""Black-box checks against an isolated Manager and disposable policies."""
import json
import os
from pathlib import Path
import secrets
import uuid
import subprocess
import tempfile
import unittest
from urllib import request, error

BIN = Path(os.environ.get("MANAGER_BIN", "target/debug/soulsteads-agent-manager")).resolve()


class Fleet(unittest.TestCase):
    def setUp(self):
        sandbox = tempfile.TemporaryDirectory()
        self.addCleanup(sandbox.cleanup)
        self.root = Path(sandbox.name)
        self.key = secrets.token_hex(32)
        key = self.root / "key"
        key.write_text(self.key)
        key.chmod(0o600)
        self.policy = self.root / "node.toml"
        (self.root / "config.yaml").write_text("private-marker")
        self.policy.write_text(f"""id='lab'
[[resource]]
id='helper'
kind='hermes'
path='{self.root}'
cli='/usr/bin/true'
""")
        (self.root / "fleet.toml").write_text(f"""[[machine]]
id='lab'
local='{self.policy}'
[[machine]]
id='away'
local='{self.root}/missing'
""")
        self.start()

    def start(self):
        self.proc = subprocess.Popen([BIN, "serve", self.root, "--port", "0"],
                                     stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop)
        self.url = self.proc.stdout.readline().strip()
        self.assertTrue(self.url.startswith("http://127.0.0.1:"), "no manager listener")

    def stop(self):
        self.proc.terminate()
        self.proc.wait(timeout=4)
        self.proc.stdout.close()

    def api(self, path, body=None, key=True, origin=None, expect=200):
        headers = {"Origin": origin or self.url, "Content-Type": "application/json"}
        if key:
            headers["Authorization"] = "Bearer " + self.key
        data = json.dumps(body).encode() if body is not None else None
        try:
            with request.urlopen(request.Request(self.url + path, data, headers), timeout=6) as response:
                self.assertEqual(response.status, expect)
                return json.load(response)
        except error.HTTPError as e:
            e.close()
            self.assertEqual(e.code, expect)

    def test_fleet(self):
        self.api("/api/fleet", key=False, expect=401)
        self.api("/api/fleet", origin="https://example.org", expect=403)
        fleet = self.api("/api/fleet")
        self.assertNotIn("private-marker", json.dumps(fleet))
        self.assertEqual([(m["id"], m["online"]) for m in fleet], [("lab", True), ("away", False)])
        self.assertEqual(fleet[0]["resources"][0]["actions"], ["check"])


    def test_apps(self):
        self.stop()
        with (self.root / "fleet.toml").open("a") as file:
            file.write("""
[[app]]
node='lab'
resource='helper'
name='Agent Chat'
url='http://127.0.0.1:3420/chat'
embed=true
""")
        self.start()
        self.api("/api/apps", key=False, expect=401)
        apps = self.api("/api/apps")
        self.assertEqual(apps[0]["url"], "http://127.0.0.1:3420/chat")
        self.assertTrue(apps[0]["embed"])

    def test_receipts(self):
        target = self.api("/api/fleet")[0]["resources"][0]
        intent = dict(node="lab", id="helper", revision=target["revision"],
                      action="check", ticket=str(uuid.uuid4()))
        self.api("/api/act", intent, key=False, expect=401)
        self.assertEqual(self.api("/api/act", intent)["outcome"], "passed")
        self.stop()
        self.start()
        self.api("/api/act", intent, expect=409)
        self.assertEqual(len(self.api("/api/history")), 1)
        intent.update(ticket=str(uuid.uuid4()), action="stop")
        self.assertEqual(self.api("/api/act", intent)["outcome"], "refused")
        self.assertEqual(self.api("/api/history")[0]["outcome"], "refused")


if __name__ == "__main__":
    unittest.main()
