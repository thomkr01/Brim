"""Ready servers for tests. Each function makes one guild; `WORLDS` names them for the control endpoint."""
from . import rules as R
from .guild import BOT, Guild
from .rules import CATEGORY, VOICE, bits

HIDDEN = str(bits("VIEW_CHANNEL"))


def bot_role(g, o, position=1):
    """topics/permissions, "Role Tags": a bot's own role is managed and names the bot. Discord makes it
    when the bot is added, with the permissions of the invite."""
    perms = o.get("permissions") or bits("ADMINISTRATOR")
    r = g.add_role(name="Brim", permissions=perms, position=position, managed=True, tags={"bot_id": BOT["id"]})
    g.me()["roles"].append(r["id"])
    return r


def default_channels(g):
    # Assumption: what Discord puts in a new server (not in the docs).
    text = g.add_channel("Text Channels", CATEGORY)
    voice = g.add_channel("Voice Channels", CATEGORY)
    general = g.add_channel("general", parent_id=text["id"])
    g.add_channel("General", VOICE, parent_id=voice["id"])
    g.info["system_channel_id"] = general["id"]
    return text


def new(g, o):
    """A brand-new server: nobody has sorted the roles, so the bot's role sits at raw position 1."""
    default_channels(g)
    bot_role(g, o)


def used(g, o):
    """A server with its own sorted roles and channels, and two staff roles above the bot."""
    g.add_role(name="Member", position=1, permissions=R.EVERYONE)
    mod = g.add_role(name="Moderator", position=2, permissions=bits("KICK_MEMBERS", "MANAGE_MESSAGES"))
    g.add_role(name="VIP", position=3)
    bot_role(g, o, 4)
    admin = g.add_role(name="Admin", position=5, permissions=bits("ADMINISTRATOR"))
    g.add_role(name="Head Admin", position=6, permissions=bits("ADMINISTRATOR"))
    default_channels(g)
    staff = [{"id": g.id, "type": 0, "allow": "0", "deny": HIDDEN}, {"id": mod["id"], "type": 0, "allow": HIDDEN, "deny": "0"}]
    c = g.add_channel("Staff", CATEGORY, permission_overwrites=staff)
    g.add_channel("staff-chat", parent_id=c["id"], permission_overwrites=[dict(x) for x in staff])
    g.add_channel("announcements")
    g.add_channel("off-topic")
    g.add_member({"id": str(g.new_id()), "username": "admin"}, [admin["id"]])
    g.add_member({"id": str(g.new_id()), "username": "mod"}, [mod["id"]])


def no_admin(g, o):
    """An invite with parts unticked: no Administrator, and no Manage Roles."""
    new(g, {**o, "permissions": o.get("permissions") or bits(
        "VIEW_CHANNEL", "SEND_MESSAGES", "EMBED_LINKS", "READ_MESSAGE_HISTORY", "MANAGE_CHANNELS")})


def community(g, o):
    """Community features on, with the rules and updates channels Discord asks for."""
    used(g, o)
    rules = g.add_channel("rules", permission_overwrites=[{"id": g.id, "type": 0, "allow": "0", "deny": str(bits("SEND_MESSAGES"))}])
    updates = g.add_channel("moderator-only", permission_overwrites=[{"id": g.id, "type": 0, "allow": "0", "deny": HIDDEN}])
    g.info.update(features=["COMMUNITY", "NEWS"], rules_channel_id=rules["id"], public_updates_channel_id=updates["id"],
                  verification_level=2, explicit_content_filter=2, default_message_notifications=1)


def full(g, o):
    """Near Discord's limits: `roles` and `channels` in all, one category with no room left."""
    used(g, o)
    c = g.add_channel("Full", CATEGORY)
    for n in range(R.MAX_IN_CATEGORY):
        g.add_channel(f"full-{n}", parent_id=c["id"])
    while len(g.channels) < o.get("channels", R.MAX_CHANNELS - 2):
        g.add_channel(f"more-{len(g.channels)}")
    while len(g.roles) < o.get("roles", R.MAX_ROLES - 2):
        g.add_role(name=f"role {len(g.roles)}")


WORLDS = {"new": new, "used": used, "no_admin": no_admin, "community": community, "full": full}


def make(o):
    """`{"world": "new", "guild": 5, "owner": 7, "permissions": "8", "other_bot": "Music", "onboarding": ["general"],
    "members": [{"id": .., "roles": [..]}]}`: `onboarding` are the channels it shows to every new member.
    Ids follow from the guild's, so two tests on one database never share one."""
    gid = int(o.get("guild", 100000000000000009))
    ids = iter(range(500_000_000_000_000_000 + gid % 10**11 * 100_000, R.ALL))
    g = Guild(gid, o.get("owner", 200000000000000001), lambda: next(ids))
    WORLDS[o["world"]](g, {**o, "permissions": int(o.get("permissions") or 0)})
    # Another bot, added after Brim: its own role is below Brim's and holds nothing.
    if o.get("other_bot"):
        g.add_role(name=o["other_bot"], permissions=0, position=1, managed=True, tags={"bot_id": "9"})
    if o.get("onboarding"):
        g.info["features"] = [*{*g.info["features"], "COMMUNITY"}]
        g.shown = [c["id"] for c in g.channels if c["name"] in o["onboarding"]]
    for m in o.get("members", []):
        g.add_member({"id": str(m["id"]), "username": m.get("username", f"user{m['id']}"), "bot": m.get("bot", False)}, m.get("roles", []))
    g.twofa = bool(o.get("twofa"))
    g.info["mfa_level"] = int(g.twofa)
    return g
