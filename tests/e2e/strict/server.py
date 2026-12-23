"""The HTTP side: Discord's routes over the guilds of `World`, and the control endpoints for tests
under `/_strict/` (see `control`)."""
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qsl, urlsplit

from . import rules as R
from .guild import BOT
from .limits import Faults, Limits
from .worlds import make


class World:
    """All state of one mock. `fallback(method, path, body)` answers what no guild answers; the
    browser sweep has one, a test world has none and gets a loud 404."""

    def __init__(self, guilds=(), users=None, fallback=None):
        self.lock = threading.RLock()
        self.guilds = {g.id: g for g in guilds}
        self.users = users or {}  # login code -> user
        self.fallback = fallback
        self.limits, self.faults = Limits(), Faults()
        self.calls = []  # every call: method, path, query, body, status, code, at
        self.sent = []  # every write, as the browser sweep reads it
        self.missing = set()  # calls the mock has no answer for, printed to help extend it
        self.started = time.monotonic()

    def guild_of(self, parts):
        if parts[:1] == ["guilds"] and len(parts) > 1:
            if parts[1] in self.guilds:
                return self.guilds[parts[1]]
            raise R.unknown("guild")
        if parts[:1] == ["channels"] and len(parts) > 1:
            for g in self.guilds.values():
                if any(c["id"] == parts[1] for c in g.channels):
                    return g
        return None

    def route(self, method, path, q, body):
        """(status, body) from the guild the path names, else from the routes with no guild."""
        parts = path.strip("/").split("/")
        g = self.guild_of(parts)
        out = g.answer(method, parts, q, body) if g else self.outside(method, parts, body)
        if out is None and self.fallback:
            out = self.fallback(method, path, body)
        if out is None:
            if parts[0] == "channels":
                raise R.unknown("channel")
            self.missing.add(f"{method} {path}")
            print(f"mock: no answer for {method} {path}", file=sys.stderr)
            raise R.Refused(404, 0, "404: Not Found")
        return out

    def outside(self, method, parts, body):
        match (method, *parts):
            case ("GET", "users", "@me"):
                return 200, BOT
            case ("GET", "users", "@me", "guilds"):
                return 200, [{k: g.info[k] for k in ("id", "name", "icon")} for g in self.guilds.values()]
            case ("GET", "applications", "@me"):
                owner = next(iter(self.guilds.values())).owner if self.guilds else "0"
                return 200, {"id": BOT["id"], "owner": self.users.get("x") or {"id": owner, "username": "owner"}}
            case ("GET", "applications", _, "emojis") if not self.fallback:
                return 200, {"items": []}
            case ("GET", "users", u) if not self.fallback:
                for g in self.guilds.values():
                    for m in g.members:
                        if m["user"]["id"] == u:
                            return 200, m["user"]
                raise R.unknown("user")
            case ("POST", "users", "@me", "channels") if not self.fallback:
                # A DM channel: messages to it are taken as they are.
                return 200, {"id": str(9 * 10**17 + int(body["recipient_id"]) % 10**17), "type": 1, "recipients": [{"id": str(body["recipient_id"])}]}
            case ("POST", "channels", c, "messages") if not self.fallback and c.startswith("9") and len(c) == 18:
                return 200, {**body, "id": str(time.time_ns()), "channel_id": c}
            case ("DELETE", "webhooks", w) if not self.fallback:
                for g in self.guilds.values():
                    if any(x["id"] == w for x in g.webhooks):
                        g.need("MANAGE_WEBHOOKS")
                        g.webhooks[:] = [x for x in g.webhooks if x["id"] != w]
                        return 204, None
                raise R.unknown("webhook")
            case ("POST", "webhooks", w, token) if not self.fallback:
                if not any(x["id"] == w and x["token"] == token for g in self.guilds.values() for x in g.webhooks):
                    raise R.unknown("webhook")
                return 200, {**(body or {}), "id": str(time.time_ns()), "webhook_id": w}
        return None

    def control(self, method, what, b):
        """The control endpoints. `POST world` replaces all guilds with a ready one (`"add": true` keeps
        them) and answers its picture; `GET state` gives the whole state; `POST as_owner` carries out one
        call with the owner's rights; `POST switch` turns 2FA on or off; `POST limits` and `POST faults`
        (see limits.py) replace what is set; `GET calls` is the log, `DELETE calls` empties it."""
        match (method, what):
            case ("POST", "world"):
                g = make(b)
                if not b.get("add"):
                    self.guilds.clear()
                    self.users, self.fallback = {}, None
                self.guilds[g.id] = g
                return 200, self.picture(g)
            case ("GET", "state"):
                return 200, {i: self.picture(g) for i, g in self.guilds.items()}
            case ("POST", "as_owner"):
                parts = b["path"].strip("/").split("/")
                g = self.guild_of(parts)
                if g is None:
                    raise R.unknown("channel")
                g.god = True
                try:
                    return g.answer(b["method"], parts, {}, b.get("body"))
                finally:
                    g.god = False
            case ("POST", "switch"):
                for g in self.guilds.values():
                    g.twofa = bool(b["twofa"])
                    g.info["mfa_level"] = int(g.twofa)
                return 204, None
            case ("POST", "limits"):
                self.limits.set(b)
                return 204, None
            case ("POST", "faults"):
                self.faults.set(b)
                return 204, None
            case ("GET", "calls"):
                return 200, self.calls
            case ("DELETE", "calls"):
                self.calls.clear()
                self.sent.clear()
                return 204, None
        return 404, {"message": f"no control {method} {what}", "code": 0}

    @staticmethod
    def picture(g):
        return {"id": g.id, "info": g.info, "roles": g.roles, "channels": g.channels, "members": g.members,
                "automod": g.automod, "bot_role": next((r["id"] for r in g.roles if r.get("tags", {}).get("bot_id") == BOT["id"]), g.top_role)}


def handler(world):
    class H(BaseHTTPRequestHandler):
        def reply(self, body, code=200, headers=None):
            data = b"" if body is None else body if isinstance(body, bytes) else json.dumps(body).encode()
            self.send_response(code)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            if code != 204:
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def handle_any(self):
            method, url = self.command, urlsplit(self.path)
            raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            path, q = url.path, dict(parse_qsl(url.query))
            try:
                body = json.loads(raw) if raw else None
            except ValueError:
                body = None  # a form, or a multipart upload
            if path.startswith("/_strict/"):
                with world.lock:
                    try:
                        code, out = world.control(method, path.removeprefix("/_strict/"), body)
                    except R.Refused as e:
                        code, out = e.status, e.body
                    out = None if out is None else json.dumps(out).encode()
                return self.reply(out, code)
            if method == "GET" and path in ("/sent", "/missing"):
                with world.lock:
                    return self.reply(world.sent if path == "/sent" else sorted(world.missing))
            if path == "/oauth2/token":
                code = dict(parse_qsl(raw.decode())).get("code", "x")
                # A code with a server id (`x.100000000000000002`) answers an invite: Brim was added there.
                code, _, added = code.partition(".")
                return self.reply({"access_token": f"mock-{code}", **({"guild": {"id": added}} if added else {})})
            auth = self.headers.get("Authorization") or ""
            if path == "/users/@me" and auth.startswith("Bearer"):
                u = world.users.get(auth.removeprefix("Bearer mock-"))
                # An unknown token must not log in as the owner.
                return self.reply(u) if u else self.reply({"message": "401: Unauthorized", "code": 0}, 401)
            self.call(method, path, q, body, raw, url.query)

        def call(self, method, path, q, body, raw, query):
            entry = {"method": method, "path": path, "query": query, "body": body, "status": None, "code": None}
            with world.lock:
                entry["at"] = round(time.monotonic() - world.started, 3)
                world.calls.append(entry)
                if method != "GET":
                    s = {"path": self.path, "method": method}
                    world.sent.append(s if method == "DELETE" else {**s, "body": raw.decode(errors="replace")})
                headers, out = world.limits.check(method, path)
                fault = None if out else world.faults.hit(method, path)
                code = 429
                if out is None:
                    failed = fault is not None and fault.get("status")
                    if fault is None or not (failed or fault.get("drop")) or fault.get("after"):
                        try:
                            code, out = world.route(method, path, q, body)
                        except R.Refused as e:
                            code, out = e.status, e.body
                    if failed:
                        code, out = fault["status"], {"message": fault.get("message", "Internal Server Error"), "code": fault.get("code", 0)}
                gone = fault is not None and fault.get("drop")
                entry.update(status=None if gone else code, code=out.get("code") if isinstance(out, dict) and code >= 400 else None)
                # As bytes while the lock holds: another call may change the same objects.
                data = None if out is None else json.dumps(out).encode()
            if fault and fault.get("delay"):
                time.sleep(fault["delay"])
            if gone:
                self.close_connection = True
                return
            try:
                self.reply(data, code, headers)
            except (BrokenPipeError, ConnectionResetError):
                pass  # the caller gave up on a slow answer

        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = handle_any

        def log_message(self, *a):
            pass

    return H


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128


def serve(world, port):
    """Port 0 takes a free one, prints it, and ends when stdin closes: a test that dies leaves no mock."""
    s = Server(("127.0.0.1", port), handler(world))
    if port == 0:
        print(s.server_address[1], flush=True)

        def watch():
            sys.stdin.read()
            s.shutdown()

        threading.Thread(target=watch, daemon=True).start()
    s.serve_forever()
