import functools
import http.client
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path

from range_http import RangeRequestHandler


class RangeTests(unittest.TestCase):
    def test_ranges_head_suffix_validation_and_full_fallback(self):
        class Quiet(RangeRequestHandler):
            def log_message(self, *_):
                pass

        with tempfile.TemporaryDirectory() as directory:
            Path(directory, "game.data").write_bytes(b"0123456789")
            server = ThreadingHTTPServer(
                ("127.0.0.1", 0), functools.partial(Quiet, directory=directory)
            )
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                for method, headers, status, body in [
                    ("GET", {"Range": "bytes=3-6"}, 206, b"3456"),
                    ("GET", {"Range": "bytes=8-"}, 206, b"89"),
                    ("GET", {"Range": "bytes=-3"}, 206, b"789"),
                    ("HEAD", {"Range": "bytes=3-6"}, 206, b""),
                    ("GET", {"Range": "bytes=99-"}, 416, b""),
                    ("GET", {"Range": "bytes=3-6", "If-Range": '"old"'}, 200, b"0123456789"),
                    ("GET", {}, 200, b"0123456789"),
                ]:
                    connection = http.client.HTTPConnection(*server.server_address, timeout=5)
                    connection.request(method, "/game.data?v=version", headers=headers)
                    response = connection.getresponse()
                    self.assertEqual(response.status, status)
                    self.assertEqual(response.read(), body)
                    self.assertEqual(response.headers["Accept-Ranges"], "bytes")
                    if method == "GET" and status == 206:
                        self.assertEqual(int(response.headers["Content-Length"]), len(body))
                    connection.close()
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
