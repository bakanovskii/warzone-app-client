#!/usr/bin/env python3
"""Serve the web distribution locally. Phones need HTTPS for PWA and saves."""

import argparse
import ssl
from functools import partial
from http.client import HTTPConnection, HTTPException
from http.server import ThreadingHTTPServer
from pathlib import Path

from range_http import RangeRequestHandler


class Handler(RangeRequestHandler):
    extensions_map = {
        **RangeRequestHandler.extensions_map,
        ".wasm": "application/wasm",
        ".webmanifest": "application/manifest+json",
    }

    def __init__(self, *args, pvp_port=None, **kwargs):
        self.pvp_port = pvp_port
        super().__init__(*args, **kwargs)

    def log_request(self, code="-", size="-"):
        # The Mini App launch query carries a short-lived sign-in proof.
        self.log_message("%s %s %s %s", self.command, self.path.partition("?")[0], code, size)

    def end_headers(self):
        self.send_header("Cache-Control", "no-cache")
        super().end_headers()

    def do_GET(self):
        if self.path.startswith("/api/pvp/"):
            self.pvp()
        else:
            super().do_GET()

    def do_POST(self):
        self.pvp()

    def do_PUT(self):
        self.pvp()

    def pvp(self):
        if self.pvp_port is None or not self.path.startswith("/api/pvp/"):
            self.send_error(404)
            return
        length = self.headers.get("Content-Length", "0")
        if not length.isascii() or not length.isdecimal() or len(length) > 5 or int(length) > 32768:
            self.send_error(413)
            return
        # Browser cookies share a host across ports. Only forward this stand's session.
        session_name = f"warzone_pvp_{self.server.server_port}"
        cookies = {}
        for part in self.headers.get("Cookie", "").split(";"):
            name, sep, value = part.strip().partition("=")
            if sep:
                cookies[name] = value
        # Older browsers may still have the single pre-isolation session cookie.
        session = cookies.get(session_name, cookies.get("warzone_pvp"))
        forwarded = [
            "Content-Type",
            "Authorization",
            "X-Warzone-Build",
            "X-Warzone-Land-Pricing",
            "X-Warzone-Request-Id",
        ]
        if self.path.partition("?")[0] == "/api/pvp/telegram/webhook":
            forwarded.append("X-Telegram-Bot-Api-Secret-Token")
        headers = {key: self.headers[key] for key in forwarded if key in self.headers}
        if session and "Authorization" not in headers:
            headers["Cookie"] = f"warzone_pvp={session}"
        connection = HTTPConnection("127.0.0.1", self.pvp_port, timeout=12)
        try:
            connection.request(self.command, self.path, self.rfile.read(int(length)), headers)
            response = connection.getresponse()
            body = response.read()
        except (OSError, HTTPException):
            self.send_error(502)
            return
        finally:
            connection.close()
        self.send_response(response.status)
        for key, value in response.getheaders():
            if key.lower() == "set-cookie" and value.startswith("warzone_pvp="):
                value = session_name + value[len("warzone_pvp") :]
            if key.lower() in {
                "set-cookie",
                "content-type",
                "cache-control",
                "server-timing",
                "x-warzone-build",
                "x-warzone-test",
                "x-warzone-raid-draft",
                "x-warzone-profile-features",
                "x-warzone-preview",
            }:
                self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bind", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--cert", type=Path)
    parser.add_argument("--key", type=Path)
    parser.add_argument("--pvp-port", type=int, help="Proxy PvP requests to a local test API")
    args = parser.parse_args()
    if bool(args.cert) != bool(args.key):
        parser.error("--cert and --key must be supplied together")
    root = Path(__file__).resolve().parents[2] / "web/dist"
    if not (root / "game.wasm").is_file():
        parser.error("First run python3 tools/build/build.py --web")

    handler = partial(Handler, directory=root, pvp_port=args.pvp_port)
    with ThreadingHTTPServer((args.bind, args.port), handler) as server:
        if args.cert:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(args.cert, args.key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
        print(f"{'https' if args.cert else 'http'}://{args.bind}:{server.server_port}", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
