#!/usr/bin/env python3
"""Create or deactivate throwaway test accounts on a development homeserver.

Accounts are written to a JSON file readable only by you; passwords are random
and never printed. `deactivate` refuses any name that does not carry this
tool's `e2e_` prefix, so it cannot reach a real account by mistake.

    test_account.py create --base http://127.0.0.1:18088 --out ACCOUNTS.json a b c
    test_account.py deactivate --base http://127.0.0.1:18088 --accounts ACCOUNTS.json
"""
import argparse
import http.cookiejar
import json
import os
import secrets
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, ProxyHandler, Request, build_opener

PREFIX = "e2e_"


def session(base):
    jar = http.cookiejar.CookieJar()
    opener = build_opener(ProxyHandler({}), HTTPCookieProcessor(jar))

    def call(path, body):
        for cookie in jar:
            cookie.secure = False  # the loopback front speaks plain HTTP
        request = Request(base + path, data=json.dumps(body).encode(),
                          headers={"Content-Type": "application/json", "Origin": base})
        try:
            with opener.open(request, timeout=30) as reply:
                return json.load(reply)
        except HTTPError as error:
            raise SystemExit(f"{path}: HTTP {error.code}")

    return call


def create(args):
    suffix = secrets.token_hex(3)
    accounts = {}
    for key in args.keys:
        call = session(args.base)
        name = f"{PREFIX}{key}_{suffix}"
        password = "P" + secrets.token_urlsafe(18)
        started = call("/auth/api/v1/auth/register",
                       {"username": name, "password": password, "password_confirm": password})
        registration = started.get("id") or started.get("registration_id")
        call(f"/auth/api/v1/auth/register/{registration}/display-name", {"display_name": f"E2E {key.upper()}"})
        call(f"/auth/api/v1/auth/register/{registration}/finish", {})
        accounts[key] = {"username": name, "password": password}
        print(name)
    descriptor = os.open(args.out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(descriptor, "w") as out:
        json.dump({"base": args.base, "users": accounts}, out, indent=1)


def deactivate(args):
    with open(args.accounts) as source:
        accounts = json.load(source)["users"]
    for key, account in accounts.items():
        if not account["username"].startswith(PREFIX):
            raise SystemExit(f"{key}: not a test account; refusing")
        call = session(args.base)
        call("/auth/api/v1/auth/login", {"username": account["username"], "password": account["password"]})
        reply = call("/auth/api/v1/viewer/deactivate", {"password": account["password"], "hs_erase": False})
        print(account["username"], reply.get("status"))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("create")
    make.add_argument("--base", required=True)
    make.add_argument("--out", required=True)
    make.add_argument("keys", nargs="+", help="short labels, one account each")
    make.set_defaults(run=create)
    drop = commands.add_parser("deactivate")
    drop.add_argument("--base", required=True)
    drop.add_argument("--accounts", required=True)
    drop.set_defaults(run=deactivate)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
