"""Discord's rules, one definition each: permission bits, the order of roles, error answers.
Beside each rule stands the page of Discord's API docs that says it. "Assumption" marks what the
docs leave open; the stricter reading is taken, so a test fails before a user does."""

# topics/permissions, "Bitwise Permission Flags"
BITS = {
    "CREATE_INSTANT_INVITE": 0, "KICK_MEMBERS": 1, "BAN_MEMBERS": 2, "ADMINISTRATOR": 3, "MANAGE_CHANNELS": 4,
    "MANAGE_GUILD": 5, "ADD_REACTIONS": 6, "VIEW_AUDIT_LOG": 7, "PRIORITY_SPEAKER": 8, "STREAM": 9,
    "VIEW_CHANNEL": 10, "SEND_MESSAGES": 11, "SEND_TTS_MESSAGES": 12, "MANAGE_MESSAGES": 13, "EMBED_LINKS": 14,
    "ATTACH_FILES": 15, "READ_MESSAGE_HISTORY": 16, "MENTION_EVERYONE": 17, "USE_EXTERNAL_EMOJIS": 18,
    "VIEW_GUILD_INSIGHTS": 19, "CONNECT": 20, "SPEAK": 21, "MUTE_MEMBERS": 22, "DEAFEN_MEMBERS": 23,
    "MOVE_MEMBERS": 24, "USE_VAD": 25, "CHANGE_NICKNAME": 26, "MANAGE_NICKNAMES": 27, "MANAGE_ROLES": 28,
    "MANAGE_WEBHOOKS": 29, "MANAGE_GUILD_EXPRESSIONS": 30, "USE_APPLICATION_COMMANDS": 31,
    "REQUEST_TO_SPEAK": 32, "MANAGE_EVENTS": 33, "MANAGE_THREADS": 34, "CREATE_PUBLIC_THREADS": 35,
    "CREATE_PRIVATE_THREADS": 36, "USE_EXTERNAL_STICKERS": 37, "SEND_MESSAGES_IN_THREADS": 38,
    "USE_EMBEDDED_ACTIVITIES": 39, "MODERATE_MEMBERS": 40, "VIEW_CREATOR_MONETIZATION_ANALYTICS": 41,
    "USE_SOUNDBOARD": 42, "CREATE_GUILD_EXPRESSIONS": 43, "CREATE_EVENTS": 44, "USE_EXTERNAL_SOUNDS": 45,
    "SEND_VOICE_MESSAGES": 46, "SET_VOICE_CHANNEL_STATUS": 48, "SEND_POLLS": 49, "USE_EXTERNAL_APPS": 50,
    "PIN_MESSAGES": 51, "BYPASS_SLOWMODE": 52,
}
ALL = (1 << 64) - 1


def bits(*names):
    return sum(1 << BITS[n] for n in names)


# topics/permissions, the note under the flags: with server-wide 2FA on, these need 2FA on the account
# that owns the bot.
TWOFA = bits("KICK_MEMBERS", "BAN_MEMBERS", "ADMINISTRATOR", "MANAGE_CHANNELS", "MANAGE_GUILD", "MANAGE_MESSAGES",
             "MANAGE_ROLES", "MANAGE_WEBHOOKS", "MANAGE_GUILD_EXPRESSIONS", "MANAGE_THREADS",
             "VIEW_CREATOR_MONETIZATION_ANALYTICS")

# Assumption: what Discord gives @everyone on a new server. The docs do not list it; that it holds
# Mention everyone was seen on a real new server.
EVERYONE = bits("CREATE_INSTANT_INVITE", "ADD_REACTIONS", "STREAM", "VIEW_CHANNEL", "SEND_MESSAGES", "EMBED_LINKS",
                "ATTACH_FILES", "READ_MESSAGE_HISTORY", "MENTION_EVERYONE", "USE_EXTERNAL_EMOJIS", "CONNECT",
                "SPEAK", "USE_VAD", "CHANGE_NICKNAME", "USE_APPLICATION_COMMANDS", "REQUEST_TO_SPEAK",
                "CREATE_PUBLIC_THREADS", "CREATE_PRIVATE_THREADS", "USE_EXTERNAL_STICKERS",
                "SEND_MESSAGES_IN_THREADS", "USE_EMBEDDED_ACTIVITIES", "USE_SOUNDBOARD", "CREATE_GUILD_EXPRESSIONS",
                "CREATE_EVENTS", "USE_EXTERNAL_SOUNDS", "SEND_VOICE_MESSAGES", "SEND_POLLS", "USE_EXTERNAL_APPS")

MAX_ROLES = 250  # topics/opcodes-and-status-codes, code 30005. Assumption: @everyone counts.
MAX_CHANNELS = 500  # the same page, code 30013. Assumption: categories count.
MAX_IN_CATEGORY = 50  # resources/channel, "Channel Structure", parent_id
MAX_OVERWRITES = 1000  # opcodes-and-status-codes, code 30060
MAX_WEBHOOKS = 15  # the same page, code 30007
MAX_AUTOMOD = {1: 6, 3: 1, 4: 1, 5: 1, 6: 1}  # resources/auto-moderation, "Trigger Types"

TEXT, VOICE, CATEGORY, NEWS, STAGE, FORUM, MEDIA = 0, 2, 4, 5, 13, 15, 16  # resources/channel, "Channel Types"
CHANNEL_TYPES = {TEXT, VOICE, CATEGORY, NEWS, STAGE, FORUM, MEDIA}


class Refused(Exception):
    """An answer that is not a success: Discord's status, code and message."""

    def __init__(self, status, code, message, errors=None):
        super().__init__(message)
        self.status = status
        self.body = {"message": message, "code": code}
        if errors:
            self.body["errors"] = errors


# topics/opcodes-and-status-codes, "JSON Error Codes". The page gives the code and its meaning, not
# the status of each: 404 for an unknown thing, 403 for a missing permission and 400 for a limit are
# the page's own meanings of these statuses. The short messages are assumptions.
UNKNOWN = {"channel": (10003, "Unknown Channel"), "guild": (10004, "Unknown Guild"), "member": (10007, "Unknown Member"),
           "message": (10008, "Unknown Message"), "overwrite": (10009, "Unknown Overwrite"),
           "role": (10011, "Unknown Role"), "user": (10013, "Unknown User"), "webhook": (10015, "Unknown Webhook"),
           "ban": (10026, "Unknown Ban"), "rule": (10066, "Unknown Auto Moderation Rule")}


def unknown(what):
    return Refused(404, *UNKNOWN[what])


def missing_permissions():
    return Refused(403, 50013, "Missing Permissions")


def missing_access():
    return Refused(403, 50001, "Missing Access")


def two_factor():
    # Assumption: status 403; the docs name only the code.
    return Refused(403, 60003, "Two factor is required for this operation")


def limit_reached(code, message):
    return Refused(400, code, message)


def invalid(field, code, message):
    """reference, "Error Messages": 50035 names the field. Assumption: the inner codes and texts."""
    return Refused(400, 50035, "Invalid Form Body", {field: {"_errors": [{"code": code, "message": message}]}})


def category_full():
    return invalid("parent_id", "CHANNEL_PARENT_MAX_CHANNELS",
                   f"Maximum number of channels in category reached ({MAX_IN_CATEGORY})")


def one_parent():
    # resources/guild, "Modify Guild Channel Positions"
    return Refused(400, 40009, "Only one channel can have a parent_id modified at a time")


def ranked(roles, everyone):
    """Role ids from lowest to highest. resources/guild, "Modify Guild Role Positions": roles with the
    same position are sorted by id. Which id is higher was seen on a real server: the older one."""
    return [r["id"] for r in sorted(roles, key=lambda r: (r["id"] != everyone, r["position"], -int(r["id"])))]


def in_channel(base, overwrites, everyone, roles, member):
    """topics/permissions, "Permission Overwrites": the docs' own calculation, with the implicit rule
    that no View Channel leaves nothing."""
    if base & bits("ADMINISTRATOR"):
        return ALL
    p = base
    own = {o["id"]: (int(o["allow"]), int(o["deny"])) for o in overwrites}
    for group in ([everyone], [r for r in roles if r != everyone], [member]):
        allow = deny = 0
        for i in group:
            a, d = own.get(i, (0, 0))
            allow, deny = allow | a, deny | d
        p = (p & ~deny) | allow
    return p if p & bits("VIEW_CHANNEL") else 0
