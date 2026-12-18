# Signed-in desktop checks against a development homeserver

These tools let you run several isolated desktop instances under the Makepad
JIT and sign them in to a development homeserver, with no browser and no real
account. They need only the Python 3 standard library.

| Tool | What it does |
|---|---|
| `origin_proxy.py` | A loopback front for a server that accepts only its public origin. |
| `test_account.py` | Creates or deactivates throwaway `e2e_` accounts. |
| `run_instance.sh` | Starts one hidden JIT instance with its own profile. |
| `oauth_login.py` | Completes that instance's browser sign-in without a browser. |

## Safety

- Each instance gets its own `HAGENCY_DESKTOP_DATA_DIR` and
  `HAGENCY_OWNER_DAEMON_HOME`. The default data directory, the default
  owner-daemon home and an installed Hagency Desktop are never touched.
- Instances keep their saved sign-in in private files inside their own data
  directory (`HAGENCY_NATIVE_CREDENTIAL_IO=development-files`), not in the
  login keychain.
- Never use hosting Setup from a test instance: Setup replaces the
  owner-daemon LaunchAgent.
- `test_account.py` writes passwords only to a file readable by you
  (mode 0600), never prints them, and `deactivate` refuses any name without
  the `e2e_` prefix.
- Run one JIT process at a time on a shared machine (see `.jit/NOTES.md`).

## Walkthrough

```bash
export MAKEPAD=/path/to/makepad          # a runner matching .jit/sources.lock
WORK=$(mktemp -d /tmp/hagency-e2e.XXXX)   # everything below lives here

# 1. If the server rejects 127.0.0.1 with `native_origin_required`, put the
#    loopback front in front of it.
tools/hagency/e2e/origin_proxy.py --upstream 127.0.0.1:8088 \
  --public-origin https://dev.example.net --port 18088 &
echo $! > "$WORK/proxy.pid"

# 2. Create test accounts a and b.
tools/hagency/e2e/test_account.py create --base http://127.0.0.1:18088 \
  --out "$WORK/accounts.json" a b

# 3. Start an instance. It writes its authorize URL to DIR/authorization-url.
#    Optionally set HAGENCY_NATIVE_HELPER and RINX_OCTOS_BIN to existing
#    helper binaries, for example from an installed Hagency Desktop.app.
tools/hagency/e2e/run_instance.sh "$WORK/A"

# 4. In the app, enter http://127.0.0.1:18088 and choose Continue in browser,
#    for example with `makepad inspect $(cat "$WORK/A/runner.pid") ui` and its
#    actions. Then sign account a in:
tools/hagency/e2e/oauth_login.py --url-file "$WORK/A/authorization-url" \
  --accounts "$WORK/accounts.json" --account a

# 5. Restart a signed-in instance on the same profile with `keep`.
"$MAKEPAD" inspect "$(cat "$WORK/A/runner.pid")" quit
tools/hagency/e2e/run_instance.sh "$WORK/A" keep
```

The instance's output is appended to `DIR/run.log`.

## Cleaning up

```bash
"$MAKEPAD" inspect "$(cat "$WORK/A/runner.pid")" quit
tools/hagency/e2e/test_account.py deactivate --base http://127.0.0.1:18088 \
  --accounts "$WORK/accounts.json"
kill "$(cat "$WORK/proxy.pid")"
rm -rf "$WORK"
```

Rooms and messages the accounts created stay on the server.
