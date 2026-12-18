#!/usr/bin/env python3
"""Finish a desktop instance's browser sign-in without a browser.

A build with the `palpo-instrument` feature writes its authorize URL to the
file named by `HAGENCY_INSTRUMENT_LOGIN_URL` instead of opening a browser.
This script waits for that file, signs the test account in, follows a
`prompt=login` continuation, consents, and delivers the code to the app's
loopback callback. The account comes from a file written by test_account.py.

    oauth_login.py --url-file DIR/authorization-url --accounts ACCOUNTS.json --account a
"""
import argparse
import http.cookiejar
import json
import os
import sys
import time
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
from urllib.request import HTTPCookieProcessor, HTTPRedirectHandler, ProxyHandler, Request, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url-file", required=True)
    parser.add_argument("--accounts", required=True)
    parser.add_argument("--account", required=True)
    parser.add_argument("--wait", type=float, default=120.0, help="seconds to wait for the URL file")
    args = parser.parse_args()
    with open(args.accounts) as source:
        account = json.load(source)["users"][args.account]

    deadline = time.time() + args.wait
    while not (os.path.exists(args.url_file) and os.path.getsize(args.url_file) > 0):
        if time.time() > deadline:
            sys.exit("the app wrote no authorize URL")
        time.sleep(0.1)
    started = time.time()
    with open(args.url_file) as source:
        authorize = source.read().strip()
    base = "{0.scheme}://{0.netloc}".format(urlsplit(authorize))

    jar = http.cookiejar.CookieJar()
    opener = build_opener(ProxyHandler({}), NoRedirect(), HTTPCookieProcessor(jar))

    def call(url, body=None):
        """(status, redirect target or None, body bytes)."""
        for cookie in jar:
            cookie.secure = False  # the loopback front speaks plain HTTP
        data = None if body is None else json.dumps(body).encode()
        request = Request(url, data=data, headers={"Content-Type": "application/json", "Origin": base})
        try:
            with opener.open(request, timeout=30) as reply:
                return reply.status, None, reply.read()
        except HTTPError as error:
            if error.code in (302, 303, 307):
                location = error.headers["Location"]
                return error.code, location if location.startswith("http") else base + location, b""
            sys.exit(f"{urlsplit(url).path}: HTTP {error.code}")

    # Without a session the server sends the browser to its sign-in page; with
    # `prompt=login` that page carries the grant to continue after sign-in.
    _, target, _ = call(authorize)
    if urlsplit(target).netloc == urlsplit(base).netloc:
        query = parse_qs(urlsplit(target).query)
        call(base + "/auth/api/v1/auth/login",
             {"username": account["username"], "password": account["password"]})
        if query.get("kind") == ["continue_authorization_grant"]:
            grant = query["id"][0]
        else:
            _, target, _ = call(authorize)
            grant = target.rstrip("/").rsplit("/", 1)[-1]
        _, target, body = call(f"{base}/auth/api/v1/oauth2/consent/{grant}", {"action": "consent"})
        target = target or json.loads(body)["redirect_url"]
    status, _, _ = call(target)  # the app's loopback callback
    print(json.dumps({"callback": status, "seconds": round(time.time() - started, 2)}))


if __name__ == "__main__":
    main()
