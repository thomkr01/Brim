"""One server: its state, and the routes that read and change it. A handler checks everything before
it changes anything, so a refused call leaves no trace."""
import copy
import datetime

from . import rules as R
from .rules import CATEGORY, NEWS, STAGE, TEXT, VOICE, Refused, bits

BOT = {"id": "1", "username": "Brim", "discriminator": "0", "avatar": None, "bot": True}
VOICES = (VOICE, STAGE)
FORUMS = (R.FORUM, R.MEDIA)


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


class Guild:
    """`new_id` gives rising ids. A `loose` server (the browser sweep's two) checks no permissions and
    answers unknown ids; all other rules hold there too."""

    def __init__(self, gid, owner, new_id, name="New server", everyone=R.EVERYONE, loose=False):
        self.id, self.owner, self.new_id, self.loose = str(gid), str(owner), new_id, loose
        self.god = False  # the call comes from the server's owner, not from the bot
        self.twofa = False  # server-wide 2FA is on and the bot's owner has none
        self.shown = []  # the channels Onboarding shows to every new member; on while there is one
        self.top_role = None  # the bot's highest role on a loose server, where the bot is no full member
        self.info = {
            "id": self.id, "name": name, "icon": None, "description": None, "splash": None, "discovery_splash": None,
            "banner": None, "owner_id": self.owner, "features": [], "verification_level": 1, "mfa_level": 0,
            "default_message_notifications": 0, "explicit_content_filter": 0, "afk_channel_id": None, "afk_timeout": 300,
            "system_channel_id": None, "system_channel_flags": 0, "rules_channel_id": None,
            "public_updates_channel_id": None, "safety_alerts_channel_id": None, "preferred_locale": "en-US",
            "nsfw_level": 0, "premium_tier": 0, "premium_subscription_count": 0, "premium_progress_bar_enabled": False,
            "application_id": None, "widget_enabled": False, "widget_channel_id": None, "vanity_url_code": None,
            "max_members": 250000, "max_presences": None, "max_video_channel_users": 25,
        }
        self.roles, self.channels, self.members = [], [], []
        self.bans, self.automod, self.webhooks, self.emojis, self.messages = [], [], [], [], {}
        self.add_role(self.id, name="@everyone", permissions=everyone, position=0)
        if not loose:
            self.add_member({"id": self.owner, "username": "owner"})
            self.add_member(BOT)

    # What a world is made of.

    def add_role(self, rid=None, **f):
        # resources/guild, "Create Guild Role" (the Default column) and topics/permissions, "Role Structure".
        # Seen on a real server: a new role sits at position 1 and moves no other role.
        color = f.get("color", 0)
        r = {"id": str(rid or self.new_id()), "name": "new role", "color": color,
             "colors": {"primary_color": color, "secondary_color": None, "tertiary_color": None}, "hoist": False,
             "icon": None, "unicode_emoji": None, "position": 1, "permissions": "0", "managed": False,
             "mentionable": False, "flags": 0, **f}
        r["permissions"] = str(r["permissions"])
        self.roles.append(r)
        return r

    def add_channel(self, name, kind=TEXT, cid=None, **f):
        """resources/channel, "Channel Structure": the fields each type carries."""
        c = {"id": str(cid or self.new_id()), "type": kind, "guild_id": self.id, "name": name,
             "position": max([x["position"] + 1 for x in self.channels if self.shelf(x["type"]) == self.shelf(kind)], default=0),
             "permission_overwrites": [], "parent_id": None, "nsfw": False, "flags": 0}
        if kind != CATEGORY:
            c.update(rate_limit_per_user=0, last_message_id=None)
        if kind not in (CATEGORY, *VOICES):
            c.update(topic=None)
        if kind in VOICES:
            c.update(bitrate=64000, user_limit=0, rtc_region=None)
        if kind in FORUMS:
            c.update(available_tags=[], default_reaction_emoji=None, default_sort_order=None, default_forum_layout=0)
        c.update(f)
        self.channels.append(c)
        return c

    def add_member(self, user, roles=()):
        m = {"user": {"discriminator": "0", "avatar": None, "bot": False, **user}, "nick": None, "avatar": None,
             "roles": [str(r) for r in roles], "joined_at": now(), "premium_since": None, "deaf": False, "mute": False,
             "flags": 0, "pending": False, "communication_disabled_until": None}
        self.members.append(m)
        return m

    @staticmethod
    def shelf(kind):
        """Categories, voice and text channels stand in three lists of their own."""
        return "category" if kind == CATEGORY else "voice" if kind in VOICES else "text"

    # What the bot is and may do.

    def role(self, rid):
        r = next((r for r in self.roles if r["id"] == str(rid)), None)
        if r is None:
            raise R.unknown("role")
        return r

    def channel(self, cid):
        c = next((c for c in self.channels if c["id"] == str(cid)), None)
        if c is None:
            raise R.unknown("channel")
        return c

    def member(self, uid):
        uid = BOT["id"] if uid == "@me" else uid
        m = next((m for m in self.members if m["user"]["id"] == uid), None)
        if m is None:
            raise R.unknown("member")
        return m

    def order(self):
        return R.ranked(self.roles, self.id)

    def top(self, m):
        """topics/permissions, "Permission Hierarchy": a member's place is that of its highest role."""
        order = self.order()
        return max([order.index(r) for r in m["roles"] if r in order], default=0)

    def base(self, m):
        """topics/permissions, `compute_base_permissions`."""
        if self.god or m["user"]["id"] == self.owner:
            return R.ALL
        p = 0
        for r in self.roles:
            if r["id"] == self.id or r["id"] in m["roles"]:
                p |= int(r["permissions"])
        return R.ALL if p & bits("ADMINISTRATOR") else p

    def me(self):
        return self.member("@me")

    def mine(self):
        return self.base(self.me())

    def within(self, c):
        """The bot's permissions in a channel."""
        me = self.me()
        return R.in_channel(self.mine(), c["permission_overwrites"], self.id, me["roles"], BOT["id"])

    def need(self, name, c=None):
        """Refuses unless the bot holds this permission, in the channel when one is given."""
        if self.god:
            return
        if self.twofa and bits(name) & R.TWOFA:
            raise R.two_factor()
        if self.loose:
            return
        have = self.mine() if c is None else self.within(c)
        if c is not None and not have & bits("VIEW_CHANNEL"):
            raise R.missing_access()
        if not have & bits(name):
            raise R.missing_permissions()

    def grant(self, extra):
        """topics/permissions, "Permission Hierarchy": a bot can only grant permissions it has."""
        if not (self.god or self.loose) and extra & ~self.mine():
            raise R.missing_permissions()

    def below(self, r):
        """The same page: a bot edits, sorts and gives only roles lower than its own highest role."""
        if not self.god and self.order().index(r["id"]) >= self.my_top():
            raise R.missing_permissions()

    def my_top(self):
        if self.loose:
            return self.order().index(self.top_role)
        return self.top(self.me())

    def reach(self, m):
        """The same page: kick, ban and nickname only below the bot's highest role. Assumption: a
        timeout too. The owner is out of reach for everyone."""
        if self.god or self.loose:
            return
        if m["user"]["id"] == self.owner or self.top(m) >= self.my_top():
            raise R.missing_permissions()

    def visible(self, c):
        """resources/guild, "Get Guild Channels": hidden channels are left out; a category shows when
        one of its channels does."""
        if self.loose or self.god or self.within(c):
            return True
        return c["type"] == CATEGORY and any(self.within(x) for x in self.channels if x["parent_id"] == c["id"])

    # Checked input.

    @staticmethod
    def name_of(b, need=True):
        n = b.get("name")
        if n is None and not need:
            return None
        if not isinstance(n, str) or not 1 <= len(n) <= 100:
            raise R.invalid("name", "BASE_TYPE_BAD_LENGTH", "Must be between 1 and 100 in length.")
        return n

    @staticmethod
    def channel_name(n, kind):
        # Assumption, seen on a real server: a text channel's name is made lower case, with "-" for a space.
        return "-".join(n.lower().split()) if kind in (TEXT, NEWS, *FORUMS) else n

    @staticmethod
    def number(b, field, default=None):
        v = b.get(field)
        if v is None:
            return default
        try:
            return int(v)
        except (TypeError, ValueError):
            raise R.invalid(field, "NUMBER_TYPE_COERCE", f'Value "{v}" is not int.') from None

    def overwrites(self, given):
        """resources/guild, "Create Guild Channel", the note on overwrites: allow and deny may be left
        out or null, for "0". Assumption: a role the server lacks is refused."""
        if not isinstance(given, list) or any(not isinstance(o, dict) for o in given):
            raise R.invalid("permission_overwrites", "BASE_TYPE_BAD", "Must be a list of overwrites.")
        out = {}
        for o in given:
            kind = self.number(o, "type")
            if kind not in (0, 1) or self.number(o, "id") is None:
                raise R.invalid("permission_overwrites", "BASE_TYPE_REQUIRED", "This field is required")
            if kind == 0 and not self.loose:
                self.role(o["id"])
            out[str(o["id"])] = {"id": str(o["id"]), "type": kind, "allow": str(self.number(o, "allow", 0)),
                                 "deny": str(self.number(o, "deny", 0))}
        if len(out) > R.MAX_OVERWRITES:
            raise R.limit_reached(30060, f"Maximum number of channel permission overwrites reached ({R.MAX_OVERWRITES})")
        return list(out.values())

    def may_set(self, new, old, c=None, parent=None):
        """resources/guild, "Create Guild Channel", and resources/channel, "Modify Channel" and "Edit
        Channel Permissions": only permissions the bot has in the server or the parent channel can be
        allowed or denied, unless it has a Manage Roles overwrite in the channel; Manage Roles itself
        only as Administrator. Assumption: bits that stay as they are need nothing."""
        if self.god or self.loose:
            return
        have = self.mine()
        if have == R.ALL:
            return
        changed = 0
        was = {o["id"]: o for o in old}
        now_ = {o["id"]: o for o in new}
        for i in was.keys() | now_.keys():
            for side in ("allow", "deny"):
                changed |= int(was.get(i, {}).get(side, 0)) ^ int(now_.get(i, {}).get(side, 0))
        if c is not None:
            mine = {self.id, BOT["id"], *self.me()["roles"]}
            if any(o["id"] in mine and int(o["allow"]) & bits("MANAGE_ROLES") for o in c["permission_overwrites"]):
                return
        if parent is not None:
            have |= self.within(parent)
        if changed & (~have | bits("MANAGE_ROLES")):
            raise R.missing_permissions()

    def parent_for(self, pid, kind, moving=None):
        """The category a channel goes into: it exists, is a category and has room."""
        if pid is None:
            return None
        if kind == CATEGORY:
            raise R.invalid("parent_id", "CHANNEL_PARENT_INVALID_TYPE", "Categories cannot have a parent")
        p = next((c for c in self.channels if c["id"] == str(pid)), None)
        if p is None or p["type"] != CATEGORY:
            raise R.invalid("parent_id", "CHANNEL_PARENT_INVALID", "Category does not exist")
        inside = [c for c in self.channels if c["parent_id"] == p["id"] and c is not moving]
        if len(inside) >= R.MAX_IN_CATEGORY:
            raise R.category_full()
        return p

    def reaches(self, c):
        """topics/permissions, "Permission Syncing": a change of a category reaches the channels that
        have the same overwrites."""
        key = lambda x: sorted((o["id"], int(o["allow"]), int(o["deny"])) for o in x["permission_overwrites"])
        synced = [x for x in self.channels if c["type"] == CATEGORY and x["parent_id"] == c["id"] and key(x) == key(c)]
        return [c, *synced]

    def keeps_shown(self, c, new):
        """discord-api-docs, issue 7296 (not in the docs): a channel that Onboarding shows to every new
        member must stay readable for @everyone. Assumption: a category that would hide one is refused too."""
        base = int(self.role(self.id)["permissions"])
        if any(x["id"] in self.shown for x in self.reaches(c)) and not R.in_channel(base, new, self.id, [], None):
            raise Refused(400, 350003, "Onboarding channels must be readable by everyone")

    def write_overwrites(self, c, new):
        for x in self.reaches(c):
            x["permission_overwrites"] = copy.deepcopy(new)

    # The routes. Each returns (status, body).

    def answer(self, method, parts, q, b):
        """`parts` is the path without its first empty part; None when there is no such route."""
        if not self.loose:
            try:
                self.me()
            except Refused:
                raise R.unknown("guild") from None
        obj = b if isinstance(b, dict) else {}
        match (method, *parts):
            case ("GET", "guilds", _):
                # resources/guild, "Get Guild": the counts only when asked for
                counts = {"approximate_member_count": 7 if self.loose else len(self.members), "approximate_presence_count": 1}
                return 200, {**self.info, "roles": self.roles, "emojis": self.emojis, "stickers": [],
                             **(counts if self.loose or q.get("with_counts") == "true" else {})}
            case ("PATCH", "guilds", _):
                return self.edit_guild(obj)
            case ("GET", "guilds", _, "roles"):
                return 200, self.roles
            case ("POST", "guilds", _, "roles"):
                return self.make_role(obj)
            case ("PATCH", "guilds", _, "roles"):
                return self.sort_roles(b)
            case ("GET", "guilds", _, "roles", "member-counts"):
                return 200, {r["id"]: sum(r["id"] in m["roles"] for m in self.members) for r in self.roles if r["id"] != self.id}
            case ("GET", "guilds", _, "roles", r):
                return 200, self.role(r)
            case ("PATCH", "guilds", _, "roles", r):
                return self.edit_role(self.role(r), obj)
            case ("DELETE", "guilds", _, "roles", r):
                return self.delete_role(self.role(r))
            case ("GET", "guilds", _, "channels"):
                return 200, [c for c in self.channels if self.visible(c)]
            case ("POST", "guilds", _, "channels"):
                return self.make_channel(obj)
            case ("PATCH", "guilds", _, "channels"):
                return self.sort_channels(b)
            case ("GET", "guilds", _, "members"):
                return self.list_members(q)
            case ("GET", "guilds", _, "members", "search"):
                hit = [m for m in self.members if self.loose or m["user"]["username"].startswith(q.get("query", ""))]
                return 200, hit[:int(q.get("limit", 1))]
            case ("GET", "guilds", _, "members", u):
                return 200, self.member(u)
            case ("PATCH", "guilds", _, "members", u):
                return self.edit_member(self.member(u), obj, u == "@me")
            case ("DELETE", "guilds", _, "members", u):
                m = self.member(u)
                self.need("KICK_MEMBERS")
                self.reach(m)
                self.members.remove(m)
                return 204, None
            case ("PUT" | "DELETE", "guilds", _, "members", u, "roles", r):
                return self.give_role(method == "PUT", self.member(u), self.role(r))
            case (_, "guilds", _, "bans", *rest):
                return self.ban_route(method, rest, obj)
            case (_, "guilds", _, "auto-moderation", "rules", *rest):
                return self.automod_route(method, rest, obj)
            case ("GET", "guilds", _, "emojis"):
                return 200, self.emojis
            case ("GET", "guilds", _, "stickers" | "scheduled-events" | "integrations"):
                return 200, []
            case ("GET", "guilds", _, "soundboard-sounds"):
                return 200, {"items": []}
            case ("GET", "guilds", _, "invites"):
                self.need("MANAGE_GUILD")
                return 200, []
            case ("GET", "guilds", _, "webhooks"):
                self.need("MANAGE_WEBHOOKS")
                return 200, self.webhooks
            case ("GET", "guilds", _, "audit-logs"):
                self.need("VIEW_AUDIT_LOG")
                return 200, {k: [] for k in ("audit_log_entries", "users", "webhooks", "integrations", "threads",
                                             "application_commands", "auto_moderation_rules", "guild_scheduled_events")}
            case ("GET", "guilds", _, "onboarding") if not self.loose:
                return 200, {"guild_id": self.id, "prompts": [], "default_channel_ids": self.shown, "enabled": bool(self.shown), "mode": 0}
            case (_, "channels", c, *rest):
                return self.channel_route(method, self.channel(c), rest, obj)
        return None

    def channel_route(self, method, c, rest, b):
        match (method, *rest):
            case ("GET",):
                if not self.visible(c):
                    raise R.missing_access()
                return 200, c
            case ("PATCH",):
                return self.edit_channel(c, b)
            case ("DELETE",):
                return self.delete_channel(c)
            case ("PUT", "permissions", t):
                self.need("MANAGE_ROLES", c)
                new = self.overwrites([{**b, "id": t}])
                keep = [o for o in c["permission_overwrites"] if o["id"] != t]
                self.may_set(keep + new, c["permission_overwrites"], c, self.parent_of(c))
                self.keeps_shown(c, keep + new)
                self.write_overwrites(c, keep + new)
                return 204, None
            case ("DELETE", "permissions", t):
                self.need("MANAGE_ROLES", c)
                keep = [o for o in c["permission_overwrites"] if o["id"] != t]
                if len(keep) == len(c["permission_overwrites"]) and not self.loose:
                    # Assumption: an overwrite that is not there is refused (code 10009 exists for it).
                    raise R.unknown("overwrite")
                self.may_set(keep, c["permission_overwrites"], c, self.parent_of(c))
                self.keeps_shown(c, keep)
                self.write_overwrites(c, keep)
                return 204, None
            case ("GET", "invites"):
                self.need("MANAGE_CHANNELS", c)
                return 200, []
            case ("POST", "invites"):
                self.need("CREATE_INSTANT_INVITE", c)
                return 200, {"code": f"mock{self.new_id()}", "type": 0, "channel": {"id": c["id"], "name": c["name"], "type": c["type"]}, "uses": 0}
            case ("GET", "webhooks"):
                self.need("MANAGE_WEBHOOKS", c)
                return 200, [w for w in self.webhooks if w["channel_id"] == c["id"]]
            case ("POST", "webhooks") if not self.loose:
                self.need("MANAGE_WEBHOOKS", c)
                if sum(w["channel_id"] == c["id"] for w in self.webhooks) >= R.MAX_WEBHOOKS:
                    raise R.limit_reached(30007, f"Maximum number of webhooks reached ({R.MAX_WEBHOOKS})")
                w = {"id": str(self.new_id()), "type": 1, "guild_id": self.id, "channel_id": c["id"], "user": BOT,
                     "name": self.name_of(b), "avatar": None, "token": "mock-webhook-token", "application_id": BOT["id"]}
                self.webhooks.append(w)
                return 200, w
            case (_, "messages", *more) if not self.loose:
                return self.message_route(method, c, more, b)
        return None

    def parent_of(self, c):
        return self.channel(c["parent_id"]) if c["parent_id"] else None

    def edit_guild(self, b):
        """resources/guild, "Modify Guild": Manage Server; adding or removing Community needs
        Administrator. Assumption: a channel it names must exist."""
        self.need("MANAGE_GUILD")
        if "features" in b and ("COMMUNITY" in b["features"]) != ("COMMUNITY" in self.info["features"]):
            self.need("ADMINISTRATOR")
        for k in ("afk_channel_id", "system_channel_id", "rules_channel_id", "public_updates_channel_id", "safety_alerts_channel_id"):
            if b.get(k) is not None and not self.loose:
                self.channel(b[k])
        self.info.update({k: v for k, v in b.items() if k in self.info and k not in ("id", "owner_id")})
        return 200, {**self.info, "roles": self.roles, "emojis": self.emojis, "stickers": []}

    def role_fields(self, b):
        out = {k: b[k] for k in ("hoist", "mentionable") if b.get(k) is not None}
        if b.get("name") is not None:
            out["name"] = self.name_of(b)
        if self.number(b, "permissions") is not None:
            out["permissions"] = str(self.number(b, "permissions"))
        color = self.number(b, "color")
        if isinstance(b.get("colors"), dict):
            color = self.number(b["colors"], "primary_color", 0)
            out["colors"] = {"primary_color": color, "secondary_color": None, "tertiary_color": None, **b["colors"]}
        elif color is not None:
            out["colors"] = {"primary_color": color, "secondary_color": None, "tertiary_color": None}
        if color is not None:
            out["color"] = color
        for k in ("icon", "unicode_emoji"):
            if b.get(k) is not None and not self.loose and "ROLE_ICONS" not in self.info["features"]:
                # "Create Guild Role": only with the ROLE_ICONS feature. Assumption: code 50101.
                raise R.limit_reached(50101, "This server needs more boosts to perform this action")
            if k in b:
                out[k] = b[k]
        return out

    def make_role(self, b):
        """resources/guild, "Create Guild Role"."""
        self.need("MANAGE_ROLES")
        f = self.role_fields(b)
        if "permissions" in f:
            self.grant(int(f["permissions"]))
        else:
            # The Default column: "@everyone permissions in guild".
            f["permissions"] = self.role(self.id)["permissions"]
        if len(self.roles) >= R.MAX_ROLES:
            raise R.limit_reached(30005, f"Maximum number of guild roles reached ({R.MAX_ROLES})")
        return 200, self.add_role(**f)

    def edit_role(self, r, b):
        self.need("MANAGE_ROLES")
        self.below(r)
        f = self.role_fields(b)
        self.grant(int(f.get("permissions", r["permissions"])) & ~int(r["permissions"]))
        r.update(f)
        return 200, r

    def delete_role(self, r):
        self.need("MANAGE_ROLES")
        self.below(r)
        if r["managed"] or r["id"] == self.id:
            # Assumption: code 50028.
            raise Refused(400, 50028, "Invalid Role")
        self.roles.remove(r)
        for m in self.members:
            m["roles"] = [x for x in m["roles"] if x != r["id"]]
        for c in self.channels:
            c["permission_overwrites"] = [o for o in c["permission_overwrites"] if o["id"] != r["id"]]
        return 204, None

    def sort_roles(self, b):
        """resources/guild, "Modify Guild Role Positions", with topics/permissions, "Permission
        Hierarchy": nothing at or above the bot's highest role may change its order. Seen on a real
        server: a list may name the bot's own role with a new number, and after a list every role has a
        number of its own, 1 to n, the older role higher where two had the same. Assumptions: the roles
        above the bot may be named too, and a list without the bot's role gives no number at or above it."""
        self.need("MANAGE_ROLES")
        if not isinstance(b, list):
            raise R.invalid("_errors", "BASE_TYPE_BAD", "Must be a list.")
        moves = []
        for e in b:
            r = self.role(e.get("id"))
            if r["id"] == self.id:
                raise Refused(400, 50028, "Invalid Role")
            at = self.number(e, "position")
            if at is not None:
                moves.append((r["id"], max(at, 1)))
        to = dict(moves)
        new = [{"id": r["id"], "position": to.get(r["id"], r["position"])} for r in self.roles]
        order = R.ranked(new, self.id)
        if not self.god:
            was, top = self.order(), self.my_top()
            place = {r["id"]: r["position"] for r in new}
            # A list that does not name the bot's own role.
            high = was[top] not in to and any(at >= place[was[top]] for at in to.values())
            if high or order[top:] != was[top:]:
                raise R.missing_permissions()
        for r in self.roles:
            r["position"] = order.index(r["id"])
        return 200, self.roles

    def make_channel(self, b):
        """resources/guild, "Create Guild Channel"."""
        kind = self.number(b, "type", TEXT)
        name = self.name_of(b)
        self.need("MANAGE_CHANNELS")
        if kind not in R.CHANNEL_TYPES:
            raise R.invalid("type", "BASE_TYPE_CHOICES", "Value must be one of the channel types.")
        self.allows(kind)
        if len(self.channels) >= R.MAX_CHANNELS:
            raise R.limit_reached(30013, f"Maximum number of guild channels reached ({R.MAX_CHANNELS})")
        parent = self.parent_for(b.get("parent_id"), kind)
        if b.get("permission_overwrites") is not None:
            own = self.overwrites(b["permission_overwrites"])
            self.may_set(own, [], None, parent)
        else:
            # Assumption, seen on a real server: with no overwrites named it starts synced to its category.
            own = copy.deepcopy(parent["permission_overwrites"]) if parent else []
        f = self.channel_fields(b, kind)
        return 201, self.add_channel(self.channel_name(name, kind), kind, permission_overwrites=own,
                                     parent_id=parent["id"] if parent else None, **f)

    def allows(self, kind):
        """resources/guild, "Guild Features": announcement channels need NEWS, stage channels COMMUNITY.
        Assumption: code 50024."""
        want = {NEWS: "NEWS", STAGE: "COMMUNITY"}.get(kind)
        if want and not self.loose and want not in self.info["features"]:
            raise Refused(400, 50024, "Cannot execute action on this channel type")

    def channel_fields(self, b, kind):
        out = {}
        limits = {"topic": 4096 if kind in FORUMS else 1024}
        for k in ("position", "topic", "nsfw", "rate_limit_per_user", "bitrate", "user_limit", "rtc_region", "flags",
                  "video_quality_mode", "default_auto_archive_duration", "default_reaction_emoji", "available_tags",
                  "default_sort_order", "default_forum_layout", "default_thread_rate_limit_per_user"):
            if k not in b or (b[k] is None and k in ("position", "nsfw", "rate_limit_per_user", "bitrate", "user_limit", "flags")):
                continue
            if k in limits and b[k] is not None and len(b[k]) > limits[k]:
                raise R.invalid(k, "BASE_TYPE_BAD_LENGTH", f"Must be {limits[k]} or fewer in length.")
            out[k] = copy.deepcopy(b[k])
        if not 0 <= (out.get("rate_limit_per_user") or 0) <= 21600:
            raise R.invalid("rate_limit_per_user", "NUMBER_TYPE_MAX", "int value should be less than or equal to 21600.")
        for t in out.get("available_tags") or []:
            t.update({"id": t.get("id") or str(self.new_id()), "moderated": t.get("moderated", False),
                      "emoji_id": t.get("emoji_id"), "emoji_name": t.get("emoji_name")})
        return out

    def edit_channel(self, c, b):
        """resources/channel, "Modify Channel"."""
        self.need("MANAGE_CHANNELS", c)
        f = self.channel_fields(b, c["type"])
        if b.get("name") is not None:
            f["name"] = self.channel_name(self.name_of(b), c["type"])
        kind = self.number(b, "type", c["type"])
        if kind != c["type"]:
            if {kind, c["type"]} != {TEXT, NEWS} or "NEWS" not in self.info["features"]:
                raise Refused(400, 50024, "Cannot execute action on this channel type")
            f["type"] = kind
        parent = self.parent_of(c)
        if "parent_id" in b and str(b["parent_id"] or "") != (c["parent_id"] or ""):
            parent = self.parent_for(b["parent_id"], c["type"], c)
            if parent:
                self.need("MANAGE_CHANNELS", parent)
            f["parent_id"] = parent["id"] if parent else None
        own = None
        if b.get("permission_overwrites") is not None:
            self.need("MANAGE_ROLES", c)
            own = self.overwrites(b["permission_overwrites"])
            self.may_set(own, c["permission_overwrites"], c, parent)
            self.keeps_shown(c, own)
        c.update(f)
        if own is not None:
            self.write_overwrites(c, own)
        return 200, c

    def delete_channel(self, c):
        """resources/channel, "Delete/Close Channel"."""
        self.need("MANAGE_CHANNELS", c)
        if "COMMUNITY" in self.info["features"] and c["id"] in (self.info["rules_channel_id"], self.info["public_updates_channel_id"]):
            raise Refused(400, 50074, "Cannot delete a channel required for Community guilds")
        self.channels.remove(c)
        for x in self.channels:
            if x["parent_id"] == c["id"]:
                x["parent_id"] = None
        for k in ("system_channel_id", "afk_channel_id", "safety_alerts_channel_id"):
            if self.info[k] == c["id"]:
                self.info[k] = None
        return 200, c

    def sort_channels(self, b):
        """resources/guild, "Modify Guild Channel Positions": one entry at most may change `parent_id`,
        and permissions are checked by what an entry changes."""
        if not isinstance(b, list):
            raise R.invalid("_errors", "BASE_TYPE_BAD", "Must be a list.")
        self.need("MANAGE_CHANNELS")
        moves = [(self.channel(e.get("id")), e) for e in b]
        parents = [(c, e) for c, e in moves if "parent_id" in e and str(e["parent_id"] or "") != (c["parent_id"] or "")]
        if len(parents) > 1:
            raise R.one_parent()
        for c, e in parents:
            p = self.parent_for(e["parent_id"], c["type"], c)
            for x in filter(None, (c, p)):
                if not (self.god or self.loose) and not self.within(x) & bits("MANAGE_CHANNELS"):
                    raise R.missing_access()
            if e.get("lock_permissions"):
                self.need("MANAGE_ROLES", c)
        at = [(c, self.number(e, "position")) for c, e in moves]
        for c, n in at:
            if n is not None:
                c["position"] = n
        for c, e in parents:
            c["parent_id"] = str(e["parent_id"]) if e["parent_id"] else None
            if e.get("lock_permissions") and c["parent_id"]:
                c["permission_overwrites"] = copy.deepcopy(self.parent_of(c)["permission_overwrites"])
        return 204, None

    def list_members(self, q):
        """resources/guild, "List Guild Members": 1 by default, 1000 at most, by id after `after`."""
        after, n = int(q.get("after", 0)), int(q.get("limit", 1))
        if self.loose:
            return 200, self.members
        if not 1 <= n <= 1000:
            raise R.invalid("limit", "NUMBER_TYPE_MAX", "int value should be less than or equal to 1000.")
        return 200, sorted((m for m in self.members if int(m["user"]["id"]) > after), key=lambda m: int(m["user"]["id"]))[:n]

    def give_role(self, give, m, r):
        """resources/guild, "Add Guild Member Role". Assumption: a managed role and @everyone cannot be
        given or taken."""
        self.need("MANAGE_ROLES")
        self.below(r)
        if r["managed"] or r["id"] == self.id:
            raise R.missing_permissions()
        have = [x for x in m["roles"] if x != r["id"]]
        m["roles"] = have + [r["id"]] if give else have
        return 204, None

    def edit_member(self, m, b, me=False):
        """resources/guild, "Modify Guild Member" (the Permission column) and "Modify Current Member"."""
        f = {}
        if "nick" in b:
            self.need("CHANGE_NICKNAME" if me else "MANAGE_NICKNAMES")
            if not me:
                self.reach(m)
            f["nick"] = b["nick"] or None
        if b.get("roles") is not None and not me:
            self.need("MANAGE_ROLES")
            want = list(dict.fromkeys(str(r) for r in b["roles"]))
            for r in want:
                if all(r != x["id"] for x in self.roles):
                    # Assumption: 400 with "Unknown Role" for an id the server lacks.
                    raise Refused(400, *R.UNKNOWN["role"])
            for r in set(want) ^ set(m["roles"]):
                self.below(self.role(r))
                if self.role(r)["managed"] or r == self.id:
                    raise R.missing_permissions()
            f["roles"] = want
        if "communication_disabled_until" in b:
            self.need("MODERATE_MEMBERS")
            self.reach(m)
            # "Will throw a 403 error if the user has the ADMINISTRATOR permission or is the owner".
            until, god = b["communication_disabled_until"], self.god
            self.god = False
            admin = until and self.base(m) & bits("ADMINISTRATOR")
            self.god = god
            if admin:
                raise R.missing_permissions()
            f["communication_disabled_until"] = until
        m.update(f)
        return 200, m

    def ban_route(self, method, rest, b):
        """resources/guild, "Get Guild Bans", "Create Guild Ban", "Remove Guild Ban"."""
        self.need("BAN_MEMBERS")
        if not rest:
            return (200, self.bans) if method == "GET" else None
        had = next((x for x in self.bans if x["user"]["id"] == rest[0]), None)
        if method == "PUT":
            m = next((m for m in self.members if m["user"]["id"] == rest[0]), None)
            if m:
                self.reach(m)
                self.members.remove(m)
            if had is None:
                self.bans.append({"reason": None, "user": m["user"] if m else {"id": rest[0], "username": f"user{rest[0]}"}})
            return 204, None
        if had is None:
            if self.loose and method == "DELETE":
                return 204, None
            raise R.unknown("ban")
        if method == "GET":
            return 200, had
        self.bans.remove(had)
        return 204, None

    def automod_route(self, method, rest, b):
        """resources/auto-moderation: Manage Server for all of it, and a number of rules per type.
        Assumption: the code of a full type."""
        self.need("MANAGE_GUILD")
        if not rest:
            if method == "GET":
                return 200, self.automod
            if method != "POST":
                return None
            kind = self.number(b, "trigger_type")
            if not self.loose:
                self.name_of(b)
                if sum(r["trigger_type"] == kind for r in self.automod) >= R.MAX_AUTOMOD.get(kind, 0):
                    raise R.invalid("trigger_type", "AUTO_MODERATION_MAX_RULES_OF_TYPE_EXCEEDED", "Maximum number of rules of this type reached")
            r = {"enabled": False, "exempt_roles": [], "exempt_channels": [], "trigger_metadata": {}, "creator_id": BOT["id"],
                 **b, "id": str(self.new_id()), "guild_id": self.id}
            self.automod.append(r)
            return 200, r
        r = next((r for r in self.automod if r["id"] == rest[0]), None)
        if r is None:
            raise R.unknown("rule")
        if method == "PATCH":
            r.update({k: v for k, v in b.items() if k not in ("id", "guild_id", "trigger_type")})
        if method == "DELETE":
            self.automod.remove(r)
            return 204, None
        return 200, r

    def message_route(self, method, c, more, b):
        """resources/message. Assumption: embeds from a bot without Embed Links are refused."""
        own = self.messages.setdefault(c["id"], [])
        if method == "POST" and not more:
            if c["type"] in (CATEGORY, *FORUMS):
                raise Refused(400, 50008, "Cannot send messages in a non-text channel")
            self.need("SEND_MESSAGES", c)
            if b.get("embeds"):
                self.need("EMBED_LINKS", c)
            if not any(b.get(k) for k in ("content", "embeds", "sticker_ids", "components", "poll", "attachments")):
                raise Refused(400, 50006, "Cannot send an empty message")
            m = {"content": "", "embeds": [], "components": [], **b, "id": str(self.new_id()), "channel_id": c["id"], "author": BOT,
                 "timestamp": now(), "edited_timestamp": None, "type": 0, "pinned": False, "attachments": []}
            own.append(m)
            c["last_message_id"] = m["id"]
            return 200, m
        self.need("VIEW_CHANNEL", c)
        if not more and method == "GET":
            return 200, own[::-1][:50]
        if not more or more[0] == "pins":
            return (200, {"items": [], "has_more": False}) if method == "GET" else (204, None)
        if more[0] == "bulk-delete":
            self.need("MANAGE_MESSAGES", c)
            own[:] = [m for m in own if m["id"] not in b.get("messages", [])]
            return 204, None
        m = next((m for m in own if m["id"] == more[0]), None)
        if m is None:
            raise R.unknown("message")
        if len(more) > 1:
            return 204, None  # reactions and crossposts are not kept
        if method == "DELETE":
            own.remove(m)
            return 204, None
        if method == "PATCH":
            m.update(b, id=m["id"], edited_timestamp=now())
        return 200, m
