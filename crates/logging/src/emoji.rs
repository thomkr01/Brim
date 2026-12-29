//! Brim's custom emojis, the one place that maps them to ids. The SVG sources are in
//! `assets/icons`; the bot uploads them as application emojis at start (`app_emojis.rs`) and
//! calls [`load`] with their ids. An emoji that was not uploaded shows its Unicode fallback, so a
//! fresh or self-hosted bot still works.
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt,
    sync::{LazyLock, RwLock},
};
use twilight_model::{
    channel::message::{component::Button, EmojiReactionType},
    id::Id,
};

static IDS: LazyLock<RwLock<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// Stores the application's emojis as (name, id), in place of the list before.
pub fn load(ids: impl IntoIterator<Item = (String, u64)>) {
    let ids = ids.into_iter().collect();
    *IDS.write().unwrap_or_else(|e| e.into_inner()) = ids;
}

#[derive(Clone, Copy)]
pub struct Emoji {
    /// File name in `assets/icons` and the emoji's name on Discord.
    pub name: &'static str,
    pub fallback: &'static str,
}

impl Emoji {
    fn id(self) -> Option<u64> {
        id_of(self.name)
    }

    /// Puts the emoji on a button and drops the fallback from its label. Without the uploaded
    /// emoji the button keeps its text label, since symbols like `‹` are not valid button emojis.
    pub fn on(self, mut b: Button) -> Button {
        if let Some(id) = self.id() {
            b.emoji = Some(EmojiReactionType::Custom {
                animated: false,
                id: Id::new(id),
                name: Some(self.name.into()),
            });
            b.label = b
                .label
                .map(|l| l.replace(self.fallback, "").trim().to_owned())
                .filter(|l| !l.is_empty());
        }
        b
    }
}

/// `<:name:id>` in message text, or the fallback.
impl fmt::Display for Emoji {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.id() {
            Some(id) => write!(f, "<:{}:{id}>", self.name),
            None => f.write_str(self.fallback),
        }
    }
}

impl From<Emoji> for String {
    fn from(e: Emoji) -> Self {
        e.to_string()
    }
}

/// The id of the uploaded Brim emoji `name`.
pub fn id_of(name: &str) -> Option<u64> {
    IDS.read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .copied()
}

/// The `name` of a `{e:name}` tag, the way server owners write Brim emojis in their own text.
pub fn tag_name(tag: &str) -> Option<&str> {
    let n = tag.strip_prefix("{e:")?.strip_suffix('}')?;
    let ok = (1..=32).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    ok.then_some(n)
}

/// A button's emoji field for `text`: a `{e:name}` tag as the uploaded emoji (none until it is
/// uploaded), any other text as a typed emoji. Empty text is none.
pub fn button_json(text: &str) -> Option<serde_json::Value> {
    match tag_name(text) {
        Some(n) => id_of(n).map(|id| serde_json::json!({"id": id.to_string(), "name": n})),
        None if !text.is_empty() => Some(serde_json::json!({"name": text})),
        None => None,
    }
}

/// Text with each `{e:name}` tag as the uploaded emoji; a tag for one that is not uploaded is
/// left out. Other text, braces included, stays as it is.
pub fn fill(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("{e:") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find('}').map_or(rest.len(), |i| i + 1);
        let mut skip = end;
        match tag_name(&rest[..end]) {
            Some(n) => {
                if let Some(id) = id_of(n) {
                    out.push_str(&format!("<:{n}:{id}>"));
                } else if rest[end..].starts_with(' ') {
                    // Left out with its space, so a line does not start with a stray one.
                    skip += 1;
                }
            }
            None => out.push_str(&rest[..end]),
        }
        rest = &rest[skip..];
    }
    out.push_str(rest);
    out
}

/// [`fill`] in every text of `v`.
pub fn fill_all(v: &mut Value) {
    match v {
        Value::String(s) => *s = fill(s),
        Value::Array(a) => a.iter_mut().for_each(fill_all),
        Value::Object(o) => o.values_mut().for_each(fill_all),
        _ => {}
    }
}

/// [`fill`], then trim, when `v` is a text.
pub fn fill_text(v: &mut Value) {
    if let Some(t) = v.as_str() {
        *v = Value::String(fill(t).trim().into());
    }
}

/// [`fill_text`] on the title, description, footer and fields of each embed of `m`.
pub fn fill_embeds(m: &mut Value) {
    // `get_mut`: `["key"]` on a mutable value adds the missing key as null, which Discord refuses.
    for e in m
        .get_mut("embeds")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        for p in ["/title", "/description", "/footer/text"] {
            e.pointer_mut(p).map(fill_text);
        }
        for f in e
            .get_mut("fields")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            f.get_mut("name").map(fill_text);
            f.get_mut("value").map(fill_text);
        }
    }
}

const fn e(name: &'static str, fallback: &'static str) -> Emoji {
    Emoji { name, fallback }
}

pub const ARROW: Emoji = e("right_sort", "▸");
pub const YES: Emoji = e("success", "✅");
pub const NO: Emoji = e("error", "❌");
/// An option that was not used, or a DM that did not arrive.
pub const UNSET: Emoji = e("checkbox_off", "❎");
pub const DETAILS: Emoji = e("note", "🗒️");
pub const REASON: Emoji = e("reason", "📄");
pub const MODERATOR: Emoji = e("moderator_field", "👤");
pub const MEMBER: Emoji = e("member", "👤");
pub const AGE: Emoji = e("account_age", "🎂");
pub const TARGET: Emoji = e("target", "🎯");
pub const QUARANTINED: Emoji = e("quarantine_role", "🧍");
pub const PANIC: Emoji = e("panic", "🛑");
pub const LOCKDOWN: Emoji = e("lockdown", "🔒");
pub const LOCK: Emoji = e("lock", "🔒");
pub const UNLOCK: Emoji = e("unlock", "🔓");
pub const ANNOUNCE: Emoji = e("announcement", "📢");
pub const HELP: Emoji = e("help", "🛟");
pub const ONLINE: Emoji = e("online_dot", "🟢");
pub const CHEVRON: Emoji = e("chevron_right", "❯");
pub const LINK: Emoji = e("external_link", "↗");
pub const RUNNING: Emoji = e("loading", "▶");
pub const WAITING: Emoji = e("pending", "▫");
pub const PAGE_FIRST: Emoji = e("page_first", "≪");
pub const PAGE_PREV: Emoji = e("page_prev", "‹");
pub const PAGE_NEXT: Emoji = e("page_next", "›");
pub const PAGE_LAST: Emoji = e("page_last", "≫");
pub const CLOSE: Emoji = e("close", "✖");
pub const ON: Emoji = e("toggle_on", "🟢");
pub const OFF: Emoji = e("toggle_off", "🔴");
pub const ANTI_NUKE: Emoji = e("anti_nuke", "▸");
pub const HEAT: Emoji = e("heat", "▸");
pub const VERIFICATION: Emoji = e("verification", "▸");
pub const JOIN_GATE: Emoji = e("join_gate", "▸");
pub const JOIN_RAID: Emoji = e("join_raid", "▸");
pub const PERSISTENCE: Emoji = e("quarantine", "▸");
pub const LATENCY: Emoji = e("duration", "▸");
pub const UPTIME: Emoji = e("clock", "▸");
pub const RESOURCES: Emoji = e("analytics", "▸");
pub const RAM: Emoji = e("database", "▸");
pub const CPU: Emoji = e("meter_high", "▸");
pub const SIZE: Emoji = e("stats", "▸");
pub const SERVERS: Emoji = e("server", "▸");

pub const CLOCK: Emoji = e("clock", "▸");

/// Icons for the first line or title of a message; the fallback is the Unicode emoji it replaced.
pub const KICK: Emoji = e("kick", "👢");
pub const PURGE: Emoji = e("purge", "🧹");
pub const BAN: Emoji = e("ban", "⛔");
pub const TIMEOUT: Emoji = e("timeout", "⏳");
pub const CHAIN: Emoji = e("link", "🔗");
pub const CAPTCHA: Emoji = e("captcha", "🧩");
pub const APPEAL: Emoji = e("appeal", "📨");
pub const REPLY: Emoji = e("reply", "💬");
pub const QUESTION: Emoji = e("question", "❓");
pub const KEY: Emoji = e("key", "🔑");
pub const FINGERPRINT: Emoji = e("fingerprint", "🔐");
pub const ALARM: Emoji = e("alarm", "🚨");
pub const BOT: Emoji = e("bot", "🤖");
pub const RAID_ALERT: Emoji = e("suspicion", "🕵");
pub const VOICE: Emoji = e("voice_join", "🎙");
pub const PIN: Emoji = e("pin", "📌");
pub const WHITELIST: Emoji = e("whitelist", "📋");
pub const TRASH: Emoji = e("trash", "🗑️");
pub const REFRESH: Emoji = e("refresh", "🔄");

pub const TICKET: Emoji = e("modmail", "📨");
pub const TICKET_NEW: Emoji = e("modmail_new", "📬");
pub const TICKET_REPLY: Emoji = e("modmail_reply", "💬");
/// The Enter button of a giveaway; the default of the button emoji setting as `{e:giveaway_enter}`.
pub const GIVEAWAY_ENTER: Emoji = e("giveaway_enter", "🎫");
pub const TROPHY: Emoji = e("trophy", "🏆");
pub const STAR_FOUR: Emoji = e("star_four", "✨");
pub const STAR_FOUR_HOLLOW: Emoji = e("star_four_hollow", "✨");
pub const MAILBOX: Emoji = e("mailbox", "📪");
pub const TICKET_CLOSE: Emoji = e("modmail_close", "📪");
pub const TICKET_BLOCK: Emoji = e("modmail_block", "⛔");

pub const SHIELD: Emoji = e("shield_check", "🛡️");
pub const CRITICAL: Emoji = e("shield_x", "⛔");
pub const WARNING: Emoji = e("warning", "⚠️");
pub const TIP: Emoji = e("info", "ℹ️");

/// Label word → icon name for [`for_label`]; first match wins.
const BY_WORD: &[(&str, &str)] = &[
    ("kicked", "kick"),
    ("revert", "restore"),
    ("recreat", "backup"),
    ("responsible", "moderator_field"),
    ("moderator", "moderator_field"),
    ("executor", "moderator_field"),
    ("inviter", "invite"),
    ("closed by", "moderator_field"),
    ("opened by", "member"),
    ("owner", "owner"),
    ("author", "member"),
    ("attachment", "attachments"),
    ("sent", "send"),
    ("username", "nickname"),
    ("nick", "nickname"),
    ("rate limit", "slowmode"),
    ("user limit", "members"),
    ("member", "member"),
    ("user", "member"),
    ("target", "target"),
    ("channel", "channel_text"),
    ("roles added", "role_add"),
    ("roles removed", "role_remove"),
    ("role", "role"),
    ("permission", "permissions"),
    ("additions", "plus"),
    ("removals", "minus"),
    ("type", "tag"),
    ("explicit", "nsfw_filter"),
    ("notification", "notifications_feed"),
    ("message id", "message_id"),
    ("content", "message"),
    ("message", "message"),
    ("reason", "reason"),
    ("case", "case"),
    ("action", "settings"),
    ("duration", "duration"),
    ("uptime", "clock"),
    ("creat", "account_age"),
    ("joined", "joined_date"),
    ("invite", "invite_code"),
    ("position", "position"),
    ("name", "nickname"),
    ("tag", "tag"),
    ("topic", "reason"),
    ("nsfw", "nsfw_filter"),
    ("slowmode", "slowmode"),
    ("emoji", "emoji"),
    ("webhook", "webhook"),
    ("avatar", "avatar_field"),
    ("badge", "nitro_badge"),
    ("bot", "bot"),
    ("count", "counting"),
    ("strike", "warn_points"),
    ("rule", "rules"),
    ("factor", "heat"),
    ("error", "error"),
    ("result", "logs"),
    ("appeal", "appeal"),
    ("banned", "ban"),
    ("timed out", "timeout"),
    ("quarantine", "quarantine"),
    ("server", "server"),
    ("version", "info"),
    ("suspicious", "suspicious_account"),
    ("whitelist", "whitelist"),
    ("warn", "warn_points"),
    ("same ip", "fingerprint"),
    ("categor", "category"),
    ("accessor", "avatar_field"),
    ("price", "coin"),
    ("communication", "timeout"),
    ("mention", "mentions"),
    ("color", "palette"),
    ("colour", "palette"),
    ("afk", "idle_dot"),
    ("verification", "verification"),
    ("code", "invite_code"),
    ("mute", "mute"),
    ("deaf", "mute"),
    ("bitrate", "channel_voice"),
    ("sticker", "sticker"),
    ("banner", "image"),
    ("icon", "image"),
    ("splash", "image"),
    ("descr", "reason"),
    ("id", "user_id"),
];

/// The icon in front of a `**Label:**` line, matched on words in the label (first match wins),
/// per-field icons. Unknown labels keep the plain arrow.
pub fn for_label(label: &str) -> Emoji {
    let l = label.to_ascii_lowercase();
    // Keys match at the start of a word, so "Account" is not "count" and "Essential" is not
    // "sent". "id" must be the whole word, or "identity" would match.
    let word = |w: &str| {
        l.match_indices(w).any(|(i, _)| {
            let b = l.as_bytes();
            let start = i == 0 || !b[i - 1].is_ascii_alphanumeric();
            let end = w != "id" || b.get(i + 2).is_none_or(|c| !c.is_ascii_alphanumeric());
            start && end
        })
    };
    BY_WORD
        .iter()
        .find(|(w, _)| word(w))
        .map_or(ARROW, |&(_, name)| e(name, "▸"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_then_uses_ids() {
        let b = || Button {
            id: None,
            custom_id: Some("x".into()),
            disabled: false,
            emoji: None,
            label: Some("View Message ↗".into()),
            style: twilight_model::channel::message::component::ButtonStyle::Link,
            url: None,
            sku_id: None,
        };
        assert_eq!(YES.to_string(), "✅");
        assert_eq!(LINK.on(b()).label.as_deref(), Some("View Message ↗"));
        load([("success".into(), 5), ("external_link".into(), 6)]);
        assert_eq!(YES.to_string(), "<:success:5>");
        // Tags in server text: one load per process, so checked here.
        assert_eq!(
            fill("{e:success} Open {e:nope} {x} {e:Bad} {e:"),
            "<:success:5> Open {x} {e:Bad} {e:"
        );
        // A tag that is not uploaded takes its space, so a line never starts with a stray one.
        assert_eq!(fill("a\n{e:nope} B"), "a\nB");
        assert_eq!(tag_name("{e:success}"), Some("success"));
        assert_eq!(tag_name("🎫"), None);
        assert_eq!(NO.to_string(), "❌");
        let l = LINK.on(b());
        assert_eq!(l.label.as_deref(), Some("View Message"));
        assert!(matches!(l.emoji, Some(EmojiReactionType::Custom { .. })));
        assert_eq!(for_label("Role Name").name, "role");
        assert_eq!(for_label("Id").name, "user_id");
        assert_eq!(for_label("Recreated").name, "backup");
        assert_eq!(for_label("Valid").name, "right_sort");
        assert_eq!(for_label("Account Accessories:").name, "avatar_field");
        assert_eq!(for_label("Essential Roles").name, "role");
        assert_eq!(for_label("Rate limit per user").name, "slowmode");
        assert_eq!(for_label("Message Id").name, "message_id");
        assert_eq!(for_label("Case").name, "case");
    }

    #[test]
    fn every_icon_has_an_svg() {
        let consts = [
            ARROW,
            YES,
            NO,
            REASON,
            MODERATOR,
            MEMBER,
            AGE,
            TARGET,
            QUARANTINED,
            PANIC,
            LOCKDOWN,
            HELP,
            ONLINE,
            CHEVRON,
            LINK,
            RUNNING,
            WAITING,
            PAGE_FIRST,
            PAGE_PREV,
            PAGE_NEXT,
            PAGE_LAST,
            CLOSE,
            ON,
            OFF,
            ANTI_NUKE,
            HEAT,
            VERIFICATION,
            JOIN_GATE,
            JOIN_RAID,
            PERSISTENCE,
            LATENCY,
            UPTIME,
            RESOURCES,
            RAM,
            CPU,
            SIZE,
            SERVERS,
            CLOCK,
            TICKET,
            TICKET_NEW,
            TICKET_REPLY,
            TICKET_CLOSE,
            TICKET_BLOCK,
            MAILBOX,
            GIVEAWAY_ENTER,
            TROPHY,
            STAR_FOUR,
            STAR_FOUR_HOLLOW,
            KICK,
            PURGE,
            BAN,
            TIMEOUT,
            CHAIN,
            CAPTCHA,
            APPEAL,
            REPLY,
            QUESTION,
            KEY,
            FINGERPRINT,
            ALARM,
            BOT,
            RAID_ALERT,
            VOICE,
            PIN,
            WHITELIST,
            TRASH,
            REFRESH,
        ];
        let names = consts
            .iter()
            .map(|e| e.name)
            .chain(BY_WORD.iter().map(|w| w.1));
        for n in names {
            let path = format!("{}/../../assets/icons/{n}.svg", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&path).exists(), "{n}.svg missing");
        }
    }

    /// The bot uploads one emoji for each icon file, so a `{e:name}` tag with no file shows
    /// nothing. Looks at every text and button in the code of the crates that post on Discord.
    #[test]
    fn every_emoji_tag_in_the_code_has_an_icon() {
        fn walk(dir: &std::path::Path, root: &str) {
            for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                if f.is_dir() {
                    walk(&f, root);
                    continue;
                }
                let code = std::fs::read_to_string(&f).unwrap();
                // Tests name tags that do not exist, on purpose.
                let code = code.split("\n#[cfg(test)]\nmod ").next().unwrap();
                for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                    for tag in line.split("{e:").skip(1) {
                        let Some((n, _)) = tag.split_once('}') else {
                            continue;
                        };
                        if !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                            let icon = format!("{root}/assets/icons/{n}.svg");
                            assert!(std::path::Path::new(&icon).exists(), "{f:?}: {{e:{n}}}");
                        }
                    }
                }
            }
        }
        let root = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
        for c in ["core", "logging", "bot", "dashboard"] {
            walk(format!("{root}/crates/{c}/src").as_ref(), &root);
        }
    }
}
