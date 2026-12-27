"""Profile negotiation must also work through the local game server."""

import json
import shutil
import tempfile
import threading
import unittest
from contextlib import contextmanager
from functools import partial
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from check_stand import check
from serve import Handler
from web_cache import BUNDLE, GAME_FILES, version_distribution

FEATURES = "delta=2, command_id, error=insufficient_energy"


@contextmanager
def local_server(handler):
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        worker = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02})
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()


class ProxyTests(unittest.TestCase):
    def test_local_release_check_catches_a_stale_api_and_corrupt_resumed_download(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name) / "build"
        root.mkdir()
        for name in GAME_FILES:
            (root / name).write_bytes(b"0123456789")
        (root / "app.js").write_text("const files = __GAME_FILE_MANIFEST__;")
        (root / "index.html").write_text('<meta name="warzone-build" content="__CLIENT_BUILD__">')
        worker = 'const tag = "__BUILD_HASH__"; const files = __PRECACHE_FILES__;'
        identity = {"balance": "a" * 64, "contract": "b" * 64, "scene": "c" * 64}
        version_distribution(root, worker, identity=identity)
        previous = json.loads((root / "version.json").read_bytes())["build"]
        (root / "style.css").write_text("body {}")
        versions = version_distribution(root, worker, identity=identity, soft_update=True)
        build = json.loads((root / "version.json").read_bytes())["build"]
        served = shutil.copytree(root, Path(tmp.name) / "served")
        requests = []

        class Stand(Handler):
            advertised = build

            def log_message(self, *_):
                pass

            def pvp(self):
                candidate = self.headers.get("X-Warzone-Build")
                requests.append((self.command, self.path, candidate, self.headers.get("Cookie")))
                self.send_response(401 if candidate in (build, previous) else 426)
                self.send_header("X-Warzone-Test", "1")
                self.send_header("X-Warzone-Build", self.advertised)
                self.end_headers()

        with local_server(partial(Stand, directory=served)) as server:
            self.assertEqual(check(server.server_port, root, worker), (build, len(versions)))
            self.assertEqual(
                requests,
                [("GET", "/api/pvp/profile", value, None) for value in (None, build, previous)],
            )
            Stand.advertised = previous
            with self.assertRaisesRegex(ValueError, "disagree"):
                check(server.server_port, root, worker)
            Stand.advertised = build
            for name in ("game.data", BUNDLE):
                file = served / name
                original = file.read_bytes()
                file.write_bytes(original[:-1] + b"!")
                with self.assertRaisesRegex(ValueError, "Served bytes differ"):
                    check(server.server_port, root, worker)
                file.write_bytes(original)

    def test_feature_header_and_stand_session_round_trip_together(self):
        requests = []

        class FakeApi(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                requests.append((self.path, self.headers))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("X-Warzone-Profile-Features", FEATURES)
                self.send_header("X-Warzone-Raid-Draft", "2")
                self.send_header("X-Private-Diagnostic", "internal")
                self.send_header("Set-Cookie", "warzone_pvp=new; HttpOnly")
                self.end_headers()
                self.wfile.write(b"{}")

        class Quiet(Handler):
            def log_message(self, *_):
                pass

        with (
            local_server(FakeApi) as api,
            local_server(partial(Quiet, pvp_port=api.server_port)) as proxy,
        ):
            name = f"warzone_pvp_{proxy.server_port}"
            path = "/api/pvp/profile?playing=true"
            client = HTTPConnection(*proxy.server_address, timeout=5)
            self.addCleanup(client.close)
            client.request(
                "GET",
                path,
                headers={
                    "Cookie": f"warzone_pvp=old; {name}=local; unrelated=foreign",
                    "X-Warzone-Build": "example",
                    "X-Warzone-Request-Id": "123",
                    "X-Warzone-Profile-Features": "client",
                },
            )
            response = client.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(response.read(), b"{}")
            self.assertEqual(response.headers["X-Warzone-Profile-Features"], FEATURES)
            self.assertEqual(response.headers["X-Warzone-Raid-Draft"], "2")
            self.assertEqual(response.headers["Set-Cookie"], f"{name}=new; HttpOnly")
            self.assertNotIn("X-Private-Diagnostic", response.headers)
            [(received, request)] = requests
            self.assertEqual(received, path)
            self.assertEqual(request["Cookie"], "warzone_pvp=local")
            self.assertEqual(request["X-Warzone-Build"], "example")
            self.assertEqual(request["X-Warzone-Request-Id"], "123")
            self.assertNotIn("X-Warzone-Profile-Features", request)
