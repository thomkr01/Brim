"""Tests of the strict mock itself, over HTTP. Run: python3 -m unittest discover -s tests/e2e/strict -t tests/e2e"""
import http.client
import json
import threading
import time
import unittest

from strict import rules as R
from strict.server import Server, World, handler

G = "4200000001"


class Strict(unittest.TestCase):
    def setUp(self):
        self.server = Server(("127.0.0.1", 0), handler(World()))
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def ask(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.server.server_address[1], timeout=10)
        c.request(method, path, None if body is None else json.dumps(body), {"Authorization": "Bot x", "Content-Type": "application/json"})
        r = c.getresponse()
        data = r.read()
        c.close()
        self.headers = r.headers
        return r.status, json.loads(data) if data else None

    def world(self, name, **more):
        code, w = self.ask("POST", "/_strict/world", {"world": name, "guild": G, "owner": 7, **more})
        self.assertEqual(code, 200)
        return w

    def owner(self, method, path, body=None):
        code, out = self.ask("POST", "/_strict/as_owner", {"method": method, "path": path, "body": body})
        self.assertLess(code, 300, out)
        return out

    def ok(self, method, path, body=None):
        code, out = self.ask(method, path, body)
        self.assertLess(code, 300, out)
        return out

    def refused(self, status, code, method, path, body=None):
        before = self.ask("GET", "/_strict/state")
        got, out = self.ask(method, path, body)
        self.assertEqual((got, out and out.get("code")), (status, code), out)
        self.assertTrue(out["message"])
        self.assertEqual(self.ask("GET", "/_strict/state"), before, "a refused call changed something")
        return out

    def named(self, w, name, what="roles"):
        return next(x for x in w[what] if x["name"] == name)["id"]

    # Roles

    def test_a_role_without_permissions_copies_everyone(self):
        self.world("new")
        r = self.ok("POST", f"/guilds/{G}/roles", {"name": "Member"})
        self.assertTrue(int(r["permissions"]) & R.bits("MENTION_EVERYONE"))
        self.assertEqual((r["position"], r["managed"], r["colors"]["primary_color"]), (1, False, 0))
        self.assertEqual(self.ok("POST", f"/guilds/{G}/roles", {"permissions": "0"})["permissions"], "0")

    def test_ties_rank_the_older_role_higher(self):
        roles = [{"id": "1", "position": 0}, {"id": "9", "position": 1}, {"id": "3", "position": 1}, {"id": "5", "position": 2}]
        self.assertEqual(R.ranked(roles, "1"), ["1", "9", "3", "5"])

    def test_no_place_at_or_above_the_bot(self):
        w = self.world("new")
        a, b = (self.ok("POST", f"/guilds/{G}/roles", {"name": n, "permissions": "0"})["id"] for n in "ab")
        # Never sorted: the bot stands at raw position 1, so a list without its role is refused.
        self.refused(403, 50013, "PATCH", f"/guilds/{G}/roles", [{"id": a, "position": 1}, {"id": b, "position": 2}])
        self.owner("PATCH", f"/guilds/{G}/roles", [{"id": w["bot_role"], "position": 3}])
        self.assertEqual(self.ask("PATCH", f"/guilds/{G}/roles", [{"id": a, "position": 1}, {"id": b, "position": 2}])[0], 200)
        self.refused(403, 50013, "PATCH", f"/guilds/{G}/roles", [{"id": a, "position": 3}])

    def test_a_list_with_every_role_passes_and_numbers_them_all(self):
        w = self.world("new")
        a, b = (self.ok("POST", f"/guilds/{G}/roles", {"name": n, "permissions": "0"})["id"] for n in "ab")
        bot, old = w["bot_role"], self.owner("POST", f"/guilds/{G}/roles", {"name": "old"})["id"]
        ids = [a, old, b, bot]
        got = self.ok("PATCH", f"/guilds/{G}/roles", [{"id": x, "position": n + 1} for n, x in enumerate(ids)])
        self.assertEqual({r["id"]: r["position"] for r in got}, {G: 0, a: 1, old: 2, b: 3, bot: 4})
        # A new role shares place 1; the next list gives each a place of its own, the older one higher.
        c = self.ok("POST", f"/guilds/{G}/roles", {"name": "c"})
        self.assertEqual(c["position"], 1)
        got = self.ok("PATCH", f"/guilds/{G}/roles", [{"id": x, "position": 1} for x in ids])
        self.assertEqual({r["id"]: r["position"] for r in got}, {G: 0, c["id"]: 1, old: 2, b: 3, a: 4, bot: 5})

    def test_a_list_moves_nothing_at_or_above_the_bot(self):
        w = self.world("used")
        low = [self.named(w, n) for n in ("Member", "VIP", "Moderator")]
        bot, admin, head = w["bot_role"], self.named(w, "Admin"), self.named(w, "Head Admin")
        places = lambda ids: [{"id": x, "position": n + 1} for n, x in enumerate(ids)]
        for ids in ([*low, bot, head, admin], [*low, admin, bot, head], [*low[:2], bot, low[2], admin, head]):
            self.refused(403, 50013, "PATCH", f"/guilds/{G}/roles", places(ids))
        self.ok("PATCH", f"/guilds/{G}/roles", places([*low, bot, admin, head]))

    def test_a_role_at_or_above_the_bot_is_out_of_reach(self):
        w = self.world("used")
        admin, vip = self.named(w, "Admin"), self.named(w, "VIP")
        mod = next(m["user"]["id"] for m in w["members"] if m["user"]["username"] == "mod")
        for r in (admin, w["bot_role"]):
            self.refused(403, 50013, "PATCH", f"/guilds/{G}/roles/{r}", {"name": "x"})
            self.refused(403, 50013, "DELETE", f"/guilds/{G}/roles/{r}")
            self.refused(403, 50013, "PUT", f"/guilds/{G}/members/{mod}/roles/{r}")
            self.refused(403, 50013, "PATCH", f"/guilds/{G}/roles", [{"id": r, "position": 1}])
        self.refused(403, 50013, "PATCH", f"/guilds/{G}/members/{mod}", {"roles": [admin]})
        self.ok("PUT", f"/guilds/{G}/members/{mod}/roles/{vip}")
        self.ok("DELETE", f"/guilds/{G}/roles/{vip}")
        got = self.ok("GET", f"/guilds/{G}/members/{mod}")["roles"]
        self.assertEqual(got, [self.named(w, "Moderator")])

    def test_members_above_the_bot_are_out_of_reach(self):
        w = self.world("used")
        ids = {m["user"]["username"]: m["user"]["id"] for m in w["members"]}
        until = {"communication_disabled_until": "2099-01-01T00:00:00+00:00"}
        for who in ("admin", "owner"):
            self.refused(403, 50013, "DELETE", f"/guilds/{G}/members/{ids[who]}")
            self.refused(403, 50013, "PUT", f"/guilds/{G}/bans/{ids[who]}", {})
            self.refused(403, 50013, "PATCH", f"/guilds/{G}/members/{ids[who]}", {"nick": "x"})
            self.refused(403, 50013, "PATCH", f"/guilds/{G}/members/{ids[who]}", until)
        self.ok("PATCH", f"/guilds/{G}/members/{ids['mod']}", until)
        self.ok("PUT", f"/guilds/{G}/bans/{ids['mod']}", {})
        self.refused(404, 10007, "GET", f"/guilds/{G}/members/{ids['mod']}")

    def test_unknown_ids(self):
        self.world("new")
        self.refused(404, 10011, "PATCH", f"/guilds/{G}/roles/5", {})
        self.refused(404, 10011, "PATCH", f"/guilds/{G}/roles", [{"id": "5", "position": 1}])
        self.refused(404, 10011, "PUT", f"/guilds/{G}/members/7/roles/5")
        self.refused(400, 10011, "PATCH", f"/guilds/{G}/members/7", {"roles": ["5"]})
        self.refused(404, 10003, "PATCH", "/channels/5", {})
        self.refused(404, 10003, "GET", "/channels/5")
        self.refused(404, 10003, "PATCH", f"/guilds/{G}/channels", [{"id": "5", "position": 1}])
        self.refused(404, 10007, "GET", f"/guilds/{G}/members/5")
        self.refused(404, 10004, "GET", "/guilds/5")
        self.refused(404, 10011, "POST", f"/guilds/{G}/channels", {"name": "a", "permission_overwrites": [{"id": "5", "type": 0}]})

    # Permissions

    def test_missing_permissions(self):
        w = self.world("no_admin")
        general = self.named(w, "general", "channels")
        self.refused(403, 50013, "POST", f"/guilds/{G}/roles", {"name": "a"})
        self.refused(403, 50013, "PATCH", f"/guilds/{G}", {"verification_level": 2})
        self.refused(403, 50013, "GET", f"/guilds/{G}/auto-moderation/rules")
        self.refused(403, 50013, "PUT", f"/channels/{general}/permissions/{G}", {"type": 0, "deny": "1024"})
        # Manage Channels it has; a permission it lacks it may not hand out in an overwrite.
        self.ok("POST", f"/guilds/{G}/channels", {"name": "a", "permission_overwrites": [{"id": G, "type": 0, "deny": "1024"}]})
        ban = [{"id": G, "type": 0, "allow": str(R.bits("MANAGE_WEBHOOKS"))}]
        self.refused(403, 50013, "POST", f"/guilds/{G}/channels", {"name": "a", "permission_overwrites": ban})
        self.world("new", permissions=str(R.bits("MANAGE_ROLES")))
        self.refused(403, 50013, "POST", f"/guilds/{G}/roles", {"name": "a", "permissions": "8"})

    def test_a_channel_the_bot_cannot_see(self):
        w = self.world("no_admin")
        c = self.owner("POST", f"/guilds/{G}/channels", {"name": "hidden", "permission_overwrites": [{"id": G, "type": 0, "deny": "1024"}]})
        self.assertNotIn(c["id"], [x["id"] for x in self.ok("GET", f"/guilds/{G}/channels")])
        self.refused(403, 50001, "GET", f"/channels/{c['id']}")
        self.refused(403, 50001, "PATCH", f"/channels/{c['id']}", {"name": "x"})
        text = self.named(w, "Text Channels", "channels")
        self.refused(403, 50001, "PATCH", f"/guilds/{G}/channels", [{"id": c["id"], "parent_id": text}])
        self.ok("PATCH", f"/guilds/{G}/channels", [{"id": c["id"], "position": 0}])

    def test_two_factor(self):
        self.world("new", twofa=True)
        self.refused(403, 60003, "POST", f"/guilds/{G}/roles", {"name": "a", "permissions": "0"})
        self.refused(403, 60003, "POST", f"/guilds/{G}/channels", {"name": "a"})
        self.ok("GET", f"/guilds/{G}/channels")
        self.ok("POST", "/_strict/switch", {"twofa": False})
        self.ok("POST", f"/guilds/{G}/roles", {"name": "a", "permissions": "0"})

    # Channels

    def test_a_channel_starts_with_its_category(self):
        w = self.world("used")
        staff = next(c for c in w["channels"] if c["name"] == "Staff")
        c = self.ok("POST", f"/guilds/{G}/channels", {"name": "Mod Logs", "parent_id": staff["id"]})
        self.assertEqual((c["name"], c["type"], c["permission_overwrites"]), ("mod-logs", 0, staff["permission_overwrites"]))
        own = self.ok("POST", f"/guilds/{G}/channels", {"name": "open", "parent_id": staff["id"], "permission_overwrites": []})
        self.assertEqual(own["permission_overwrites"], [])
        # A change of the category reaches the synced channel, not the other one.
        new = [{"id": G, "type": 0, "allow": "0", "deny": "3072"}]
        self.ok("PATCH", f"/channels/{staff['id']}", {"permission_overwrites": new})
        self.assertEqual(self.ok("GET", f"/channels/{c['id']}")["permission_overwrites"], new)
        self.assertEqual(self.ok("GET", f"/channels/{own['id']}")["permission_overwrites"], [])
        self.ok("DELETE", f"/channels/{staff['id']}")
        self.assertIsNone(self.ok("GET", f"/channels/{c['id']}")["parent_id"])

    def test_one_parent_per_list(self):
        w = self.world("used")
        a, b, text = (self.named(w, n, "channels") for n in ("announcements", "off-topic", "Text Channels"))
        self.refused(400, 40009, "PATCH", f"/guilds/{G}/channels", [{"id": a, "parent_id": text}, {"id": b, "parent_id": text}])
        self.ok("PATCH", f"/guilds/{G}/channels", [{"id": a, "parent_id": text}, {"id": b, "position": 0}])
        # A parent that stays the same is no change.
        self.ok("PATCH", f"/guilds/{G}/channels", [{"id": a, "parent_id": text}, {"id": b, "parent_id": text}])

    def test_limits_of_a_server(self):
        w = self.world("full")
        full = self.named(w, "Full", "channels")
        loose = self.named(w, "off-topic", "channels")
        out = self.refused(400, 50035, "PATCH", f"/channels/{loose}", {"parent_id": full})
        self.assertEqual(out["errors"]["parent_id"]["_errors"][0]["code"], "CHANNEL_PARENT_MAX_CHANNELS")
        self.refused(400, 50035, "PATCH", f"/guilds/{G}/channels", [{"id": loose, "parent_id": full}])
        self.refused(400, 50035, "POST", f"/guilds/{G}/channels", {"name": "a", "parent_id": full})
        for _ in range(2):
            self.ok("POST", f"/guilds/{G}/roles", {"permissions": "0"})
            self.ok("POST", f"/guilds/{G}/channels", {"name": "a"})
        self.refused(400, 30005, "POST", f"/guilds/{G}/roles", {"permissions": "0"})
        self.refused(400, 30013, "POST", f"/guilds/{G}/channels", {"name": "a"})

    def test_community_channels_stay(self):
        w = self.world("community")
        self.refused(400, 50074, "DELETE", f"/channels/{self.named(w, 'rules', 'channels')}")

    def test_onboarding_channels_stay_open(self):
        w = self.world("new", onboarding=["general"])
        c, cat = (self.named(w, n, "channels") for n in ("general", "Text Channels"))
        self.assertEqual(self.ok("GET", f"/guilds/{G}/onboarding")["default_channel_ids"], [c])
        shut = {"id": str(G), "type": 0, "allow": "0", "deny": "1024"}
        # Its category reaches it while the two are synced.
        for at in (c, cat):
            self.refused(400, 350003, "PUT", f"/channels/{at}/permissions/{G}", shut)
            self.refused(400, 350003, "PATCH", f"/channels/{at}", {"permission_overwrites": [shut]})
        self.assertEqual(self.ok("GET", f"/channels/{c}")["permission_overwrites"], [])
        self.ok("PUT", f"/channels/{c}/permissions/{G}", {"type": 0, "allow": "1024"})
        self.ok("PATCH", f"/channels/{cat}", {"permission_overwrites": [shut]})

    # Limits and faults

    def test_route_limit(self):
        self.world("new")
        self.ok("POST", "/_strict/limits", {"buckets": [{"routes": ["GET /guilds/*/roles", "GET /guilds/*/channels"], "limit": 2, "per": 0.4}]})
        self.ok("GET", f"/guilds/{G}/roles")
        self.assertEqual(self.headers["X-RateLimit-Remaining"], "1")
        self.ok("GET", f"/guilds/{G}/channels")
        self.assertEqual(self.headers["X-RateLimit-Remaining"], "0")
        code, out = self.ask("GET", f"/guilds/{G}/roles")
        self.assertEqual((code, out["global"], self.headers["X-RateLimit-Scope"], self.headers["Retry-After"]), (429, False, "user", "1"))
        self.assertTrue(0 < out["retry_after"] <= 0.4)
        self.ok("GET", f"/guilds/{G}")  # another route
        time.sleep(out["retry_after"] + 0.05)
        self.ok("GET", f"/guilds/{G}/roles")

    def test_global_limit_and_a_hold(self):
        self.world("new")
        self.ok("POST", "/_strict/limits", {"global": {"limit": 1, "per": 30}})
        self.ok("GET", f"/guilds/{G}/roles")
        code, out = self.ask("GET", f"/guilds/{G}/channels")
        self.assertEqual((code, out["global"], self.headers["X-RateLimit-Global"], self.headers["Retry-After"]), (429, True, "true", "30"))
        self.ok("POST", "/_strict/limits", {"buckets": [{"routes": "*", "limit": 0, "per": 0.3}]})
        for _ in range(2):
            self.assertEqual(self.ask("GET", f"/guilds/{G}/roles")[0], 429)
        time.sleep(0.35)
        self.ok("GET", f"/guilds/{G}/roles")

    def test_faults(self):
        self.world("new")
        roles = f"/guilds/{G}/roles"
        self.ok("DELETE", "/_strict/calls")
        self.ok("POST", "/_strict/faults", [
            {"routes": "POST /guilds/*/roles", "nth": 2, "status": 500},
            {"routes": "PATCH /guilds/*", "drop": True, "after": True},
            {"routes": "GET /guilds/*", "delay": 0.3}])
        self.ok("POST", roles, {"name": "a"})
        self.assertEqual(self.ask("POST", roles, {"name": "b"})[0], 500)
        self.ok("POST", roles, {"name": "c"})
        self.assertEqual([r["name"] for r in self.ok("GET", roles)][-2:], ["a", "c"])
        with self.assertRaises(http.client.RemoteDisconnected):
            self.ask("PATCH", f"/guilds/{G}", {"verification_level": 3})
        start = time.monotonic()
        self.assertEqual(self.ok("GET", f"/guilds/{G}")["verification_level"], 3)
        self.assertGreater(time.monotonic() - start, 0.25)
        calls = [(c["method"], c["status"]) for c in self.ok("GET", "/_strict/calls")]
        self.assertEqual(calls, [("POST", 200), ("POST", 500), ("POST", 200), ("GET", 200), ("PATCH", None), ("GET", 200)])


if __name__ == "__main__":
    unittest.main()
