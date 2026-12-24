"""Fake of the Discord REST API the dashboard calls, so the e2e run needs no token.
Point the dashboard at it with DISCORD_API_BASE=http://127.0.0.1:9100. Stdlib only.
The rules and the state live in strict/; here stand the two servers and the users of the browser
sweep. The OAuth code picks the user: `x` is the guild owner, the others test lower access levels."""
import sys

import mock_github
from strict.guild import Guild
from strict.rules import CATEGORY
from strict.server import World, serve

USER = {"id": "200000000000000001", "username": "e2e-owner"}
# code -> (user, role ids). Roles 4000000000000000xx get permits in tests/e2e/levels.sql.
USERS = {
    "x": (USER, []),
    "eo": ({"id": "200000000000000002", "username": "e2e-extra-owner"}, []),
    "ta": ({"id": "200000000000000003", "username": "e2e-trusted-admin"}, []),
    "editor": ({"id": "200000000000000004", "username": "e2e-editor"}, ["400000000000000001"]),
    "viewer": ({"id": "200000000000000005", "username": "e2e-viewer"}, ["400000000000000002"]),
    "cases": ({"id": "200000000000000006", "username": "e2e-cases"}, ["400000000000000003"]),
    "none": ({"id": "200000000000000007", "username": "e2e-none"}, []),
}
ROLES = [
    {"id": "400000000000000001", "name": "Editors", "position": 3},
    {"id": "400000000000000002", "name": "Viewers", "position": 2},
    {"id": "400000000000000003", "name": "Case staff", "position": 1},
    # Harmless roles a Reaction roles menu may offer, Brim's own role above them, and one above Brim.
    {"id": "400000000000000004", "name": "Gamer", "position": 4},
    {"id": "400000000000000005", "name": "Artist", "position": 5},
    # Discord marks the role of a bot as managed and names the bot in its tags.
    {"id": "400000000000000009", "name": "Brim", "position": 10, "managed": True, "tags": {"bot_id": "1"}},
    {"id": "400000000000000008", "name": "Boss", "position": 11},
]
STAFF = {"200000000000000001", "200000000000000002", "200000000000000003"}
BOT_MEMBER = {"user": {"id": "1", "username": "Brim", "bot": True}, "roles": ["400000000000000009"],
              # the Raider List report checks how long the bot has been in the server
              "joined_at": "2026-01-01T00:00:00+00:00"}
made = iter(range(600000000000000001, 700000000000000000))


class Sweep(Guild):
    """A server of the browser sweep: loose (see Guild), with members that carry only what the pages read."""

    def __init__(self, gid, name):
        super().__init__(gid, USER["id"], lambda: next(made), name, everyone=0, loose=True)
        self.top_role = "400000000000000009"
        self.info["verification_level"] = 0
        for r in ROLES:
            self.add_role(r["id"], **{k: v for k, v in r.items() if k != "id"})
        # Brim may post here (View Channel, Send Messages, Embed Links for its own member)
        self.add_channel("general", cid=300000000000000001, position=0,
                         permission_overwrites=[{"id": "1", "type": 1, "allow": "19456", "deny": "0"}])
        # a public category the log setup reuses; it must turn private
        self.add_channel("Logs", CATEGORY, 300000000000000002, position=1)
        self.emojis = [{"id": "400000000000000001", "name": "tb_wave", "animated": False}]
        self.members = [{"user": u, "roles": list(r)} for u, r in USERS.values()]

    def member(self, uid):
        if uid in ("1", "@me"):
            return BOT_MEMBER
        return next((m for m in self.members if m["user"]["id"] == uid), None) or {"user": {"id": uid, "username": f"user{uid[-2:]}"}, "roles": []}

    def make_role(self, b):
        code, r = super().make_role(b)
        # Staff hold a made role named "Staff", so the Staff role reads as live.
        for m in self.members if r["name"] == "Staff" else []:
            if m["user"]["id"] in STAFF:
                m["roles"].append(r["id"])
        return code, r


def others(method, path, body):
    """What the sweep asks for outside its servers' state; every write is taken."""
    parts = path.strip("/").split("/")
    match (method, *parts):
        case ("GET", "github", *rest):
            return mock_github.get("/".join(rest))
        case ("GET", "users", u):
            return 200, next((x for x, _ in USERS.values() if x["id"] == u), {"id": u, "username": f"user{u[-2:]}"})
        case ("GET", "applications", _, "emojis"):
            return 200, {"items": [{"id": "700000000000000001", "name": "docs", "animated": False}, {"id": "700000000000000002", "name": "star", "animated": False}]}
        case ("GET", "channels", c):
            return 200, {"id": c, "guild_id": "100000000000000001", "type": 0}
        case ("GET", "channels", c, "messages", m):
            # a member's message a trigger answers: still there
            return 200, {"id": m, "channel_id": c}
        case ("POST", "channels", _, "webhooks"):
            return 200, {"id": "500000000000000001", "token": "mock-webhook-token"}
        case ("POST", "channels", _, "messages") | ("POST", "webhooks", *_):
            # Each posted message its own id, as in Discord: a delete of one copy must not match a newer copy.
            return 200, {"id": str(next(made))}
        case ("DELETE", *_):
            return 204, None
        case ("GET", *_):
            return None
    return 200, {"id": "1"}


if __name__ == "__main__":
    # The port is the first argument (9100 by default): run.sh starts a second mock for the matrix.
    sweep = [Sweep("100000000000000001", "E2E Server"), Sweep("100000000000000002", "Second Server")]
    serve(World(sweep, {code: u for code, (u, _) in USERS.items()}, others), int(sys.argv[1]) if len(sys.argv) > 1 else 9100)
