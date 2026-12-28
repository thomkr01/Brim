//! Typed form fields per config section, served to the dashboard UI.
use brim_antinuke::Action as NukeAction;
use brim_automod::{
    heat::HeatCfg,
    join::{Action as GateAction, AltAction, Charset, Filter as GateFilter, GateCfg, VerifyCfg},
    strike::StrikeCfg,
};
use brim_core::{limits, sections::FILTERS_OFF_BY_DEFAULT};
use brim_logging::LogEvent;
use serde_json::{json, Value};

const LOG_KINDS: &[&str] = &[
    "message",
    "member",
    "role",
    "channel",
    "server",
    "invite",
    "webhook",
    "emoji",
    "sticker",
    "scheduled_event",
    "thread",
    "report",
    "auto_mod",
    "auto_mod_rule",
    "anti_nuke",
    "verification",
    "join_gate",
    "join_raid",
    "panic",
    "mod_command",
    "appeal",
    "voice",
    "temp_voice",
    "giveaway",
    "poll",
    "user",
];

fn f(path: &str, kind: &str) -> Value {
    json!({"path": path, "label": path.replace(['.', '_'], " "), "kind": kind})
}

/// The switches of "Restore after a nuke" on the Backups page, with their names. The Overview
/// row and its Fix read the same list.
pub(crate) const RESTORE: &[(&str, &str)] = &[
    ("restore", "Restore after a nuke"),
    ("restore_roles", "Restore deleted roles"),
    ("delete_roles", "Delete created roles"),
    ("restore_channels", "Restore deleted channels"),
    ("delete_channels", "Delete created channels"),
    ("delete_webhooks", "Delete created webhooks"),
];

/// `f` placed in a named card instead of the one its path prefix would give.
fn fg(group: &str, path: &str, kind: &str) -> Value {
    let mut v = f(path, kind);
    v["group"] = json!(group);
    v
}

/// Shows `default` for a field the stored config leaves out (matches the Rust `Default`).
fn dv(mut v: Value, default: impl Into<Value>) -> Value {
    v["default"] = default.into();
    v
}

/// The short grey hint inside an empty field: what Brim does when the field is left empty. Every
/// text and number field that may be empty has one (test `every_empty_field_has_a_hint`).
fn em(mut v: Value, hint: &str) -> Value {
    v["empty"] = json!(hint);
    v
}

/// Puts a field on a dashboard page of its section (no page: the General page).
fn pg(mut v: Value, page: &str) -> Value {
    v["page"] = json!(page);
    v
}

/// Overrides the label the field shows (default: the last path segment).
fn ti(mut v: Value, title: &str) -> Value {
    v["title"] = json!(title);
    v
}

/// The cards of the misc section on Moderation > Settings (page "moderation").
const MOD_SETTINGS: &[&str] = &[
    "Moderation commands",
    "Auto moderation",
    "Auto warn actions",
    "Members",
    "Appeals",
    "Invites",
];

const RETENTION_HELP: &str = "Older records are deleted from Brim's database within an hour; logs already posted in Discord stay. 0 keeps them until staff delete them; otherwise at least 30 days. The newest case and ticket and the current config always stay. Changing this needs the owner or an Extra Owner and 2FA.";

const SPAM_FLAG_HELP: &str = "Discord sets this flag on accounts it thinks are spammers. Discord does not document it, can change it without notice, and it can be wrong.";

/// Help text, shown behind the field's info icon.
fn hp(mut v: Value, help: &str) -> Value {
    v["help"] = json!(help);
    v
}

/// A warning shown under the field, in full (not behind the info icon).
fn wn(mut v: Value, warn: &str) -> Value {
    v["warn"] = json!(warn);
    v
}

/// Turning a switch off asks first, with this text.
fn co(mut v: Value, text: &str) -> Value {
    v["confirm_off"] = json!(text);
    v
}

/// A field stored in another section, shown on this section's page (saved with it).
fn sx(section: &str, mut v: Value) -> Value {
    v["section"] = json!(section);
    v
}

/// Verification modes that use the captcha card (Instant Access only during a join raid, so it rings red).
const IMAGE_MODES: &[&str] = &["Captcha", "Dm"];
/// Verification modes that show the helpful-notes switch (hidden for Website and Instant Access).
const NOTE_MODES: &[&str] = &["Captcha", "Dm", "SimpleCaptcha"];

/// `key` "only" hides the field and "used" rings its card red unless the value at `path` is one of `vals`.
fn unless(mut v: Value, key: &str, path: &str, vals: &[&str]) -> Value {
    v[key] = json!({"path": path, "in": vals});
    v
}

/// Hides the field unless the switch at `path` is on.
/// The label of an empty channel field whose empty value means a default channel. The form shows
/// only labels it knows (`form::NONE_LABELS`).
fn none_label(mut f: Value, label: &str) -> Value {
    f["none_label"] = json!(label);
    f
}

fn only_when_on(mut v: Value, path: &str) -> Value {
    v["only"] = json!({"path": path, "in": [true]});
    v
}

/// Log types as one channel picker each (true) or as cards added through a Customize dialog (false).
const LOG_TYPE_PICKERS: bool = false;

/// The card a Discord log event is listed under (also the category on the Customize list).
fn event_group(key: &str) -> &'static str {
    match key.split('_').next().unwrap_or_default() {
        "channel" | "channels" => "Channels",
        "message" => "Messages",
        "member" | "bot" | "user" => "Members",
        "role" => "Roles",
        "invite" => "Invites",
        "webhook" => "Webhooks",
        "emoji" => "Emojis",
        "sticker" => "Stickers",
        "thread" => "Threads",
        "auto" => "AutoMod rules",
        "poll" => "Polls",
        "stage" => "Stages",
        "boost" => "Server",
        "app" => "Apps",
        "guild" if key == "guild_update" => "Server",
        "guild" => "Scheduled events",
        _ => "Other",
    }
}

/// The category a Brim log type is listed under on the Customize list.
fn kind_group(k: &str) -> &'static str {
    match k {
        "auto_mod" | "auto_mod_rule" | "anti_nuke" | "verification" | "join_gate" | "join_raid"
        | "panic" => "Protection",
        "report" => "Moderation",
        _ => "Server events",
    }
}

/// "auto_mod" -> "Auto Mod".
fn title_case(k: &str) -> String {
    k.split('_')
        .map(|w| w[..1].to_uppercase() + &w[1..])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Customize dialog writing `{key: channel}` into the object at `path`: pick one option (or tick
/// several when `multi`), then one channel.
fn route_pick(group: &str, path: &str, opts: Vec<Value>, multi: bool) -> Value {
    let mut v = fg(group, path, "route_pick");
    v["options"] = json!(opts);
    v["multi"] = json!(multi);
    v
}

/// A choice field with its options; "" is the unset option.
fn choice(group: &str, path: &str, opts: &[&str]) -> Value {
    let mut v = fg(group, path, "choice");
    v["options"] = json!(opts);
    v
}

/// The giveaway banner: Brim's three pictures or none, shown as small pictures to click.
fn banner(group: &str, path: &str) -> Value {
    pictures(group, path, &["a", "b", "c", "none"])
}

/// Brim's banner pictures as small pictures to click.
fn pictures(group: &str, path: &str, opts: &[&str]) -> Value {
    let mut v = choice(group, path, opts);
    v["pictures"] = json!(true);
    v
}

/// Ticks several of `opts`; stored as an array of the ticked ones.
fn multi(group: &str, path: &str, opts: &[&str]) -> Value {
    let mut v = fg(group, path, "multi");
    v["options"] = json!(opts);
    v
}

/// One short line per option of a [`multi`] field, shown under its choices.
fn option_help(mut v: Value, lines: &[(&str, &str)]) -> Value {
    v["option_help"] = json!(lines);
    v
}

/// A switch that shows the other way round than it is stored: the stored key says "do not", the page says "do".
fn flip(mut v: Value) -> Value {
    v["flip"] = json!(true);
    v
}

/// A heat weight with its default and the "N messages before a timeout" helper.
fn heat_field(group: &str, w: &str, page: &str, noun: &str) -> Value {
    let heat = serde_json::to_value(HeatCfg::default()).unwrap_or_default();
    let mut v = pg(
        dv(fg(group, &format!("heat.{w}"), "float"), heat[w].clone()),
        page,
    );
    v["helper"] = json!({
        "noun": noun,
        "max": heat["max"],
        "decay": heat["decay_per_sec"],
        "strike_ms": StrikeCfg::default().strike_timeout_ms,
    });
    // 0 up to the max heat (`limits::float_range`); the form reads the max from the section.
    v["min"] = json!(0);
    v["max_path"] = json!("heat.max");
    v["max"] = heat["max"].clone();
    v
}

/// (filter key, dashboard page, card title).
const FILTERS: &[(&str, &str, &str)] = &[
    ("regular", "spam_text", "Regular message"),
    ("similar", "spam_text", "Similar message"),
    ("emojis", "spam_text", "Emojis"),
    ("newlines", "spam_text", "New lines"),
    ("chars_upper", "spam_text", "Characters (uppercase)"),
    ("chars_lower", "spam_text", "Characters (lowercase)"),
    ("zalgo", "spam_text", "Broken text (zalgo)"),
    ("suspicion", "spam_text", "Suspicion"),
    ("inactive_channel", "spam_text", "Inactive channel"),
    ("invites", "invites", "Invite links"),
    ("bad_sites", "malicious", "Bad websites"),
    ("scam_links", "malicious", "Scam links and login QR codes"),
    ("nsfw_links", "nsfw", "NSFW links"),
    ("nsfw_images", "nsfw", "NSFW images"),
    ("words.filter", "words", "Word blacklist"),
    ("links", "links", "Link blacklist"),
    ("mentions", "spam_mentions", "General"),
    ("attachments", "spam_attach", "General"),
];
/// Filters that act on every hit at once, whatever the heat (the instant parts of automod `heat.rs`).
/// Their heat still counts toward the Auto Timeouts.
const INSTANT_FILTERS: &[&str] = &[
    "invites",
    "bad_sites",
    "scam_links",
    "nsfw_links",
    "nsfw_images",
    "words.filter",
    "links",
];
/// Heat weights shown on the card of the filter they feed, with the helper's noun.
const HEAT_FOR: &[(&str, &str, &str)] = &[
    ("regular", "base", "messages"),
    ("similar", "similarity", "similar messages"),
    ("emojis", "per_emoji", "emojis"),
    ("newlines", "per_newline", "new lines"),
    ("chars_upper", "per_upper", "uppercase characters"),
    ("chars_lower", "per_lower", "lowercase characters"),
    ("chars_lower", "per_char", "characters past the free ones"),
    ("zalgo", "zalgo", "messages with broken text"),
    ("suspicion", "suspicious_account", "messages"),
    ("inactive_channel", "inactive_channel", "messages"),
    ("invites", "invite", "invites"),
    ("scam_links", "malicious", "scam links and bad websites"),
    // One weight for both NSFW filters: one field, on the links card (D5).
    ("nsfw_links", "nsfw", "NSFW links and images"),
    ("words.filter", "per_blacklisted_word", "blacklisted words"),
    ("links", "blacklisted_link", "blacklisted links"),
];
/// Mention and attachment kinds: (filter key, page, card title, heat weight, helper noun).
/// Their action lives on the tab's General card.
const SUBS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "mention_users",
        "spam_mentions",
        "@user mentions",
        "per_mention",
        "mentions",
    ),
    (
        "mention_roles",
        "spam_mentions",
        "@role mentions",
        "per_role_mention",
        "role mentions",
    ),
    (
        "mention_everyone",
        "spam_mentions",
        "@everyone mentions",
        "per_everyone",
        "@everyone mentions",
    ),
    ("embeds", "spam_attach", "Embeds", "per_embed", "embeds"),
    ("images", "spam_attach", "Images", "per_image", "images"),
    ("files", "spam_attach", "Files", "per_file", "files"),
    ("attach_links", "spam_attach", "Links", "per_link", "links"),
    (
        "stickers",
        "spam_attach",
        "Stickers",
        "per_sticker",
        "stickers",
    ),
];
/// "" leaves the decision to the strike system.
const FILTER_ACTIONS: &[&str] = &["delete", "warn", "timeout", "kick", "ban", ""];
/// Anti-nuke filter cards: (action, card title). Kicks count on the Ban card.
pub(crate) const NUKE_CARDS: &[(&str, &str)] = &[
    ("Ban", "Kicks & Bans"),
    ("RoleCreate", "Role creations"),
    ("RoleDelete", "Role deletions"),
    ("ChannelCreate", "Channel creations"),
    ("ChannelDelete", "Channel deletions"),
    ("ThreadDelete", "Thread & forum post deletions"),
    ("WebhookCreate", "Webhook creations"),
    ("WebhookDelete", "Webhook deletions"),
    ("Timeout", "Member timeouts"),
    ("RoleRemove", "Role removals from members"),
    ("ChannelUpdate", "Channel updates & invite deletions"),
    ("RoleUpdate", "Role renames"),
    ("EmojiDelete", "Emoji deletions"),
    ("StickerDelete", "Sticker deletions"),
    ("EmojiCreate", "Emoji creations"),
    ("StickerCreate", "Sticker creations"),
    ("SoundboardDelete", "Soundboard deletions"),
    ("ScheduledEventCreate", "Event creations & deletions"),
    ("IntegrationCreate", "App additions"),
    ("IntegrationDelete", "App removals"),
    ("GuildUpdate", "Server name & icon changes"),
    ("VoiceDisconnect", "Voice disconnects"),
    ("VoiceMove", "Voice moves"),
    ("AutoModRuleDelete", "AutoMod rule deletions"),
    ("AutoModRuleUpdate", "AutoMod rule updates"),
    ("Unban", "Unbans"),
];
const GATE_ACTIONS: &[&str] = &["Log", "Warn", "Timeout", "Kick", "Ban"];
/// Only a name can be fixed by renaming, so only the username filter offers Rename.
const NAME_ACTIONS: &[&str] = &["Log", "Rename", "Warn", "Timeout", "Kick", "Ban"];

/// The Join Raid card for accounts made at about the same time.
const MADE_CLOSE: &str = "Accounts made close together";
/// Its three numbers, a card in the page's Advanced part (`form.rs`).
const MADE_CLOSE_NUMBERS: &str = "Accounts made close together: numbers";

/// One choice for the three numbers behind [`MADE_CLOSE`], which stand under Advanced. It stores nothing of its own: a
/// choice writes the three, and three numbers that are no choice show as Custom.
fn made_close_choice() -> Value {
    let raid = brim_automod::join::RaidCfg::default();
    let of = |name: &str, min: usize, span: &str| json!({"name": name, "values": {"id_flag_min": min, "id_granularity": span, "id_margin_ms": raid.id_margin_ms}});
    let mut v = hp(
        ti(fg(MADE_CLOSE, "id_strictness", "preset"), "How strict"),
        "Normal flags 4 accounts made at about the same time. Strict flags 3, also when they were made on the same day. Loose flags 6 made within about an hour. The numbers behind it are under Advanced. Other numbers there show as Custom.",
    );
    v["presets"] = json!([
        of("Strict", 3, "Day"),
        of("Normal", raid.id_flag_min.unwrap_or(4), "Adaptive"),
        of("Loose", 6, "Hour"),
    ]);
    // What an empty value of the three means.
    v["base"] = json!("Normal");
    v
}

/// Typed form fields per section; paths mirror the serde types validated in `api::validate`.
/// Plain-language hover text for settings that are hard to read from their name: (section, path or
/// last path part, text). Shown by the info icon next to the field title.
const TIPS: &[(&str, &str, &str)] = &[
    (
        "joingate",
        "require_all",
        "Normally one matching filter is enough to stop a new member. With this on, a member is only stopped when ALL the filters you turned on match.",
    ),
    (
        "joingate",
        "exclude_trusted_bots",
        "Bots you or an Extra Owner add skip the checks. Bots added by anyone else are still checked.",
    ),
    (
        "joingate",
        "unauthorized_bot.enabled",
        "Someone without permission adds a bot to the server. Brim removes the bot right away.",
    ),
    (
        "joingate",
        "min_age_override_ms",
        "New accounts are often made for raids. Accounts younger than this are stopped at the door.",
    ),
    (
        "automod",
        "heat.max",
        "Every message adds \"heat\" to a member. When the heat reaches this number, the member gets a strike.",
    ),
    (
        "automod",
        "heat.decay_per_sec",
        "How fast heat cools down again. Higher means members can chat faster before they get a strike.",
    ),
    (
        "automod",
        "strike.multiplier_pct",
        "Each new strike in a short time makes the next timeout longer by this much. 200 % means it doubles.",
    ),
    (
        "automod",
        "strike.cap",
        "After this many strikes the member gets the longer timeout at the strike limit instead of the timeout per strike.",
    ),
    (
        "automod",
        "strike.reoffend_window_ms",
        "A strike this soon after a timeout at the strike limit gives that timeout again. After this time the count starts over.",
    ),
    (
        "automod",
        "strike.strike_expiry_ms",
        "How long a strike counts before the strike limit is reached. Each new strike starts the time again. When it ends, the count starts over.",
    ),
    (
        "automod",
        "heat.webhook_multiplier",
        "Messages from webhooks get this many times the heat, because spam bots often use webhooks. 1.5 is half as much again.",
    ),
    (
        "panic",
        "executors",
        "If this many accounts are quarantined in a short time, Brim treats it as an attack and starts Panic Mode. 0 turns this off.",
    ),
    (
        "panic",
        "heat_executors",
        "Same, but counted from members Auto Mod punished.",
    ),
    (
        "antinuke",
        "per_minute",
        "How many times one account may do this action (for example ban or delete a channel) before Brim stops it.",
    ),
    (
        "antinuke",
        "per_hour",
        "How many times one account may do this action (for example ban or delete a channel) before Brim stops it.",
    ),
    (
        "antinuke",
        "heat",
        "How much of the limit one action uses. 100 % means one action counts as reaching the limit.",
    ),
    (
        "joinraid",
        "voice.count",
        "How many different members must join a voice channel within the join history time before Brim treats it as a voice raid. One member joining again and again counts once.",
    ),
    (
        "joinraid",
        "voice.span_ms",
        "The time window Brim counts voice joins in. Moving between voice channels is not a join.",
    ),
    (
        "joinraid",
        "count",
        "How many members must join within the join history time before Brim treats it as a raid.",
    ),
    (
        "joinraid",
        "span_ms",
        "The time window Brim counts joins in. If the minimum trigger is reached within it, it is a raid.",
    ),
    (
        "joinraid",
        "id_flag_min",
        "Raid accounts are often made at the same moment. Brim looks for many joins whose accounts were created close together.",
    ),
    (
        "lockdown",
        "main_roles",
        "The roles normal members have. Lockdown takes the chat permissions away from these roles.",
    ),
    (
        "whitelist",
        "partner_channels",
        "Invite links from other servers, spam and @everyone pings are allowed here. Scam, NSFW, word and link filters still apply.",
    ),
    (
        "raider_list",
        "enabled",
        "The Raider List is a list of raider accounts Brim caught across many servers. The bot owner checks every entry before it is used. Your server sees only the category and a short note, never other servers' evidence.",
    ),
    (
        "raider_list",
        "action",
        "What Brim does when a listed account joins. Alert posts it in the mod log with Ban, Kick and Quarantine buttons.",
    ),
    (
        "raider_list",
        "lift_on_removal",
        "When the bot owner takes someone off the list, for example after an appeal, Brim lifts the ban it made here.",
    ),
    (
        "raider_list",
        "no_collect",
        "Brim sends the raiders it catches here to the bot owner, who checks them for the list. Off: nothing from this server is sent.",
    ),
];

/// The settings form of every section. Built once, because it never changes while the dashboard
/// runs and the Overview reads it once for each setting it lists.
pub fn schema() -> &'static [Value] {
    static SCHEMA: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(build)
}

fn build() -> Vec<Value> {
    let mut log = vec![
        ti(
            hp(
                pg(f("fallback", "channel"), "brim_essential"),
                "Every log that has no channel of its own goes here, except mod logs, voice logs and event sign-ups. A log type or event that has its own channel goes there instead. Ticket logs are set on the Tickets page, and appeals on the Appeals page.",
            ),
            "Brim logs",
        ),
        ti(
            pg(
                fg("Channels", "routes.mod_command", "channel"),
                "brim_essential",
            ),
            "Mod logs",
        ),
        ti(
            hp(
                pg(
                    fg("Channels", "config_changes", "channel"),
                    "brim_essential",
                ),
                "Changes that can weaken the protection of your server go to this channel. Empty: they go to the Brim logs channel. You see every change on the History page.",
            ),
            "Config changes",
        ),
        ti(
            hp(
                pg(
                    fg("Ignored", "ignored_channels", "channels"),
                    "brim_customize",
                ),
                "Discord event logs (messages, threads and the other server events) from these channels and their threads are not posted. Security and moderation logs still post.",
            ),
            "Ignored channels",
        ),
        ti(
            hp(
                pg(fg("Ignored", "ignored_roles", "roles"), "brim_customize"),
                "Discord event logs of changes made by members with these roles are not posted. Security and moderation logs still post.",
            ),
            "Ignored roles",
        ),
        ti(
            hp(
                pg(fg("Ignored", "ignored_users", "users"), "brim_customize"),
                "Discord event logs of changes made by these members are not posted. Security and moderation logs still post.",
            ),
            "Ignored members",
        ),
        ti(
            hp(
                pg(fg("Ignored", "ignore_embeds", "bool"), "brim_customize"),
                "Edited and deleted messages that have embeds are not logged.",
            ),
            "Ignore messages with embeds",
        ),
    ];
    // Appeal logs go to the Appeals page's channel (one appeal channel): no route of their own.
    let kinds = LOG_KINDS
        .iter()
        .filter(|k| !matches!(**k, "mod_command" | "appeal"))
        .map(|k| {
        let help = match *k {
            "report" => "Message reports by your members will go to this channel where you and your moderators can interact and deal with them.",
            "auto_mod" => "All automod actions from Brim will be sent to this channel.",
            "anti_nuke" => "All antinuke actions from Brim will be sent to this channel.",
            "verification" => "All verification results from Brim will be sent to this channel.",
            "join_gate" => "Join Gate logs will go to this channel.",
            "join_raid" => "Join raid triggers and results will be sent to this channel.",
            "panic" => "Panic mode triggers and results will be sent to this channel.",
            "voice" => "Voice joins, leaves and moves. Only logged once you pick a channel here.",
            "temp_voice" => "Temporary voice channels made, renamed and removed. Only logged once you pick a channel here.",
            "giveaway" => "Giveaways that need you: a problem with the message, a prize that was claimed or not claimed, or nobody could win. You see the rest on the History page.",
            "user" => "Members' own avatar, username and display name changes. To show the old value, Brim stores every member's last seen name and avatar while these logs are on (it reads the member list once a day), and deletes it when the member leaves, or 90 days after these logs are turned off.",
            _ => "Logs of this type will go to this channel instead of the Brim logs channel.",
        };
        (*k, help)
    });
    if LOG_TYPE_PICKERS {
        log.extend(kinds.map(|(k, help)| {
            pg(
                hp(fg("Log types", &format!("routes.{k}"), "channel"), help),
                "brim_customize",
            )
        }));
    } else {
        let opts: Vec<Value> = kinds
            .map(|(k, help)| json!({"key": k, "title": title_case(k), "help": help, "group": kind_group(k)}))
            .collect();
        log.push(pg(
            ti(
                route_pick("Log types", "routes", opts, false),
                "Custom log channels",
            ),
            "brim_customize",
        ));
    }
    let events: Vec<Value> = LogEvent::ALL
        .iter()
        .filter_map(|e| serde_json::to_value(e).ok()?.as_str().map(String::from))
        .map(|k| json!({"key": k, "title": title_case(&k), "group": event_group(&k)}))
        .collect();
    log.push(pg(
        ti(
            route_pick("Customize", "events", events, true),
            "Send several events to one channel",
        ),
        "discord_essential",
    ));
    log.extend(LogEvent::ALL.iter().map(|e| {
        let name = serde_json::to_value(e).unwrap_or(Value::Null);
        let key = name.as_str().unwrap_or_default();
        let group = event_group(key);
        pg(
            fg(group, &format!("events.{key}"), "channel"),
            "discord_essential",
        )
    }));
    let mut custom = fg("Logging types", "custom", "customs");
    custom["options"] = json!(LogEvent::ALL
        .iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
        .collect::<Vec<_>>());
    log.push(pg(custom, "discord_customize"));
    let mut nuke = vec![
        ti(fg("Status", "enabled", "bool"), "Use Anti Nuke"),
        ti(
            fg("Status", "prune", "bool"),
            "Detect and react to member prunes",
        ),
        ti(
            dv(fg("Status", "quarantine_hold", "bool"), true),
            "Punish anyone who touches a quarantined member",
        ),
        ti(
            fg("Status", "vanity_guard", "bool"),
            "Have Brim guard your server's vanity url",
        ),
        ti(
            dv(fg("Auto quarantine", "auto_quarantine", "bool"), true),
            "Use auto quarantine",
        ),
        hp(
            ti(
                fg("Auto quarantine", "quarantine_role", "role"),
                "Quarantine role",
            ),
            "Leave it empty and Auto Setup takes an unused role named Quarantine or makes one. Pick a role and Auto Setup removes all of its permissions and denies it in every channel.",
        ),
        hp(
            ti(
                fg("Auto quarantine", "quarantine_channel", "channel"),
                "Quarantine channel",
            ),
            "Optional. Pick a channel only staff can see. Quarantined members can then read and send plain text there, with a 2 minute slowmode, to talk to staff. No files, links, pings, reactions or threads. It is read only during a lockdown, panic mode or a raid. Leave it empty for no channel.",
        ),
        sx(
            "misc",
            hp(
                ti(
                    dv(fg("Auto quarantine", "enforce_quarantine_perms", "bool"), true),
                    "Always enforce Quarantine role permissions",
                ),
                "Brim keeps the right Quarantine role permissions in every channel. Turn it off only to set them by hand: Brim then leaves them, except in channels made while it protects the server.",
            ),
        ),
        sx(
            "misc",
            hp(
                ti(
                    fg("Dangerous roles", "enforce_permits", "bool"),
                    "Remove dangerous roles from members without permits",
                ),
                "Roles with dangerous permissions are taken from members who have no permit.",
            ),
        ),
        ti(
            fg("Auto quarantine", "monitor_public_roles", "bool"),
            "Monitor public roles",
        ),
        hp(
            ti(
                fg("Auto quarantine", "quarantine_whitelist", "users"),
                "Quarantine allow list",
            ),
            "Members that may change the roles of quarantined members.",
        ),
        hp(
            ti(
                fg("Ticket categories", "ticket_categories", "categories"),
                "Ticket categories",
            ),
            "Channels a bot (a ticket bot) creates or deletes in these categories never count. Members always count, and so does a channel moved in from elsewhere in the last hour.",
        ),
    ];
    for (a, title) in NUKE_CARDS {
        let action = NukeAction::ALL.into_iter().find(|x| format!("{x:?}") == *a);
        let (m, h, heat) = action
            .and_then(NukeAction::default_limit)
            .unwrap_or_default();
        let card = *title;
        let at = |k: &str, kind: &str, title: &str| {
            ti(
                pg(fg(card, &format!("limits.{a}.{k}"), kind), "limits"),
                title,
            )
        };
        let opt_in = action.is_some_and(NukeAction::opt_in);
        let mut first = dv(at("enabled", "bool", "Monitor this action"), !opt_in);
        if *a == "Ban" {
            first = hp(
                first,
                "We absolutely recommend not giving your staff members native Discord Ban/Kick permissions, force them to use the bot's kick and ban commands that are supervised by the antinuke.",
            );
        }
        if *a == "WebhookCreate" {
            first = hp(
                first,
                "Tracking webhooks created by people is very important.",
            );
        }
        nuke.push(first);
        // A heat-only card has no caps to set.
        if !action.is_some_and(NukeAction::heat_only) {
            nuke.extend([
                dv(at("per_minute", "int", "Minute limit"), m),
                dv(at("per_hour", "int", "Hour limit"), h),
            ]);
        }
        nuke.push(hp(
            dv(at("heat", "int", "Heat per action"), heat),
            "Only counts when Panic Mode and its heat option are on.",
        ));
    }
    let mut auto = vec![
        ti(fg("Status", "enabled", "bool"), "Use Auto Mod"),
        hp(
            ti(dv(fg("Status", "test_mode", "bool"), false), "Test mode"),
            "Brim only logs what Auto Mod would do. It deletes no messages, gives no strikes and punishes nobody. It also holds back Brim's own actions on Discord AutoMod rules, but Discord still blocks what those rules match. Turn it off when the log looks right.",
        ),
        ti(
            dv(fg("Status", "anti_spam", "bool"), true),
            "Use the anti spam",
        ),
        ti(
            dv(fg("Status", "monitor_webhooks", "bool"), true),
            "Monitor unwhitelisted webhooks",
        ),
        ti(
            dv(fg("Auto timeouts", "strike.enabled", "bool"), true),
            "Use the auto timeouts",
        ),
        ti(
            dv(
                fg("Auto timeouts", "strike.strike_timeout_ms", "int"),
                60_000,
            ),
            "Timeout per strike",
        ),
        ti(
            dv(fg("Auto timeouts", "strike.cap_timeout_ms", "int"), 660_000),
            "Timeout at the strike limit",
        ),
        ti(
            dv(fg("Auto timeouts", "strike.cap", "int"), 3),
            "Strike limit",
        ),
        ti(
            dv(
                fg("Auto timeouts", "strike.reoffend_window_ms", "int"),
                3_600_000,
            ),
            "Repeat within",
        ),
        ti(
            dv(
                fg("Auto timeouts", "strike.strike_expiry_ms", "int"),
                3_600_000,
            ),
            "Strike lasts",
        ),
        ti(
            dv(fg("Auto timeouts", "strike.multiply", "bool"), false),
            "Multiply timeouts",
        ),
        ti(
            dv(fg("Auto timeouts", "strike.multiplier_pct", "int"), 200),
            "Multiplier percentage",
        ),
        ti(
            dv(fg("Heat settings", "heat.max", "float"), 100.0),
            "Max heat",
        ),
        ti(
            dv(
                fg("Heat settings", "heat.decay_per_sec", "pct"),
                HeatCfg::default().decay_per_sec,
            ),
            "Cooling per second",
        ),
        ti(
            dv(fg("Heat settings", "heat.webhook_multiplier", "float"), 1.5),
            "Webhook heat",
        ),
        hp(
            ti(
                dv(
                    fg("Heat settings", "strike.reset_heat_on_timeout", "bool"),
                    false,
                ),
                "Set current heat to 0 after punishment",
            ),
            "The filter that generated the most heat is picked as the reason, and its action is used.",
        ),
        ti(
            fg("Auto lockdown", "auto_lockdown.enabled", "bool"),
            "Use auto lockdown",
        ),
        ti(
            dv(
                fg("Mentions lockdown", "auto_lockdown.mentions", "bool"),
                true,
            ),
            "Use the mentions auto lockdown trigger",
        ),
        hp(
            ti(
                dv(
                    fg("Mentions lockdown", "auto_lockdown.mention_count", "int"),
                    50,
                ),
                "Trigger count (mentions)",
            ),
            "While Anti Spam and its mentions filter are on, each member counts for about a third of this at most (17 of 50), so from 3 up it takes at least three members: the filter punishes one member's mass mention. Members the filter skips (whitelisted, or the filter off) count in full.",
        ),
        ti(
            dv(
                fg(
                    "Mentions lockdown",
                    "auto_lockdown.mention_window_ms",
                    "int",
                ),
                3_000,
            ),
            "Trigger count history",
        ),
        em(
            hp(
                ti(
                    fg("Strikes lockdown", "auto_lockdown.strikes", "int"),
                    "Lock at this strike number",
                ),
                "Empty: off.",
            ),
            "Off",
        ),
        hp(
            ti(
                fg("Auto slowmode", "auto_slowmode.enabled", "bool"),
                "Use the auto slowmode",
            ),
            "Gives a flooding channel a slowmode and puts the old one back when it is calm. Needs Anti Spam on and Manage Channels in the channel. Threads, spam-whitelisted and locked channels are skipped.",
        ),
        hp(
            ti(
                dv(fg("Auto slowmode", "auto_slowmode.channel_pct", "int"), 300),
                "Trigger (% of max heat)",
            ),
            "All messages in the channel add their heat to one pool. Each member adds at most max heat, so 300 needs at least three members, and the lowest value, 200, needs two. Bots, webhooks, members with the automod permit or on the spam whitelist, the Owner, Extra Owners and Trusted Admins add nothing.",
        ),
        hp(
            ti(
                dv(fg("Auto slowmode", "auto_slowmode.slowmode_secs", "int"), 5),
                "Slowmode (seconds)",
            ),
            "1 to 120 seconds: it is only meant to calm a flood for a moment. A slowmode staff set that is as high or higher is left alone.",
        ),
        ti(
            dv(fg("Auto slowmode", "auto_slowmode.min_on_secs", "int"), 60),
            "Minimum time on",
        ),
        hp(
            ti(
                dv(fg("Auto slowmode", "auto_slowmode.calm_secs", "int"), 120),
                "Calm time",
            ),
            "Off once the pool stayed under half the trigger this long. Changing the slowmode by hand ends it, unless you set exactly the auto value in Discord.",
        ),
    ];
    for (k, page, title) in FILTERS {
        let mut action = pg(
            ti(
                choice(title, &format!("filters.{k}.action"), FILTER_ACTIONS),
                "Trigger action",
            ),
            page,
        );
        action["none_label"] = json!("Strike system");
        // The bot's own default for the word blacklist is Warn (`WordsCfg::default`); the page shows the same.
        if *k == "words.filter" {
            action["default"] = json!("warn");
        }
        let instant = INSTANT_FILTERS.contains(k);
        action["instant"] = json!(instant);
        let use_it = if *k == "mentions" {
            "Consider mentions found in messages"
        } else if *k == "attachments" {
            "Consider attachments found in messages"
        } else {
            "Use this filter"
        };
        auto.extend([
            pg(
                dv(
                    ti(fg(title, &format!("filters.{k}.enabled"), "bool"), use_it),
                    !FILTERS_OFF_BY_DEFAULT.contains(k),
                ),
                page,
            ),
            action,
            // Only a Timeout has a length (owner decision Q33: no duration for Ban, Kick, Warn,
            // Delete; the strike system has its own).
            unless(
                em(
                    hp(
                        pg(
                            ti(
                                fg(title, &format!("filters.{k}.duration_secs"), "int"),
                                "Action duration",
                            ),
                            page,
                        ),
                        "Empty uses the default timeout from Moderation > Settings.",
                    ),
                    "Default timeout",
                ),
                "only",
                &format!("automod.filters.{k}.action"),
                &["timeout"],
            ),
        ]);
        auto.extend(
            HEAT_FOR
                .iter()
                .filter(|(f, ..)| f == k)
                .map(|(_, h, noun)| {
                    // One card holds two weights here: each says what it counts.
                    let name = match *h {
                        "per_lower" => "Heat per letter",
                        "per_char" => "Heat per extra character",
                        _ => "Heat added",
                    };
                    let mut v = ti(heat_field(title, h, page, noun), name);
                    v["helper"]["instant"] = json!(instant);
                    v
                }),
        );
    }
    for (k, page, title, w, noun) in SUBS {
        auto.extend([
            pg(
                dv(
                    ti(
                        fg(title, &format!("filters.{k}.enabled"), "bool"),
                        "Use this filter",
                    ),
                    true,
                ),
                page,
            ),
            ti(heat_field(title, w, page, noun), "Heat added"),
        ]);
    }
    auto.extend([
        pg(
            dv(
                ti(
                    fg("Similar message", "heat.similarity_floor", "pct"),
                    "Similarity ratio",
                ),
                0.8,
            ),
            "spam_text",
        ),
        pg(
            dv(
                ti(
                    fg("Characters (lowercase)", "heat.free_chars", "int"),
                    "Free characters",
                ),
                200,
            ),
            "spam_text",
        ),
        pg(
            dv(
                ti(
                    fg("Inactive channel", "filters.inactive_messages", "int"),
                    "Inactive messages",
                ),
                10,
            ),
            "spam_text",
        ),
        pg(
            dv(
                ti(
                    fg("Inactive channel", "filters.inactive_hours", "int"),
                    "Quiet hours",
                ),
                1,
            ),
            "spam_text",
        ),
        pg(
            dv(
                ti(
                    fg("General", "filters.mention_hour_cap", "int"),
                    "Hour cap (pings)",
                ),
                20,
            ),
            "spam_mentions",
        ),
        pg(
            ti(fg("NSFW links", "filters.nsfw_crawl_shorteners", "bool"), "Follow short links before checking"),
            "nsfw",
        ),
        pg(
            hp(
                dv(
                    ti(
                        fg("NSFW images", "filters.nsfw_threshold", "int"),
                        "Score to count as NSFW (%)",
                    ),
                    80,
                ),
                "Brim checks posted images, link previews and GIFs with its own model, on its own server; images are never stored or sent anywhere. Higher means fewer false hits but more missed images. Age-restricted channels are skipped.",
            ),
            "nsfw",
        ),
        pg(
            ti(
                fg("Word blacklist", "filters.words.strict", "list"),
                "Strict words",
            ),
            "words",
        ),
        pg(
            ti(
                fg("Word blacklist", "filters.words.wildcard", "list"),
                "Wildcard words",
            ),
            "words",
        ),
        pg(
            hp(
                ti(
                    fg("Word blacklist", "filters.words.regex", "lines"),
                    "Regex patterns",
                ),
                "One pattern per line, case-insensitive. Each matching pattern counts as one word.",
            ),
            "words",
        ),
        pg(
            hp(
                ti(
                    fg("Word blacklist", "filters.words.premade_profane", "bool"),
                    "Use premade list of profane words",
                ),
                "A short English list, matched as whole words. It is strict: common swear words also hit in harmless uses, such as film and game titles.",
            ),
            "words",
        ),
        pg(
            hp(
                ti(
                    fg("Word blacklist", "filters.words.premade_vulgar", "bool"),
                    "Use premade list of vulgar words",
                ),
                "A short English list, matched as whole words. It is strict: some words also have a harmless meaning, such as a bird or a Latin phrase.",
            ),
            "words",
        ),
        pg(
            hp(
                ti(
                    fg("Word blacklist", "filters.words.premade_racist", "bool"),
                    "Use premade list of racist words",
                ),
                "This list is empty: Brim ships no slurs, so turning it on blocks nothing. Add the words your community wants blocked to Strict words or Wildcard words above.",
            ),
            "words",
        ),
        pg(
            ti(
                fg(
                    "Word blacklist",
                    "filters.words.use_discord_automod",
                    "bool",
                ),
                "Use Discord's AutoMod keyword blacklist instead",
            ),
            "words",
        ),
        pg(
            ti(
                fg("Link blacklist", "filters.blacklisted_domains", "list"),
                "Links",
            ),
            "links",
        ),
    ]);
    let mut gate = vec![
        ti(fg("General", "enabled", "bool"), "Use Join Gate"),
        hp(
            ti(dv(fg("General", "test_mode", "bool"), false), "Test mode"),
            "Brim only logs what the Join Gate would do and punishes nobody. Join Raid, Verification and the Raider List still work. Turn it off when the log looks right.",
        ),
        ti(
            fg("General", "dm_punished", "bool"),
            "DM members when punished",
        ),
        ti(
            fg("General", "require_all", "bool"),
            "Act only when every enabled filter matches",
        ),
        hp(
            ti(
                dv(fg("General", "exclude_trusted_bots", "bool"), false),
                "Exclude bots added by the owner or an Extra Owner",
            ),
            "Bots added by the owner or an Extra Owner skip the account filters. Trusted Admins and other admins do not count. If one of those accounts is taken over, a bot added through it is let in. Keep this off unless you need it.",
        ),
    ];
    // (key, card, status label, filter whose default action the select shows).
    for (k, card, status, filter) in [
        (
            "unauthorized_bot",
            "Bot additions",
            "Target bots added by unauthorized members",
            GateFilter::UnauthorizedBot,
        ),
        (
            "unverified_bot",
            "Unverified bot additions",
            "Target Discord unverified bots added by anyone",
            GateFilter::UnverifiedBot,
        ),
        (
            "no_avatar",
            "No avatar",
            "Target accounts that have no profile pictures",
            GateFilter::NoAvatar,
        ),
        (
            "suspicious",
            "Suspicious account",
            "Target accounts Brim deems suspicious",
            GateFilter::Suspicious,
        ),
        (
            "invite_in_name",
            "Advertising name",
            "Target accounts with invite links in usernames",
            GateFilter::InviteInName,
        ),
        (
            "account_age",
            "Account age",
            "Target accounts younger than the minimum account age",
            GateFilter::AccountAge,
        ),
        (
            "username_filter",
            "Username",
            "Target accounts whose username matches your list",
            GateFilter::UsernameFilter,
        ),
        (
            "spammer",
            "Suspected spammer",
            "Target accounts Discord flags as likely spammers",
            GateFilter::SuspectedSpammer,
        ),
    ] {
        let name = filter == GateFilter::UsernameFilter;
        let on = ti(fg(card, &format!("{k}.enabled"), "bool"), status);
        gate.extend([
            if filter == GateFilter::SuspectedSpammer {
                hp(on, SPAM_FLAG_HELP)
            } else {
                on
            },
            hp(
                ti(
                    dv(
                        choice(
                            card,
                            &format!("{k}.action"),
                            if name { NAME_ACTIONS } else { GATE_ACTIONS },
                        ),
                        match filter.default_action() {
                            GateAction::Timeout(_) => "Timeout".to_string(),
                            a => format!("{a:?}"),
                        },
                    ),
                    "Trigger action",
                ),
                if name {
                    "Rename sets the nickname to Moderated Nickname. Kick is Discord's native kick feature, Timeout its native timeout."
                } else {
                    "Kick is Discord's native kick feature, Timeout its native timeout."
                },
            ),
        ]);
    }
    gate.extend([
        {
            // One duration with a unit; an unset value shows the days setting it replaces.
            let days = GateCfg::default().min_age_days;
            let mut v = ti(
                dv(
                    fg("Account age", "min_age_override_ms", "int"),
                    i64::from(days) * 86_400_000,
                ),
                "Minimum account age",
            );
            v["fallback"] = json!({"path": "min_age_days", "scale": 86_400_000});
            v
        },
        ti(
            dv(fg("Account age", "expose_min_age", "bool"), true),
            "Tell punished members the minimum age in the DM",
        ),
        ti(
            fg("Username", "username_post_join", "bool"),
            "Enable this filter POST join too",
        ),
        hp(
            ti(fg("Username", "username_strict", "list"), "Strict words"),
            "Exact match, case insensitive.",
        ),
        hp(
            ti(fg("Username", "username_terms", "list"), "Wildcard words"),
            "Contains; * matches anything. Names are sanitized before matching.",
        ),
    ]);
    let raid = vec![
        ti(fg("General", "enabled", "bool"), "Use Join Raid"),
        ti(dv(f("count", "int"), 10), "Joins that make a raid"),
        ti(dv(f("span_ms", "int"), 3 * 3_600_000), "Join history"),
        ti(f("suspicious_only", "bool"), "Suspicious accounts only"),
        ti(dv(f("active_ms", "int"), 1_800_000), "Trigger duration"),
        ti(f("string_patterns", "list"), "Flag names matching"),
        em(
            ti(
                f("flag_younger_than_ms", "int"),
                "Flag accounts younger than",
            ),
            "Off",
        ),
        ti(
            f("flag_no_avatar", "bool"),
            "Flag accounts without an avatar",
        ),
        hp(
            ti(
                f("flag_spammer", "bool"),
                "Flag accounts Discord marks as likely spammers",
            ),
            SPAM_FLAG_HELP,
        ),
        hp(
            ti(dv(fg(MADE_CLOSE, "id_flag", "bool"), true), "Flag accounts made close together"),
            "Flags joiners whose accounts were made at about the same time, as raid bots often are. On a busy server a group must also be a real part of the joins: the minimum matches plus 8% of them.",
        ),
        only_when_on(made_close_choice(), "joinraid.id_flag"),
        // Empty is the bot's own default (`RaidCfg`).
        ti(
            dv(
                fg(MADE_CLOSE_NUMBERS, "id_flag_min", "int"),
                brim_automod::join::RaidCfg::default().id_flag_min,
            ),
            "Minimum matches",
        ),
        ti(
            dv(
                choice(
                    MADE_CLOSE_NUMBERS,
                    "id_granularity",
                    &["Adaptive", "Hour", "Day", "Month"],
                ),
                "Adaptive",
            ),
            "Time span",
        ),
        // Same as RaidCfg::default; the field is not optional, so emptying it must not save null.
        ti(
            dv(fg(MADE_CLOSE_NUMBERS, "id_margin_ms", "int"), 60 * 60_000),
            "Extra margin",
        ),
        dv(
            choice(
                "Response",
                "action",
                &["Log", "Warn", "Timeout", "Kick", "Ban"],
            ),
            "Ban",
        ),
        hp(
            ti(fg("Response", "lock_on", "bool"), "Lock the server during a raid"),
            "The lock ends when the trigger duration ends, and the raid report says so.",
        ),
        only_when_on(
            ti(
                dv(
                    choice(
                        "Response",
                        "lock",
                        &["Server", "Blind", "Role", "All", "JoinKick", "JoinBan"],
                    ),
                    "Server",
                ),
                "Lock",
            ),
            "joinraid.lock_on",
        ),
        ti(fg("Response", "warned_roles", "roles"), "Roles to warn"),
        hp(
            ti(fg("Voice Raid", "voice.enabled", "bool"), "Use the voice raid trigger"),
            "Once it triggers, everyone who joins voice is disconnected until the trigger duration ends. Accounts younger than the Join Gate's minimum age also get the action below. Staff with any permit, bots and members on the Auto Mod spam whitelist are never flagged.",
        ),
        ti(
            dv(fg("Voice Raid", "voice.count", "int"), 8),
            "Minimum trigger (members)",
        ),
        ti(
            dv(fg("Voice Raid", "voice.span_ms", "int"), 10_000),
            "Join history",
        ),
        ti(
            dv(fg("Voice Raid", "voice.active_ms", "int"), 300_000),
            "Trigger duration",
        ),
        hp(
            ti(
                dv(
                    choice("Voice Raid", "voice.action", GATE_ACTIONS),
                    "Timeout",
                ),
                "Action",
            ),
            "A timeout here lasts 10 minutes.",
        ),
    ];
    let panic = vec![
        ti(
            dv(fg("Trigger", "executors", "int"), 0),
            // D70: 0 switches anti-nuke's Panic Mode trigger off on purpose; say so on the field.
            "Quarantines that start Panic mode (0 = off)",
        ),
        ti(fg("Trigger", "heat_algorithm", "bool"), "Panic on heat"),
        ti(
            dv(fg("Trigger", "heat_executors", "int"), 3),
            "Punished accounts to trip",
        ),
        ti(
            // "pct" like Auto Mod's decay: a float field steps by 1, and its range is 0.001-0.99.
            dv(fg("Trigger", "heat_decay", "pct"), 0.01),
            "Cooling per second",
        ),
        ti(
            dv(fg("Trigger", "window_secs", "int"), 600),
            "Counting window (seconds)",
        ),
        ti(
            dv(fg("Response", "duration_secs", "int"), 60),
            "How long Panic mode lasts",
        ),
        ti(
            dv(fg("Response", "lock_mod_commands", "bool"), true),
            "Lock moderation commands",
        ),
        ti(
            dv(fg("Response", "unlock_when_ending", "bool"), true),
            "Unlock the server when it ends",
        ),
        ti(
            dv(fg("Response", "lock_on_trigger", "bool"), true),
            "Lock the server on trigger",
        ),
        ti(
            dv(fg("Response", "load_backup", "bool"), true),
            "Load the latest backup when Panic mode starts",
        ),
        ti(fg("Response", "warned_roles", "roles"), "Roles to warn"),
        ti(
            fg("Response", "whitelisted_categories", "categories"),
            "Allowed categories",
        ),
    ];
    let mut backups = vec![
        ti(
            dv(f("enabled", "bool"), false),
            "Backups status: allow backups to be made manually and automatically",
        ),
        ti(dv(f("auto", "bool"), true), "Automatic backups"),
        dv(f("max_images", "int"), 10),
        ti(dv(f("interval_hours", "int"), 3), "Hours between backups"),
    ];
    for &(path, title) in RESTORE {
        backups.push(ti(dv(fg("Restore", path, "bool"), true), title));
    }
    let mut whitelist = vec![];
    for (tab, prefix) in [
        ("", ""),
        ("invites", "invites."),
        ("mentions", "mentions."),
        ("everyone", "everyone."),
    ] {
        for (key, card, kind) in [
            ("users", "Members", "users"),
            ("channels", "Channels", "channels"),
            ("categories", "Categories", "categories"),
            ("webhooks", "Webhooks", "list"),
        ] {
            let v = ti(fg(card, &format!("{prefix}{key}"), kind), card);
            whitelist.push(if tab.is_empty() { v } else { pg(v, tab) });
        }
    }
    whitelist.push(ti(
        fg("Partnering channels", "partner_channels", "channels"),
        "Partnering channels",
    ));
    // The wizard's whitelist step also holds these anti-nuke lists; page "wizard" keeps them off the whitelist tabs.
    for (path, kind, title) in [
        ("ticket_categories", "categories", "Categories"),
        ("quarantine_whitelist", "users", "Users"),
    ] {
        whitelist.push(sx("antinuke", pg(ti(f(path, kind), title), "wizard")));
    }
    let misc = vec![
        ti(dv(fg("Commands", "prefix", "text"), "t!"), "Prefix"),
        ti(
            dv(fg("Commands", "use_slash", "bool"), true),
            "Use slash commands",
        ),
        hp(
            ti(
                fg("Commands", "ignore_no_permit", "bool"),
                "Ignore commands from members without permits",
            ),
            "Commands from members without any permit get no answer.",
        ),
        hp(
            ti(fg("Replies", "compact_replies", "bool"), "Compact replies"),
            "Brim's message replies use small, compact embeds.",
        ),
        hp(
            ti(
                em(fg("Replies", "delete_replies_secs", "int"), "Never"),
                "Delete auto messages after",
            ),
            "Brim's automatic messages are deleted after this time.",
        ),
        hp(
            ti(
                em(
                    dv(fg("Appeals", "ban_appeal_message", "text"), ""),
                    brim_core::sections::APPEAL_NOTE,
                ),
                "Ban appeal message",
            ),
            "Shown to banned members with the appeal link.",
        ),
        hp(
            ti(
                fg("Members", "auto_dehoist", "bool"),
                "Remove symbols from the start of names",
            ),
            "Done on join and on every name change. Skipped: bots, the Owner, Extra Owners, quarantined members, members at or above Brim's role, and everyone while a raid, panic or lockdown runs.",
        ),
        hp(
            ti(
                dv(fg("Moderation commands", "confirm", "bool"), true),
                "Ask for a Yes/No confirmation when the target is given as an ID or a name",
            ),
            "A @mention is never asked about. Only the moderator who ran the command can press Yes or No, and the question closes after 10 seconds. Purge, hackbans and note sweeps ask too.",
        ),
        hp(
            ti(
                dv(fg("Moderation commands", "always_dm", "bool"), true),
                "DM members when they are punished or when a punishment is removed",
            ),
            "Punishment DMs are sent before the action, removal DMs (unquarantine, untimeout, unban) once it worked. If the member has closed DMs, the action still happens and the result shows DM-Members as not sent. Unban DMs usually fail because the member no longer shares a server with Brim. Auto Mod follows this switch too: it sends the DM before a kick or ban, and after a warn or timeout. Off: only ?dm sends one.",
        ),
        ti(
            fg("Moderation commands", "delete_invocation", "bool"),
            "Always delete the moderation execution messages for regular prefix commands",
        ),
        ti(
            fg("Moderation commands", "hide_staff_in_dms", "bool"),
            "Hide the staff member responsible when DMing the punished member",
        ),
        hp(
            ti(
                dv(fg("Moderation commands", "default_timeout_secs", "int"), 0),
                "Default timeout duration",
            ),
            "0 means 28 days",
        ),
        ti(
            dv(fg("Moderation commands", "ban_purge_days", "int"), 7),
            "Days purged on bans",
        ),
        ti(
            dv(
                fg(
                    "Moderation commands",
                    "remove_main_roles_on_timeout",
                    "bool",
                ),
                true,
            ),
            "Remove the main roles from the target on timeout",
        ),
        ti(
            dv(fg("Auto moderation", "show_reason_on_auto", "bool"), true),
            "Display the reason behind the auto punishment in the message Brim sends",
        ),
        ti(
            fg("Auto moderation", "purge_last_100", "bool"),
            "Always purge the punished member's messages from the last 5 minutes",
        ),
        ti(
            dv(fg("Auto warn actions", "auto_warn_actions", "bool"), true),
            "Issue an action once a member reaches certain points",
        ),
        ti(
            dv(fg("Auto warn actions", "warn_base_points", "int"), 5),
            "Points per warn",
        ),
        ti(
            fg("Auto warn actions", "warn_actions", "warn_actions"),
            "Actions at warn points",
        ),
        hp(
            ti(
                dv(fg("Invites", "invite_tracking", "bool"), true),
                "Track which invite each member joined with",
            ),
            "Needed for /invites. Brim needs the Manage Server permission to read invites.",
        ),
        hp(
            ti(
                dv(fg("Invites", "invites_public_top", "bool"), true),
                "Anyone can see the invite leaderboard",
            ),
            "Off: only members with a permit can use /invites top.",
        ),
        hp(
            ti(
                dv(fg("Invites", "invite_max_age_secs", "int"), 86_400),
                "Longest invite link lifetime",
            ),
            "Default and maximum for links made with /invites create. 0 means members may also pick never; at most 604800 (7 days).",
        ),
        hp(
            ti(
                dv(fg("Invites", "invite_max_uses", "int"), 0),
                "Most uses per invite link",
            ),
            "Default and maximum for links made with /invites create. 0 means members may also pick no limit; at most 100.",
        ),
        hp(
            ti(
                dv(fg("Message buttons", "answers_per_minute", "int"), 600),
                "Private answers a minute",
            ),
            "How many private answers the buttons and menus of your custom messages give in a minute in this server. A member still gets one answer from a button every 3 seconds. 30 to 600.",
        ),
        hp(
            ti(
                dv(
                    multi(
                        "Message buttons",
                        "info_kinds",
                        &[
                            "About Brim",
                            "Server info",
                            "My info",
                            "Protection numbers",
                            "Protection banner",
                            "Commands I can use",
                            "Bot ping and uptime",
                        ],
                    ),
                    [
                        "About Brim",
                        "Server info",
                        "My info",
                        "Protection numbers",
                        "Protection banner",
                        "Commands I can use",
                        "Bot ping and uptime",
                    ],
                ),
                "Info a button can show",
            ),
            "The kinds of info a button of a custom message can show to the member who presses it. An unticked kind answers that it is not shown here.",
        ),
        hp(
            ti(
                dv(
                    choice(
                        "Message buttons",
                        "info_period",
                        &["7 days", "30 days", "all time"],
                    ),
                    "30 days",
                ),
                "Protection numbers cover",
            ),
            "How far back the numbers of the protection info reach.",
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "cases_days", "int"), 0),
                    "Cases kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "proofs_days", "int"), 365),
                    "Verified proof kept for (days)",
                ),
                "The copies of members' messages that Brim stores on a case as verified proof. 0 keeps them as long as the case; otherwise at least 30 days. Proof that staff add stays with its case. Changing this needs the owner or an Extra Owner and 2FA.",
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "notes_days", "int"), 0),
                    "Staff notes kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "reports_days", "int"), 365),
                    "Handled reports kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "appeals_days", "int"), 365),
                    "Decided appeals kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "tickets_days", "int"), 365),
                    "Closed tickets kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "config_history_days", "int"), 0),
                    "Config history kept for (days)",
                ),
                RETENTION_HELP,
            ),
        ),
        sx(
            "retention",
            hp(
                ti(
                    dv(fg("Data kept", "forms_days", "int"), 365),
                    "Form answers kept for (days)",
                ),
                "Counted from when staff accept or deny it, or from when it was sent on a form that only collects answers. Answers that wait for a decision always stay. 0 keeps them until staff delete them; otherwise at least 30 days. Changing this needs the owner or an Extra Owner and 2FA.",
            ),
        ),
    ];
    // Moderation > Settings shows these cards of the section; the rest stays on Bot settings.
    let misc: Vec<Value> = misc
        .into_iter()
        .map(|v| match v["group"].as_str() {
            Some(g) if MOD_SETTINGS.contains(&g) => pg(v, "moderation"),
            _ => v,
        })
        .collect();
    let verification = vec![
        ti(
            fg("General", "enabled", "bool"),
            "Use Verification",
        ),
        hp(
            ti(
                fg("General", "quarantine_on_join", "bool"),
                "Quarantine user on join (not recommended)",
            ),
            "Legacy: every joiner sits in quarantine until they verify.",
        ),
        hp(
            ti(
                dv(fg("General", "replace_roles", "bool"), false),
                "Set autoroles instead of adding them",
            ),
            "On a pass the member's roles are replaced by the verification roles.",
        ),
        dv(
            ti(
                choice("General", "target", &["Everyone", "SuspiciousOnly"]),
                "Verification targets",
            ),
            "Everyone",
        ),
        hp(
            dv(
                ti(
                    choice(
                        "General",
                        "on_fail",
                        &["Nothing", "Kick", "Ban", "Quarantine"],
                    ),
                    "If they do not verify",
                ),
                "Kick",
            ),
            "Kick, Ban and Quarantine run when the time to verify ends after the join.",
        ),
        hp(
            ti(
                dv(fg("General", "audit_reason", "bool"), true),
                "Add a reason to the audit log when the time limit runs out",
            ),
            "Kicks, bans and quarantines at the time limit show \"Did not verify within the time limit\" in the server's audit log.",
        ),
        dv(
            ti(
                choice(
                    "General",
                    "mode",
                    &["Captcha", "Web", "Dm", "SimpleCaptcha", "Button"],
                ),
                "How members verify",
            ),
            "Captcha",
        ),
        unless(
            ti(
                dv(fg("General", "show_notes", "bool"), true),
                "Display helpful notes alongside the captcha",
            ),
            "only",
            "verification.mode",
            NOTE_MODES,
        ),
        unless(
            hp(
                ti(
                    dv(fg("General", "block_vpn", "bool"), false),
                    "Block VPNs and proxies",
                ),
                "Members on Tor, a VPN or a proxy are asked to turn it off before they can verify. Their IP is checked against free public lists on this server; the check stores it nowhere and sends it nowhere. (With Turnstile keys set, Cloudflare's captcha on the page sees the visitor's IP, as on any site that uses it.)",
            ),
            "only",
            "verification.mode",
            &["Web"],
        ),
        only_when_on(
            hp(
                ti(
                    dv(fg("General", "block_hosting", "bool"), true),
                    "Also block hosting networks",
                ),
                "Cloud and server providers (AWS, Google Cloud, Hetzner, OVH and others). Most VPNs and proxies run there. Someone on a work VPN may be refused until they turn it off.",
            ),
            "verification.block_vpn",
        ),
        unless(
            hp(
                ti(
                    dv(
                        fg("Alt account finder", "alt_finder", "bool"),
                        VerifyCfg::default().alt_finder,
                    ),
                    "Find possible alt accounts",
                ),
                "When a member verifies on the web page, Brim compares their network with the members of this server and logs a match in the Verification log. It stores only a keyed hash, never the address, while the member is in the server, and never compares with other servers.",
            ),
            "only",
            "verification.mode",
            &["Web"],
        ),
        only_when_on(
            hp(
                ti(
                    dv(
                        fg("Alt account finder", "alt_browser", "bool"),
                        VerifyCfg::default().alt_browser,
                    ),
                    "Also compare browsers",
                ),
                "On by default. The verify page keeps a random id in the member's browser and says so above the Verify button. A second account verified from the same browser is a match too, also on another network. Brim stores only a keyed hash of the id.",
            ),
            "verification.alt_finder",
        ),
        only_when_on(
            hp(
                ti(
                    dv(fg("Alt account finder", "alt_device", "bool"), false),
                    "Also compare devices",
                ),
                "The verify page makes a code from the member's device (screen, time zone, language and graphics) and says so above the Verify button. The member can verify without it. Phones of one model often give the same code, so a device match alone is only logged.",
            ),
            "verification.alt_finder",
        ),
        only_when_on(
            hp(
                dv(
                    ti(
                        choice("Alt account finder", "alt_action", &AltAction::NAMES),
                        "On a match",
                    ),
                    "Log",
                ),
                "Log: only the log. Hold: no roles until staff let the member in with /verify. Timeout uses the Join Gate's timeout length. Families, schools and phone networks share addresses, so start with Log.",
            ),
            "verification.alt_finder",
        ),
        only_when_on(
            hp(
                ti(
                    dv(fg("Alt account finder", "alt_both", "bool"), false),
                    "Also act on the other account",
                ),
                "Off: only the new account. Hold applies to the new account only. Owners, Extra Owners, Trusted Admins and bots are never acted on.",
            ),
            "verification.alt_finder",
        ),
        only_when_on(
            hp(
                none_label(
                    ti(
                        choice(
                            "Alt account finder",
                            "alt_ban_action",
                            &[&[""], &AltAction::NAMES[..]].concat(),
                        ),
                        "On a match with a banned member",
                    ),
                    "Same as on a match",
                ),
                "A match with a member this server banned is likely ban evasion. It is always marked in the log. This action is for the new account only.",
            ),
            "verification.alt_finder",
        ),
        em(
            ti(fg("General", "regen_ms", "int"), "New captcha image every"),
            "Off",
        ),
        hp(
            dv(
                ti(
                    fg("General", "time_limit_ms", "int"),
                    "Time to verify",
                ),
                120_000,
            ),
            "After a timeout or a quarantine the whole time limit starts again.",
        ),
        hp(
            ti(fg("General", "channel", "channel"), "Verification channel"),
            "If the verification channel is deleted, Brim makes a new one (up to 3 in 10 minutes), tells the owner, and quarantines whoever deleted it. The owner only gets a warning. So do Extra Owners and Trusted Admins the first time in a day.",
        ),
        ti(fg("General", "roles", "roles"), "Verification roles"),
        unless(
            ti(
                dv(fg("Captcha", "captcha.height", "int"), 100),
                "Captcha height",
            ),
            "used",
            "verification.mode",
            IMAGE_MODES,
        ),
        ti(
            dv(fg("Captcha", "captcha.width", "int"), 300),
            "Captcha width",
        ),
        ti(
            dv(fg("Captcha", "captcha.font_size", "int"), 40),
            "Font size",
        ),
        ti(
            dv(fg("Captcha", "captcha.font_color", "color"), "#32cf7e"),
            "Font color",
        ),
        ti(
            dv(fg("Captcha", "captcha.length", "int"), 6),
            "Captcha answer length",
        ),
        ti(
            dv(choice("Captcha", "captcha.charset", &Charset::NAMES), "AZ"),
            "Captcha characters",
        ),
        ti(
            dv(fg("Captcha", "captcha.trace", "bool"), true),
            "Show a colored trace that follows the captcha characters",
        ),
        ti(
            dv(fg("Captcha", "captcha.mixed", "bool"), true),
            "Add a mixed character under each captcha character",
        ),
        ti(
            dv(fg("Captcha", "captcha.spread", "bool"), true),
            "Show small spread-around characters to trick scripts",
        ),
        ti(
            dv(fg("Captcha", "captcha.decoy_color", "color"), "#646566"),
            "Decoy color",
        ),
    ];
    let tickets = vec![
        ti(
            fg("General", "enabled", "bool"),
            "Tickets on",
        ),
        hp(
            ti(fg("General", "category", "category"), "Ticket category"),
            "The server owner, the Owner and Trusted Admin roles and the roles of permits with Manage Tickets see and answer every new ticket. Without an Owner or Trusted Admin role, Extra Owners and Trusted Admins need one of the other roles or a Discord permission to see it.",
        ),
        hp(
            ti(
                fg("General", "log_channel", "channel"),
                "Ticket log channel",
            ),
            "Without a log channel, a closed ticket is deleted with no copy of the conversation.",
        ),
        ti(
            dv(fg("General", "full_log", "bool"), true),
            "Full conversation in the ticket log",
        ),
        hp(
            co(
                wn(
                    ti(
                        dv(fg("General", "public_channel", "bool"), true),
                        "Public ticket channel",
                    ),
                    "Turning this off deletes the channel.",
                ),
                "Brim deletes the #open-a-ticket channel and its panel message when you save.",
            ),
            "Brim keeps #open-a-ticket in the ticket category with the panel message. Members with a verification role (else the role named Member) see it and press the button. Everyone does when verification is off and there is no such role. Nobody can write or react there.",
        ),
        ti(
            fg("General", "ping_roles", "roles"),
            "Roles pinged on a new ticket",
        ),
        ti(
            fg("General", "ping_here", "bool"),
            "Ping @here on a new ticket",
        ),
        hp(
            ti(
                dv(fg("General", "ping_staff", "bool"), true),
                "Ping staff in a new ticket",
            ),
            "Pings the Staff role when it is on. Else the roles of the Moderators permit and every higher permit with Manage Tickets.",
        ),
        hp(
            ti(
                dv(fg("Advanced", "ping_staff_tickets_only", "bool"), false),
                "Ping only staff with Manage Tickets",
            ),
            "With the Staff role on: ping the roles of the permits with Manage Tickets, not the Staff role.",
        ),
        hp(
            ti(
                dv(
                    fg("Messages", "greeting", "text"),
                    brim_core::sections::DEFAULT_GREETING,
                ),
                "Greeting message",
            ),
            "Sent to the member when a ticket opens, also in a panel ticket whose panel has no greeting of its own. Empty sends none. A greeting you write yourself in Default messages is sent in its place. Tags: {member.username} {member.id} {member} {tk_type}",
        ),
        em(
            ti(dv(fg("Messages", "closing", "text"), ""), "Closing message"),
            "None",
        ),
        ti(
            fg("Replies", "anonymous", "bool"),
            "Anonymous replies by default",
        ),
        ti(
            fg("Replies", "command_only", "bool"),
            "Only the reply command reaches the member",
        ),
        ti(fg("New tickets", "paused", "bool"), "Pause new tickets"),
        em(
            ti(
                dv(fg("New tickets", "pause_reason", "text"), ""),
                "Reason shown to members",
            ),
            brim_core::sections::NO_PAUSE_REASON,
        ),
        {
            let mut v = ti(
                fg("Blacklist", "blocked", "users"),
                "Members who cannot open tickets",
            );
            v["cap"] = json!(brim_core::sections::MAX_BLOCKED);
            v
        },
        {
            let mut v = hp(
                ti(
                    dv(fg("Auto-close", "auto_close_hours", "int"), 0),
                    "Close a ticket after this many hours without a message",
                ),
                "One setting for the whole server, for DM and panel tickets. 0 = off. A new message from the member or staff stops the close.",
            );
            // The range `api::validate` enforces (at most 30 days).
            (v["min"], v["max"]) = (json!(0), json!(720));
            v
        },
        hp(
            ti(
                dv(
                    fg("General", "types", "list"),
                    json!(["Report a member", "Ban appeal", "Question", "Other"]),
                ),
                "Ticket types",
            ),
            "The member picks one when the ticket opens; if they skip it, staff pick at claim. Staff can change it any time, and every change goes to the ticket log. At most 25.",
        ),
        hp(
            ti(
                fg("General", "button_per_type", "bool"),
                "One button per ticket type",
            ),
            "On: a panel with no ticket type of its own shows one button for each type above (two types or more), and the member picks the type by pressing it. Off: one button per panel. A type name is the button label, so at most 80 characters. Save, and Brim edits the posted message.",
        ),
        {
            let mut v = ti(fg("Panels", "panels", "panels"), "Ticket panels");
            // The button card's defaults, so the UI keeps no copy of them.
            // With every default ticket type; the page leaves off one the server removed.
            v["panel_default"] = brim_core::sections::default_panels();
            hp(
                v,
                "Each panel is a button that opens a private ticket channel for the member and staff. The first one is the button in #open-a-ticket. To post the panels in another channel too, save, then post them on the Panels page.",
            )
        },
        hp(
            {
                let mut v = ti(fg("Snippets", "snippets", "snippets"), "Saved replies");
                v["cap"] = json!(brim_core::sections::MAX_SNIPPETS);
                v
            },
            "Sent with the snippet command in a ticket. Tags: {member.username} {member.id} {member} {tk_type}",
        ),
    ];
    let appeals = vec![
        ti(fg("General", "enabled", "bool"), "Appeals System Status"),
        ti(fg("General", "channel", "channel"), "Appeals channel"),
        // The bot's own default question, so an emptied form goes back to it.
        dv(
            fg("Appeal Form", "fields", "form"),
            brim_core::sections::AppealsCfg::default()
                .fields
                .iter()
                .map(|f| json!({"label": f.label, "long": f.long, "required": f.required, "options": f.options, "multi": f.multi, "min": f.min, "max": f.max}))
                .collect::<Vec<_>>(),
        ),
    ];
    [
        ("logging", "Logging", log),
        ("antinuke", "Anti Nuke", nuke),
        ("automod", "Auto Mod", auto),
        ("joingate", "Join Gate", gate),
        ("joinraid", "Join Raid", raid),
        (
            "lockdown",
            "Lockdown",
            vec![
                ti(f("main_roles", "roles"), "Main role for members"),
                ti(
                    dv(fg("Automatic lock", "channels", "bool"), true),
                    "Server channels",
                ),
                ti(
                    dv(fg("Automatic lock", "roles", "bool"), false),
                    "Server roles",
                ),
                ti(
                    dv(fg("Automatic lock", "joins", "bool"), false),
                    "Ban new members",
                ),
                ti(
                    dv(fg("Automatic lock", "pause_invites", "bool"), true),
                    "Pause invites and DMs in a kick lock",
                ),
                ti(
                    fg("Automatic lock", "voice", "bool"),
                    "Voice channels too",
                ),
            ],
        ),
        (
            "catch",
            "Golden channel",
            vec![
                ti(fg("General", "enabled", "bool"), "Use the Golden Channel"),
                hp(
                    ti(fg("General", "channel", "channel"), "Golden channel"),
                    "Anyone who writes here is punished, except the Owner, Extra Owners, Trusted Admins, members on its allow list and bots. Hacked accounts spam every channel, so they land here first.",
                ),
                hp(
                    dv(
                        ti(
                            choice("General", "action", &["Ban", "Softban", "Kick", "Timeout", "Log"]),
                            "Action",
                        ),
                        "Softban",
                    ),
                    "Softban bans and unbans at once, so the member can join again. Ban and softban delete the last 7 days of their messages. Kick and timeout delete the recent messages Auto Mod saw. Log is a test mode: it only logs.",
                ),
                ti(fg("General", "dm", "bool"), "DM the member first, with the appeal link"),
                ti(fg("General", "keep_top", "bool"), "Keep the channel in place (top of the server, or the bottom of Information)"),
                ti(fg("Allow list", "users", "users"), "Allowed members"),
            ],
        ),
        (
            "greetings",
            "Greetings",
            vec![
                hp(
                    dv(ti(fg("Greetings", "enabled", "bool"), "Greet new members"), false),
                    "Brim says hi when a member joins. With verification on, after they pass it. Never during a raid, panic, an anti-nuke action or a lockdown.",
                ),
                none_label(
                    hp(
                        ti(fg("Greetings", "channel", "channel"), "Channel"),
                        "Empty: the System Messages channel of your Discord server settings.",
                    ),
                    "System Messages channel",
                ),
                hp(
                    dv(ti(fg("Goodbyes", "leave", "bool"), "Say bye when a member leaves"), false),
                    "Not for members Brim removed itself, or members who never passed verification.",
                ),
                only_when_on(
                    none_label(
                        hp(ti(fg("Goodbyes", "leave_channel", "channel"), "Channel"), "Empty: the greetings channel."),
                        "Greetings channel",
                    ),
                    "greetings.leave",
                ),
            ],
        ),
        (
            "sticky_roles",
            "Sticky roles",
            vec![
                hp(
                    dv(ti(fg("General", "enabled", "bool"), "Give roles back on rejoin"), false),
                    "Members get their roles back when they rejoin. Roles with dangerous permissions, permit roles, bot roles and roles above Brim are never given back. A member who has to verify gets them after verifying.",
                ),
                only_when_on(
                    ti(fg("General", "never", "roles"), "Roles never given back"),
                    "sticky_roles.enabled",
                ),
            ],
        ),
        (
            "reaction_roles",
            "Reaction roles",
            vec![hp(
                dv(ti(fg("General", "enabled", "bool"), "Use reaction roles"), false),
                "Off: the menus stop giving roles, and a member who uses one is told that reaction roles are off. Brim then holds roles from Discord's join questions until a member verifies.",
            )],
        ),
        (
            "giveaways",
            "Giveaways",
            vec![
                hp(
                    dv(ti(fg("General", "enabled", "bool"), "Use giveaways"), false),
                    "Off: nobody can start or enter a giveaway. Running giveaways still end and draw their winners.",
                ),
                ti(dv(fg("New giveaways", "button_label", "text"), "Enter"), "Button label"),
                ti(dv(fg("New giveaways", "button_emoji", "text"), "{e:giveaway_enter}"), "Button emoji"),
                hp(
                    ti(fg("New giveaways", "blocked_roles", "roles"), "Blocked roles"),
                    "Members with one of these roles cannot enter, also with a bypass role.",
                ),
                hp(
                    ti(dv(fg("New giveaways", "min_account_age_days", "int"), 7), "Minimum account age (days)"),
                    "New accounts are often made to farm giveaways. 0 turns this off.",
                ),
                hp(
                    ti(dv(fg("New giveaways", "min_member_hours", "int"), 0), "Minimum time in the server (hours)"),
                    "Counts from the member's latest join. 0 turns this off.",
                ),
                hp(
                    ti(fg("New giveaways", "block_raid_joiners", "bool"), "Refuse members a join raid caught"),
                    "Members that Join Raid caught in their current stay cannot enter.",
                ),
                hp(
                    ti(dv(fg("New giveaways", "claim_hours", "int"), 48), "Claim time (hours)"),
                    "How long a winner has to claim the prize. A winner who is drawn later has 24 hours.",
                ),
                hp(
                    ti(fg("New giveaways", "sponsor_picture", "bool"), "Show the sponsor's picture"),
                    "Puts the sponsor's profile picture in the top right of the giveaway message. It shows only when the giveaway has a sponsor.",
                ),
                hp(
                    ti(dv(banner("New giveaways", "banner"), "a"), "Banner"),
                    "The picture at the bottom of the giveaway message. To use your own picture, change the image on the Messages tab of this page.",
                ),
                ti(dv(fg("Limits", "max_running", "int"), 25), "Running giveaways at once"),
            ],
        ),
        (
            "voice",
            "Temporary voice channels",
            vec![
                hp(
                    dv(ti(fg("General", "enabled", "bool"), "Use Temporary channels"), false),
                    "A member joins a create channel and gets a private voice channel of their own, with a panel to rename, lock, hide and invite. The channel goes when it is empty. Turning this on makes a Voice category and one create channel.",
                ),
                fg("General", "creators", "creators"),
                ti(dv(fg("General", "max_open", "int"), 50), "Open temporary channels at once"),
            ],
        ),
        ("panic", "Panic mode", panic),
        ("backups", "Backups", backups),
        ("appeals", "Appeals", appeals),
        ("verification", "Verification", verification),
        ("tickets", "Tickets", tickets),
        ("whitelist", "Whitelist", whitelist),
        ("misc", "Bot settings", misc),
        (
            "raider_list",
            "Raider List",
            vec![
                ti(fg("General", "enabled", "bool"), "Use the Raider List"),
                ti(
                    dv(
                        choice("General", "action", &["alert", "quarantine", "kick", "ban"]),
                        "ban",
                    ),
                    "When a listed account joins",
                ),
                ti(
                    option_help(
                        dv(
                            multi("General", "categories", &["nuke", "raid", "scam", "spam"]),
                            json!(["nuke", "raid", "scam", "spam"]),
                        ),
                        &[
                            ("nuke", "Destroyed a server, for example deleted its channels or banned its members."),
                            ("raid", "Joined a server in a wave of accounts to attack it."),
                            ("scam", "Posted scam links, often from a hacked account."),
                            ("spam", "Flooded a server with messages."),
                        ],
                    ),
                    "Act on these categories",
                ),
                hp(
                    ti(
                        dv(fg("General", "scan_members", "bool"), true),
                        "Alert about members already here",
                    ),
                    "Only alerts in the mod log, it never acts on members who are already here.",
                ),
                ti(
                    dv(fg("General", "lift_on_removal", "bool"), true),
                    "Unban here when someone is taken off the list",
                ),
                flip(ti(
                    fg("General", "no_collect", "bool"),
                    "Share what Brim catches here",
                )),
            ],
        ),
    ]
    .into_iter()
    .map(|(n, t, mut fields)| {
        // The form keeps numbers inside the same ranges `api::validate` enforces.
        for v in &mut fields {
            let sec = v["section"].as_str().unwrap_or(n).to_string();
            if let Some((.., tip)) = TIPS.iter().find(|(ts, tp, _)| {
                *ts == sec && v["path"].as_str().is_some_and(|p| p == *tp || p.ends_with(&format!(".{tp}")))
            }) {
                v["tip"] = json!(tip);
            }
            if let Some((lo, hi)) = v["path"].as_str().and_then(|p| limits::for_path(&sec, p)) {
                v["min"] = json!(lo);
                v["max"] = json!(hi);
            }
            if let Some((lo, hi)) = v["path"].as_str().and_then(|p| limits::float_for_path(&sec, p)) {
                v["min"] = json!(lo);
                v["max"] = json!(hi);
            }
            if v["kind"] == "bool" && v["help"].is_null() && v["tip"].is_null() {
                let (p, card) = (v["path"].as_str().unwrap_or(""), v["group"].as_str().unwrap_or(""));
                if let Some(h) = bool_help(&sec, p, card) {
                    v["help"] = json!(h);
                }
            }
        }
        json!({"name": n, "title": t, "fields": fields})
    })
    .collect()
}

/// What a reached limit of the anti-nuke card `key` does: only what Brim can undo is promised
/// ([`NukeAction::undo`]; the bot's `antinuke::inverse` says which part).
fn past_limit(key: &str) -> String {
    let action = NukeAction::ALL
        .into_iter()
        .find(|x| format!("{x:?}") == key);
    let undone = match (action, action.map(NukeAction::undo)) {
        (Some(NukeAction::Ban), _) => "a ban is lifted (a kick cannot be undone)",
        (Some(NukeAction::ChannelUpdate), _) => {
            "a rename is undone (a deleted invite is not brought back)"
        }
        (Some(NukeAction::ScheduledEventCreate), _) => {
            "a new event is deleted (a deleted one is not brought back)"
        }
        (_, Some(brim_antinuke::Undo::Yes)) => "the action is undone",
        (_, Some(brim_antinuke::Undo::Backup)) => "it is put back from the latest backup",
        _ => {
            return "the account is quarantined (with Auto quarantine on). Brim cannot undo the action."
                .into()
        }
    };
    format!("{undone} and the account is quarantined (with Auto quarantine on).")
}

/// The grey line under a toggle that has no help text of its own (review). Cards with
/// many rows (Anti Nuke limits, Auto Mod filters, Join Gate filters) share one line per kind.
fn bool_help(sec: &str, path: &str, card: &str) -> Option<String> {
    let lower = card.to_lowercase();
    if sec == "antinuke" && path == "limits.RoleRemove.enabled" {
        return Some("Counts role removals per account. They only add heat for Panic Mode.".into());
    }
    if sec == "antinuke" && path.starts_with("limits.") {
        let key = path.split('.').nth(1).unwrap_or_default();
        return Some(format!(
            "Counts {lower} per account. Past the minute or hour limit, {}",
            past_limit(key)
        ));
    }
    // These only add heat; the action sits on the General card (bot automod.rs heat weights).
    const HEAT_ONLY: &[&str] = &[
        "mention_users",
        "mention_roles",
        "mention_everyone",
        "embeds",
        "images",
        "files",
        "attach_links",
        "stickers",
    ];
    if sec == "automod"
        && HEAT_ONLY
            .iter()
            .any(|k| path == format!("filters.{k}.enabled"))
    {
        return Some("Off: this adds no heat. The action is set on the General card.".into());
    }
    if sec == "automod"
        && path.starts_with("filters.")
        && path.ends_with(".enabled")
        && !path.starts_with("filters.mentions.")
        && !path.starts_with("filters.attachments.")
    {
        return Some(
            "Off: messages are not checked for this. On: a match gets the action below.".into(),
        );
    }
    if sec == "joingate" && path.ends_with(".enabled") {
        return Some("On: a new member that matches gets this filter's action.".into());
    }
    Some(match (sec, path) {
        ("antinuke", "enabled") => "Off: nobody is counted or punished. Changes only permit holders may make (dangerous permissions, the vanity URL) are still undone.",
        ("antinuke", "auto_quarantine") => "An account past a limit is quarantined. A nuking bot stays in the server: its own role loses all permissions and it is quarantined; it is kicked only if that fails. Off: a reached limit is only logged, undone and counted towards Panic Mode.",
        ("antinuke", "monitor_public_roles") => "Only the Owner and Extra Owners change the main roles while this is on. Dangerous permissions on any role, member, bot or channel overwrite are always guarded: only the Owner, an Extra Owner or a Trusted Admin gives them, and anyone else's change is undone (with Anti Nuke on, they are quarantined too).",
        ("antinuke", "prune") => "Stops an account that prunes members, like any other dangerous action.",
        ("antinuke", "quarantine_hold") => "Changing a quarantined member's roles, nickname or timeout, or kicking or banning them, counts as an attack.",
        ("antinuke", "vanity_guard") => "Whoever changes the vanity URL is quarantined, and the old code is put back.",
        ("automod", "enabled") => "Off: Auto Mod checks no messages on this server.",
        ("automod", "anti_spam") => "Off: only the link and word filters run.",
        ("automod", "monitor_webhooks") => "Off: messages from webhooks are left alone.",
        ("automod", "strike.enabled") => "Each time a member's heat reaches the max, they get a strike, and strikes give timeouts. Off: strikes are counted, but nobody is timed out.",
        ("automod", "strike.multiply") => "A timeout at the strike limit that follows another is longer, by the multiplier, up to 28 days.",
        ("automod", "auto_lockdown.enabled") => "Locks the server by itself when an attack trigger below is reached.",
        ("automod", "auto_lockdown.mentions") => "Locks the server when members send that many mentions in a short time.",
        ("automod", "filters.mentions.enabled") => "Mentions in a message count towards the mention filters.",
        ("automod", "filters.attachments.enabled") => "Attachments in a message count towards the attachment filters.",
        ("automod", "filters.nsfw_crawl_shorteners") => "Follows short links, like bit.ly, before checking. Already done when NSFW links, Invite links, Bad websites, Scam links or the Link blacklist is on.",
        ("automod", "filters.words.use_discord_automod") => "Keeps the words in a Discord AutoMod rule, so Discord blocks the message before anyone sees it.",
        ("joingate", "enabled") => "Off: new members are not checked when they join.",
        ("joingate", "dm_punished") => "DMs the member before a warn, timeout, kick or ban. The reason shows only if \"Display the reason\" (Moderation > Settings) is on.",
        ("joingate", "expose_min_age") => "Off: the DM does not say how old an account must be.",
        ("joingate", "username_post_join") => "Also checks a member's name again when they change their name or nickname.",
        ("joinraid", "enabled") => "Off: Brim does not look for join raids. Voice Raid has its own switch and keeps running.",
        ("joinraid", "suspicious_only") => "Only accounts that a flag below finds count towards the minimum trigger, so a raid starts only when Brim can act on it. With the raid lock on, or with no flag on, these count too: no profile picture, an account younger than the Join Gate minimum age, a name that matches a Join Gate name filter, or a known spammer.",
        ("joinraid", "flag_no_avatar") => "During a raid, joiners without a profile picture get the raid action.",
        ("lockdown", "channels") => "A server lock takes the chat permissions from your main roles and @everyone in every channel.",
        ("lockdown", "roles") => "A server lock takes dangerous permissions, such as Ban Members and Manage Channels, from every role below Brim. Staff can still write.",
        ("lockdown", "joins") => "A server lock bans members who join while it is on.",
        ("lockdown", "pause_invites") => "While a lock kicks new members, Discord invites and member DMs are paused too.",
        ("lockdown", "voice") => "Main roles also cannot join, speak, use the soundboard or stream in voice channels.",
        ("catch", "enabled") => "Hacked accounts post in every channel. Anyone who writes in the golden channel is punished, except the Owner, Extra Owners, Trusted Admins, members on its allow list and bots.",
        ("catch", "dm") => "The member gets a DM before the punishment, with the appeal link for bans and timeouts.",
        ("catch", "keep_top") => "Moves the channel back when someone drags it somewhere else.",
        ("panic", "heat_algorithm") => "Panic Mode also starts on heat: Auto Mod heat and Anti Nuke heat per action.",
        ("panic", "lock_mod_commands") => "During Panic Mode, only the Owner, Extra Owners and Trusted Admins can use moderation commands.",
        ("panic", "load_backup") => "Right after Brim locks the server, it puts the server back from the latest backup. It needs Backups and Restore after a nuke on. Off: Panic mode loads no backup. Anti Nuke still puts back what a nuker deleted.",
        ("panic", "unlock_when_ending") => "When Panic Mode ends, Brim unlocks the server again. Off: staff unlock it.",
        ("panic", "lock_on_trigger") => "Locks the server while the attack is contained.",
        ("backups", "enabled") => "Off: no backups are made, by hand or on a schedule.",
        ("backups", "auto") => "Makes a backup by itself, every number of hours you set.",
        ("backups", "restore") => "After an attack, Brim puts the server back from the latest backup. The options below pick what it changes.",
        ("backups", "restore_roles") => "Makes the roles the attacker deleted again.",
        ("backups", "delete_roles") => "Deletes roles made since the backup.",
        ("backups", "restore_channels") => "Makes the channels the attacker deleted again.",
        ("backups", "delete_channels") => "Deletes channels made since the backup.",
        ("backups", "delete_webhooks") => "Deletes webhooks made since the backup. Webhooks of custom messages stay.",
        ("appeals", "enabled") => "Punished members can ask for the punishment to be lifted, with the link in their DM.",
        ("verification", "enabled") => "Off: nobody has to verify. If your channels are open only to a main role, new members then see no channels, because nothing gives them that role.",
        ("verification", "show_notes") => "Adds short tips to the Help answer of the panel: type the traced characters, ignore the decoys, case does not matter.",
        ("verification", "captcha.trace") => "Harder for scripts to read, and easy for people to follow.",
        ("verification", "captcha.mixed") => "Harder for scripts to read.",
        ("verification", "captcha.spread") => "Decoy characters that people ignore and scripts read.",
        ("tickets", "enabled") => "Members DM Brim, and staff answer in a private ticket channel. Off: Brim opens no tickets on this server. To stop new tickets for a time and tell members why, use Pause new tickets.",
        ("tickets", "full_log") => "The close log has the whole conversation as a file.",
        ("tickets", "ping_here") => "Pings @here: online members who can see the ticket channel.",
        ("tickets", "anonymous") => "Staff replies do not show the staff member's name, unless they choose to.",
        ("tickets", "command_only") => "Only the reply command reaches the member. Other messages in the ticket stay staff talk.",
        ("tickets", "paused") => "No new tickets open, and members see the reason you give. Open tickets go on as before.",
        ("misc", "use_slash") => "Off: only the Owner and Extra Owners can use Brim's slash commands. To turn one command off for everyone, use its Slash command switch on the Commands page (menu at the top).",
        ("misc", "delete_invocation") => "Deletes the staff member's prefix command message after it runs.",
        ("misc", "hide_staff_in_dms") => "The DM to the punished member does not name the staff member.",
        ("misc", "remove_main_roles_on_timeout") => "Takes the main roles away while the member is timed out.",
        ("misc", "show_reason_on_auto") => "Off: the message says only that the member was punished.",
        ("misc", "purge_last_100") => "When Auto Mod punishes a member, it deletes their messages from the last 5 minutes in that channel (among its newest 100). Older chat stays.",
        ("misc", "auto_warn_actions") => "Warns give points. At the points you set below, Brim times out, kicks or bans.",
        _ => return None,
    }.into())
}

/// `before` with each value that is empty there and set to its schema default in `after` filled
/// in. A settings page saves the whole section with its defaults filled, so a value that goes from
/// empty to its default is no change, and the bar of the save (`bars::change`) must not count it.
pub fn defaults_kept(section: &str, before: &Value, after: &Value) -> Value {
    if !after.is_object() {
        return before.clone();
    }
    let mut out = if before.is_null() {
        json!({})
    } else {
        before.clone()
    };
    if !out.is_object() {
        return before.clone();
    }
    // Nothing filled: `before` as it is, so an empty section that is not there stays not there.
    let mut any = false;
    for sec in schema() {
        for fd in sec["fields"].as_array().into_iter().flatten() {
            if fd["section"].as_str().or(sec["name"].as_str()) != Some(section) {
                continue;
            }
            let (Some(path), Some(default)) = (fd["path"].as_str(), fd.get("default")) else {
                continue;
            };
            if default.is_null() {
                continue;
            }
            let keys: Vec<&str> = path.split('.').collect();
            let at = |v: &Value| keys.iter().fold(v.clone(), |v, k| v[*k].clone());
            if !at(&out).is_null() || at(after) != *default {
                continue;
            }
            let mut v = &mut out;
            for k in &keys[..keys.len() - 1] {
                if !v[*k].is_object() {
                    v[*k] = json!({});
                }
                v = &mut v[*k];
            }
            v[keys[keys.len() - 1]] = default.clone();
            any = true;
        }
    }
    if any {
        out
    } else {
        before.clone()
    }
}

/// Puts every value of the section `doc` that the form could not have made at its default: a number
/// out of range or not a number, a switch that is no switch, a choice that is not one of the options.
/// Returns what it did, one short line per value. The limits are the form's own (`schema()`); a field
/// without a limit is only checked for its type. Without a default the value is dropped (the bot
/// then uses its own default). A value equal to the stored one (`old`) stays: it was saved before the
/// limits and the bot reads it inside them.
pub fn fix_values(section: &str, doc: &mut Value, old: &Value) -> Vec<String> {
    let mut done = vec![];
    // Twice: a heat weight is held to the max heat of the same file, which the first pass may reset.
    for _ in 0..2 {
        for sec in schema() {
            for fd in sec["fields"].as_array().into_iter().flatten() {
                if fd["section"].as_str().or(sec["name"].as_str()) != Some(section) {
                    continue;
                }
                let Some(path) = fd["path"].as_str() else {
                    continue;
                };
                let ptr = format!("/{}", path.replace('.', "/"));
                let Some(at) = doc.pointer(&ptr).filter(|v| !v.is_null()) else {
                    continue;
                };
                if old.pointer(&ptr) == Some(at) {
                    continue;
                }
                // A heat weight may reach the section's own max heat.
                let max = fd["max_path"]
                    .as_str()
                    .and_then(|m| doc.pointer(&format!("/{}", m.replace('.', "/")))?.as_f64())
                    .or(fd["max"].as_f64());
                let min = fd["min"].as_f64();
                let ok = match fd["kind"].as_str().unwrap_or_default() {
                    "int" => {
                        (at.is_i64() || at.is_u64())
                            && at.as_f64().is_some_and(|n| {
                                min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m)
                            })
                    }
                    "pct" => at.as_f64().is_some_and(|n| {
                        n.is_finite() && min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m)
                    }),
                    "float" => at.as_f64().is_some_and(|n| {
                        n.is_finite() && min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m)
                    }),
                    "bool" => at.is_boolean(),
                    "text" => at.is_string(),
                    // A choice with a number (`{"Timeout": ms}`) is stored as an object of its name.
                    "choice" => at
                        .as_str()
                        .or_else(|| {
                            at.as_object().filter(|o| o.len() == 1).and_then(|o| {
                                o.iter()
                                    .next()
                                    .filter(|(_, n)| n.is_u64())
                                    .map(|(k, _)| k.as_str())
                            })
                        })
                        .is_some_and(|x| {
                            fd["options"]
                                .as_array()
                                .is_some_and(|o| o.iter().any(|y| y == x))
                        }),
                    "multi" => at.as_array().is_some_and(|a| {
                        a.iter().all(|x| {
                            x.as_str().is_some_and(|x| {
                                fd["options"]
                                    .as_array()
                                    .is_some_and(|o| o.iter().any(|y| y == x))
                            })
                        })
                    }),
                    _ => true,
                };
                if ok {
                    continue;
                }
                let shown = at.to_string();
                let parts: Vec<_> = path.split('.').collect();
                let mut cur = &mut *doc;
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                let last = parts[parts.len() - 1];
                let to = if fd["default"].is_null() {
                    if let Some(o) = cur.as_object_mut() {
                        o.remove(last);
                    }
                    "its default".to_string()
                } else {
                    cur[last] = fd["default"].clone();
                    format!("the default {}", fd["default"])
                };
                done.push(format!(
                    "{section}.{path}: {shown} is not allowed, set to {to}"
                ));
            }
        }
    }
    done
}

/// Ids held in `v`: a string or number, or an array of them.
fn flat(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) if !s.is_empty() => out.push(s.clone()),
        Value::Number(n) => out.push(n.to_string()),
        Value::Array(a) => a.iter().for_each(|x| flat(x, out)),
        _ => {}
    }
}

/// What a schema field points at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ref {
    Channel,
    Category,
    Role,
}

/// Every channel, category and role id the schema's fields of `section` hold in `v`, with the
/// field's path and title and what it must be.
pub fn refs(section: &str, v: &Value) -> Vec<(String, String, Ref, String)> {
    refs_in(schema(), section, v)
}

/// [`refs`] with the schema read once by the caller.
pub fn refs_in(schema: &[Value], section: &str, v: &Value) -> Vec<(String, String, Ref, String)> {
    let mut out = vec![];
    for sec in schema {
        for fd in sec["fields"].as_array().into_iter().flatten() {
            if fd["section"].as_str().or(sec["name"].as_str()) != Some(section) {
                continue;
            }
            let path = fd["path"].as_str().unwrap_or_default();
            let title = fd["title"]
                .as_str()
                .or(fd["label"].as_str())
                .unwrap_or(path);
            let at = v
                .pointer(&format!("/{}", path.replace('.', "/")))
                .unwrap_or(&Value::Null);
            let items = || at.as_array().into_iter().flatten();
            let mut add = |v: &Value, kind: Ref| {
                let mut ids = vec![];
                flat(v, &mut ids);
                out.extend(
                    ids.into_iter()
                        .map(|id| (path.to_string(), title.to_string(), kind, id)),
                );
            };
            match fd["kind"].as_str().unwrap_or_default() {
                "channel" | "channels" => add(at, Ref::Channel),
                "category" | "categories" => add(at, Ref::Category),
                "role" | "roles" => add(at, Ref::Role),
                "customs" => items().for_each(|c| add(&c["channel"], Ref::Channel)),
                "creators" => items().for_each(|c| {
                    add(&c["channel"], Ref::Channel);
                    add(&c["category"], Ref::Category)
                }),
                "panels" => items().for_each(|p| {
                    add(&p["category"], Ref::Category);
                    add(&p["ping_roles"], Ref::Role)
                }),
                "route_pick" => {
                    for (key, c) in at.as_object().into_iter().flatten() {
                        let mut ids = vec![];
                        flat(c, &mut ids);
                        let t = format!("{} log channel", key.replace('_', " "));
                        out.extend(
                            ids.into_iter()
                                .map(|id| (path.to_string(), t.clone(), Ref::Channel, id)),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Channel and role ids the schema's fields of `section` hold in `v`, as (channels, roles).
pub fn ids(section: &str, v: &Value) -> (Vec<String>, Vec<String>) {
    let (mut ch, mut ro) = (vec![], vec![]);
    for (_, _, kind, id) in refs(section, v) {
        match kind {
            Ref::Role => ro.push(id),
            _ => ch.push(id),
        }
    }
    (ch, ro)
}

#[cfg(test)]
mod tests {

    /// A section as a settings page saves it: every default filled in, then `enabled` set.
    fn page_save(section: &str, stored: &Value, on: bool) -> Value {
        let mut out = stored.clone();
        for sec in schema() {
            for fd in sec["fields"].as_array().into_iter().flatten() {
                if fd["section"].as_str().or(sec["name"].as_str()) != Some(section) {
                    continue;
                }
                let (Some(path), Some(d)) = (fd["path"].as_str(), fd.get("default")) else {
                    continue;
                };
                let keys: Vec<&str> = path.split('.').collect();
                let mut v = &mut out;
                for k in &keys[..keys.len() - 1] {
                    if !v[*k].is_object() {
                        v[*k] = json!({});
                    }
                    v = &mut v[*k];
                }
                if v[keys[keys.len() - 1]].is_null() && !d.is_null() {
                    v[keys[keys.len() - 1]] = d.clone();
                }
            }
        }
        out["enabled"] = json!(on);
        out
    }

    #[test]
    fn a_turn_on_from_the_page_keeps_the_editor_bar() {
        use brim_core::bars::{change, Bar};
        let stored = json!({"enabled": false});
        let after = page_save("automod", &stored, true);
        // Without the defaults kept, the filled defaults count as changes.
        assert_eq!(change("automod", &stored, &after), Bar::ADMIN_2FA);
        let before = defaults_kept("automod", &stored, &after);
        assert_eq!(change("automod", &before, &after), Bar::EDITOR);
        // A section never saved: the same.
        let after = page_save("automod", &Value::Null, true);
        let before = defaults_kept("automod", &Value::Null, &after);
        assert_eq!(change("automod", &before, &after), Bar::EDITOR);
        // A value that is not its default is still a change, and so is turning it off.
        let mut weaker = page_save("automod", &stored, true);
        weaker["heat"]["max"] = json!(1000.0);
        let before = defaults_kept("automod", &stored, &weaker);
        assert_eq!(change("automod", &before, &weaker), Bar::ADMIN_2FA);
        let on = page_save("automod", &json!({"enabled": true}), true);
        let off = page_save("automod", &json!({"enabled": true}), false);
        let before = defaults_kept("automod", &on, &off);
        assert_eq!(change("automod", &before, &off), Bar::ADMIN_2FA);
        // A stored value is never replaced by the default.
        let set = json!({"enabled": false, "heat": {"max": 50.0}});
        let back = page_save(
            "automod",
            &json!({"enabled": false, "heat": {"max": 100.0}}),
            true,
        );
        let before = defaults_kept("automod", &set, &back);
        assert_eq!(before["heat"]["max"], 50.0);
        assert_eq!(change("automod", &before, &back), Bar::ADMIN_2FA);
    }
    /// The form is built once: the Overview reads it once for each setting it lists, and building
    /// it each time cost about 240 ms of CPU per Overview load.
    #[test]
    fn the_form_is_built_once() {
        assert!(std::ptr::eq(super::schema(), super::schema()));
    }

    /// Normal is what a server gets that never set the three numbers, and each choice passes the save check.
    #[test]
    fn the_choices_for_accounts_made_close_together_are_valid() {
        let raid = schema().iter().find(|s| s["name"] == "joinraid").unwrap();
        let fields = raid["fields"].as_array().unwrap();
        let of = |p: &str| fields.iter().find(|f| f["path"] == p).unwrap();
        for p in of("id_strictness")["presets"].as_array().unwrap() {
            limits::check("joinraid", &p["values"], &Value::Null).unwrap();
            serde_json::from_value::<brim_automod::join::IdGranularity>(
                p["values"]["id_granularity"].clone(),
            )
            .unwrap();
            for (key, v) in p["values"].as_object().unwrap() {
                let same = of(key)["default"] == *v;
                assert!(same || p["name"] != "Normal", "{key}");
            }
        }
    }

    /// Channel Setup names the section that uses a channel or role by its page title.
    #[test]
    fn a_section_is_named_by_its_page_title() {
        let title = |k| crate::channels::section_title(k);
        assert_eq!(title("logging").as_deref(), Some("Logging"));
        assert_eq!(title("no_such_section"), None);
    }

    /// "Heat added" stood twice on one card, so nobody could tell which number did what.
    #[test]
    fn no_card_has_two_fields_with_one_name() {
        for s in super::schema() {
            let mut seen = std::collections::HashSet::new();
            for f in s["fields"].as_array().unwrap() {
                let card = (f["page"].to_string(), f["group"].to_string());
                assert!(
                    f["title"].is_null() || seen.insert((card.clone(), f["title"].to_string())),
                    "{} {card:?}: {}",
                    s["name"],
                    f["title"]
                );
            }
        }
    }

    #[test]
    fn every_toggle_has_a_help_line() {
        for s in super::schema() {
            for f in s["fields"].as_array().unwrap() {
                if f["kind"] == "bool" {
                    assert!(
                        f["help"].is_string() || f["tip"].is_string(),
                        "{}: {} has no help",
                        s["name"],
                        f["path"]
                    );
                    assert!(
                        f["title"].is_string(),
                        "{}: {} has no title",
                        s["name"],
                        f["path"]
                    );
                }
            }
        }
    }

    use super::*;
    use crate::api;

    #[test]
    fn limited_numbers_carry_their_range() {
        let all = schema();
        let field = |sec: &str, path: &str| {
            all.iter()
                .find(|s| s["name"] == sec)
                .and_then(|s| {
                    s["fields"]
                        .as_array()?
                        .iter()
                        .find(|f| f["path"] == path)
                        .cloned()
                })
                .unwrap()
        };
        let hour = field("antinuke", "limits.Ban.per_hour");
        assert_eq!((&hour["min"], &hour["max"]), (&json!(2), &json!(500)));
        let heat = field("antinuke", "limits.Unban.heat");
        assert_eq!((&heat["min"], &heat["max"]), (&json!(1), &json!(100)));
        let age = field("joingate", "min_age_override_ms");
        assert_eq!(
            (&age["min"], &age["max"]),
            (&json!(5_000), &json!(8_640_000_000_i64))
        );
        assert!(field("antinuke", "enabled")["min"].is_null());
        // The help promises an undo only where anti-nuke has one.
        for (card, undone, not) in [
            ("RoleCreate", true, "cannot undo"),
            ("WebhookDelete", false, "is undone"),
            ("EmojiDelete", false, "is undone"),
            ("AutoModRuleUpdate", false, "is undone"),
            ("ChannelDelete", false, "is undone"),
        ] {
            let help = field("antinuke", &format!("limits.{card}.enabled"));
            let help = help["help"].as_str().unwrap().to_string();
            assert_eq!(help.contains("is undone"), undone, "{card}: {help}");
            assert!(!help.contains(not), "{card}: {help}");
        }
    }

    /// The switch of Giveaways shows what the server runs: a server with no saved giveaways
    /// settings has them off (`GiveawaysCfg::default`), so the page must not show the switch on.
    #[test]
    fn the_giveaways_switch_shows_the_real_default() {
        let g = schema().iter().find(|s| s["name"] == "giveaways").unwrap();
        let f = g["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "enabled")
            .unwrap();
        assert_eq!(
            f["default"],
            brim_core::sections::GiveawaysCfg::default().enabled
        );
    }

    #[test]
    fn gate_actions_show_defaults() {
        let gate = schema().iter().find(|s| s["name"] == "joingate").unwrap();
        let default = |p: &str| {
            gate["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == p)
                .unwrap()["default"]
                .clone()
        };
        assert_eq!(default("username_filter.action"), "Ban");
        assert_eq!(default("invite_in_name.action"), "Timeout");
        assert_eq!(default("no_avatar.action"), "Kick");
        assert_eq!(default("spammer.action"), "Kick");
    }

    #[test]
    fn ids_follow_field_kinds() {
        let v = json!({"fallback": "1", "routes": {"report": 2}, "events": {"member_kick": ""},
            "custom": [{"channel": "3", "events": []}], "ignored_channels": ["4"], "other": "9"});
        let (ch, ro) = ids("logging", &v);
        let mut ch = ch;
        ch.sort();
        ch.dedup();
        assert_eq!(ch, ["1", "2", "3", "4"]);
        assert!(ro.is_empty());
        let v = json!({"panels": [{"category": "5", "ping_roles": ["6"]}]});
        assert_eq!(ids("tickets", &v), (vec!["5".into()], vec!["6".into()]));
    }

    /// A valid value for a schema field, by its kind.
    fn sample(fd: &Value) -> Value {
        match fd["kind"].as_str().unwrap() {
            "bool" => json!(true),
            "int" => fd.get("min").cloned().unwrap_or(json!(5)),
            "float" | "pct" => json!(0.5),
            "text" | "color" => json!("x"),
            "list" => json!(["1"]),
            "choice" => fd["options"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o.as_str() != Some(""))
                .unwrap()
                .clone(),
            "channel" | "role" | "category" => json!("1"),
            "form" => json!([{"label": "x"}]),
            "panels" => json!([{"id": "help", "name": "Help", "fields": [{"label": "x"}]}]),
            "customs" => json!([{"events": [fd["options"][0]], "channel": "1"}]),
            "creators" => json!([{"channel": "1"}]),
            "route_pick" => json!({fd["options"][0]["key"].as_str().unwrap(): "1"}),
            "warn_actions" => json!([{"points": 5, "action": "timeout", "secs": 60}]),
            "snippets" => json!([{"name": "x", "content": "y"}]),
            "multi" => json!([fd["options"][0]]),
            _ => json!(["1"]),
        }
    }

    /// D70. Every number the form fills in by default (what the wizard and an emptied field save)
    /// passes the save check, so the new ranges never refuse the dashboard's own values.
    #[test]
    fn every_default_passes_the_range_check() {
        let mut bad = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                let (Some(path), d) = (fd["path"].as_str(), &fd["default"]) else {
                    continue;
                };
                if !d.is_number() {
                    continue;
                }
                let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                let mut doc = json!({});
                let parts: Vec<_> = path.split('.').collect();
                let mut cur = &mut doc;
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                cur[parts[parts.len() - 1]] = d.clone();
                if let Err(e) = limits::check(name, &doc, &Value::Null) {
                    bad.push(format!("{name}.{path}={d}: {e}"));
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Every number field has a lowest and a highest value, so no save path can store a number
    /// that overflows or makes huge work where the bot uses it.
    #[test]
    fn every_number_field_has_a_range() {
        let mut open = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().into_iter().flatten() {
                let number = matches!(fd["kind"].as_str(), Some("int" | "float" | "pct"));
                if number
                    && (fd["min"].is_null() || fd["max"].is_null() && fd["max_path"].is_null())
                {
                    open.push(format!(
                        "{}.{}",
                        fd["section"]
                            .as_str()
                            .or(sec["name"].as_str())
                            .unwrap_or(""),
                        fd["path"]
                    ));
                }
            }
        }
        assert!(open.is_empty(), "{open:#?}");
    }

    /// Values the form cannot make go to their default, with a line saying so (owner rule 2026-12-02).
    #[test]
    fn values_outside_the_form_go_to_their_default() {
        let none = json!({});
        let fix = |doc: Value| {
            let mut d = doc;
            let said = fix_values("automod", &mut d, &none);
            (d, said)
        };
        // Too high, too low, wrong type: the default, and a line each.
        let (d, said) = fix(json!({"strike": {"cap": 5000}}));
        assert_eq!(d["strike"]["cap"], 3);
        assert_eq!(said.len(), 1);
        let (d, _) = fix(json!({"strike": {"cap": 0}}));
        assert_eq!(d["strike"]["cap"], 3);
        let (d, _) = fix(json!({"strike": {"cap": "many"}}));
        assert_eq!(d["strike"]["cap"], 3);
        // At each limit: kept, nothing said.
        for n in [1, 100] {
            let (d, said) = fix(json!({"strike": {"cap": n}}));
            assert_eq!((d["strike"]["cap"].clone(), said.len()), (json!(n), 0));
        }
        // Nested: heat inside automod; the rest of the file stays.
        let (d, said) = fix(json!({"heat": {"max": 100000000.0}, "strike": {"cap": 7}}));
        assert_eq!(said.len(), 1);
        assert_ne!(d["heat"]["max"], json!(100000000.0));
        assert_eq!(d["strike"]["cap"], 7);
        // A heat weight may reach the max heat of the same file.
        let (d, said) = fix(json!({"heat": {"max": 5000.0, "base": 4000.0}}));
        assert_eq!((said.len(), d["heat"]["base"].clone()), (0, json!(4000.0)));
        let (d, said) = fix(json!({"heat": {"max": 5000.0, "base": 6000.0}}));
        assert_eq!(said.len(), 1);
        assert_ne!(d["heat"]["base"], json!(6000.0));
        // A value as stored before stays, as with the range check.
        let mut d = json!({"strike": {"cap": 5000}});
        assert!(fix_values("automod", &mut d, &json!({"strike": {"cap": 5000}})).is_empty());
        // A timeout action keeps its time; the max heat is fixed before the weights are held to it.
        let mut d = json!({"heat": {"max": 1e9, "base": 1e9}});
        assert_eq!(fix_values("automod", &mut d, &none).len(), 2);
        let mut d = json!({"action": {"Timeout": 43_200_000}});
        assert!(fix_values("joingate", &mut d, &none).is_empty());
        // A switch that is no switch.
        let mut d = json!({"enabled": "yes"});
        assert_eq!(fix_values("automod", &mut d, &none).len(), 1);
    }

    #[test]
    fn every_schema_path_deserializes() {
        let mut objs: std::collections::BTreeMap<String, Value> = Default::default();
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                let sample = sample(fd);
                let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                let mut cur = objs.entry(name.to_string()).or_insert_with(|| json!({}));
                let parts: Vec<_> = fd["path"].as_str().unwrap().split('.').collect();
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                cur[parts[parts.len() - 1]] = sample;
            }
        }
        for (name, obj) in objs {
            api::validate(&name, &obj, &Value::Null)
                .unwrap_or_else(|e| panic!("{name} schema does not deserialize: {e:?}"));
        }
    }

    /// The form saves an emptied number field as its default, or null when it has none,
    /// so a field without a default must be optional in the config, or saving fails.
    #[test]
    fn number_fields_without_default_accept_null() {
        let mut bad = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                if !matches!(fd["kind"].as_str(), Some("int" | "float" | "pct"))
                    || !fd["default"].is_null()
                {
                    continue;
                }
                let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                let mut obj = json!({});
                let mut cur = &mut obj;
                let parts: Vec<_> = fd["path"].as_str().unwrap().split('.').collect();
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                cur[parts[parts.len() - 1]] = Value::Null;
                if let Err(e) = api::validate(name, &obj, &Value::Null) {
                    bad.push(format!("{name}.{}: {e:?}", fd["path"].as_str().unwrap()));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "number fields that cannot be emptied:\n{}",
            bad.join("\n")
        );
    }

    /// A section saved with only some fields (a server that never set the rest) still loads:
    /// every config struct needs `#[serde(default)]`, like Join Raid lacked (`suspicious_only`).
    #[test]
    fn one_field_alone_deserializes() {
        let mut bad = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                let mut obj = json!({});
                let mut cur = &mut obj;
                let parts: Vec<_> = fd["path"].as_str().unwrap().split('.').collect();
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                cur[parts[parts.len() - 1]] = sample(fd);
                if let Err(e) = api::validate(name, &obj, &Value::Null) {
                    bad.push(format!("{name}.{}: {e:?}", fd["path"].as_str().unwrap()));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "sections that need every field:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn every_tip_finds_its_field() {
        let all = schema();
        for (sec, path, _) in TIPS {
            let found = all
                .iter()
                .flat_map(|s| {
                    let n = s["name"].clone();
                    s["fields"].as_array().unwrap().iter().map(move |f| {
                        (
                            f["section"]
                                .as_str()
                                .map(str::to_string)
                                .or(n.as_str().map(str::to_string)),
                            f.clone(),
                        )
                    })
                })
                .any(|(s, f)| {
                    s.as_deref() == Some(*sec)
                        && !f["tip"].is_null()
                        && f["path"]
                            .as_str()
                            .is_some_and(|p| p == *path || p.ends_with(&format!(".{path}")))
                });
            assert!(found, "tip for {sec}.{path} matches no field");
        }
    }

    /// Owner rule (2026-12-13): an empty field shows a grey hint that says what Brim does then.
    /// Every text and number field that the form can leave empty has one.
    #[test]
    fn every_empty_field_has_a_hint() {
        let mut bare = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                let may_be_empty =
                    matches!(fd["kind"].as_str(), Some("int" | "float" | "pct" | "text"))
                        && (fd["default"].is_null() || fd["default"] == "");
                if may_be_empty && fd["empty"].as_str().is_none_or(str::is_empty) {
                    let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                    bare.push(format!("{name}.{}", fd["path"].as_str().unwrap()));
                }
            }
        }
        assert!(bare.is_empty(), "empty fields without a hint: {bare:#?}");
    }

    /// Owner rule (2026-12-13): blank means Brim's default, from one source. A field the form
    /// shows empty (no default: an unticked switch, an empty list, an empty box) is read by the bot
    /// exactly as if nothing was saved, so the page never shows less than the bot does.
    #[test]
    fn an_empty_field_is_what_the_bot_runs_with_nothing_saved() {
        let mut wrong = vec![];
        for sec in schema() {
            for fd in sec["fields"].as_array().unwrap() {
                if !fd["default"].is_null() {
                    continue;
                }
                let empty = match fd["kind"].as_str().unwrap() {
                    "bool" => json!(false),
                    "int" | "float" | "pct" | "text" | "color" | "choice" | "channel" | "role"
                    | "category" | "route_pick" => Value::Null,
                    _ => json!([]),
                };
                let name = fd["section"].as_str().or(sec["name"].as_str()).unwrap();
                let path = fd["path"].as_str().unwrap();
                let mut doc = json!({});
                let parts: Vec<_> = path.split('.').collect();
                let mut cur = &mut doc;
                for p in &parts[..parts.len() - 1] {
                    cur = &mut cur[*p];
                }
                cur[parts[parts.len() - 1]] = empty;
                let (Ok(with), Ok(none)) = (
                    api::as_bot_reads(name, doc),
                    api::as_bot_reads(name, json!({})),
                ) else {
                    continue;
                };
                if with != none {
                    wrong.push(format!("{name}.{path}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "fields shown empty that the bot fills: {wrong:#?}"
        );
    }
}
