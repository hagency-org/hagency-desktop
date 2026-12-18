#!/usr/bin/env python3
"""Loopback front for a development homeserver that only accepts its public origin.

The server answers `native_origin_required` to a client that reaches it through
127.0.0.1. This front forwards to the upstream address, tells the server the
request came through `--public-origin`, and rewrites that origin in replies to
its own loopback address, so a desktop instance on the same machine signs in and
syncs without the slow public path. Test use only: it trusts 127.0.0.1.

    origin_proxy.py --upstream 127.0.0.1:8088 --public-origin https://dev.example.net --port 18088
"""
import argparse
import http.client
import http.server
import socketserver
from urllib.parse import urlsplit

# Hop-by-hop and length headers are recomputed for the rewritten body.
SKIP = {"connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade",
        "te", "trailer", "host", "accept-encoding", "content-length"}
TEXT = ("json", "text", "javascript")


def handler(upstream, public, local):
    host = urlsplit(public).netloc
    pub, loc = public.encode(), local.encode()
    pub_esc, loc_esc = pub.replace(b"/", b"\\/"), loc.replace(b"/", b"\\/")

    class Front(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def forward(self):
            size = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(size) if size else None
            if body:
                body = body.replace(loc, pub)
            headers = {k: v for k, v in self.headers.items() if k.lower() not in SKIP}
            headers.update({"Host": host, "X-Forwarded-Proto": urlsplit(public).scheme,
                            "X-Forwarded-Host": host, "X-Forwarded-For": "127.0.0.1"})
            if "Origin" in headers:
                headers["Origin"] = headers["Origin"].replace(local, public)
            conn = http.client.HTTPConnection(*upstream, timeout=300)
            try:
                conn.request(self.command, self.path, body=body, headers=headers)
                reply = conn.getresponse()
                data = reply.read()
            finally:
                conn.close()
            if any(kind in (reply.getheader("Content-Type") or "") for kind in TEXT):
                data = data.replace(pub, loc).replace(pub_esc, loc_esc)
            self.send_response(reply.status, reply.reason)
            for key, value in reply.getheaders():
                if key.lower() in SKIP or key.lower() == "content-encoding":
                    continue
                if key.lower() == "location":
                    value = value.replace(public, local)
                self.send_header(key, value)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_OPTIONS = do_HEAD = forward

    return Front


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--upstream", required=True, help="host:port the server listens on")
    parser.add_argument("--public-origin", required=True, help="origin the server expects, e.g. https://dev.example.net")
    parser.add_argument("--port", type=int, default=18088, help="loopback port to listen on")
    args = parser.parse_args()
    up_host, _, up_port = args.upstream.rpartition(":")
    public = args.public_origin.rstrip("/")
    local = f"http://127.0.0.1:{args.port}"
    Server(("127.0.0.1", args.port), handler((up_host, int(up_port)), public, local)).serve_forever()


if __name__ == "__main__":
    main()
