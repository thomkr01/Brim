//! The one send path of saved messages (Message Builder): check a message, fill its variables,
//! post one copy (as Brim, by DM or through Brim's webhook) and keep it in the Sent log
//! (`message_sends`). The dashboard's Send, copy edit and copy delete and the bot's runners
//! (stickies, tags, trigger answers, schedules) all use it, each with its own Discord client
//! behind [`Rest`].
use crate::msgvars;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::future::Future;

pub mod dead;
pub mod msghook;

/// The HTTP methods the send path uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Get,
    Post,
    Patch,
    Delete,
}

/// The database and one Discord client of a process. The client shares that process's rate limits.
pub trait Rest: Sync {
    fn db(&self) -> &PgPool;
    /// The key that seals Brim's webhook tokens in the database: the bot token, which both
    /// processes have and the database does not.
    fn seal_key(&self) -> &[u8];
    /// Brim's application id, for Brim's own emojis; None when it cannot be read.
    fn app_id(&self) -> impl Future<Output = Option<String>> + Send;
    /// One REST call as the bot: Discord's status and its JSON answer (Null when empty). A GET may
    /// come from a short cache.
    fn call(
        &self,
        verb: Verb,
        path: &str,
        body: Option<Value>,
    ) -> impl Future<Output = anyhow::Result<(u16, Value)>> + Send;
}

/// Why a send did not happen.
#[derive(Debug)]
pub enum Fail {
    /// A reason staff can act on, shown as it is (on the rule, the sticky or the page).
    Refused(String),
    /// The saved message (or the row asked for) does not exist.
    NotFound,
    Other(anyhow::Error),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Refused(t) => f.write_str(t),
            Fail::NotFound => f.write_str("not found"),
            Fail::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        Fail::Other(e)
    }
}

impl From<sqlx::Error> for Fail {
    fn from(e: sqlx::Error) -> Self {
        Fail::Other(e.into())
    }
}

/// The saved message of a row (text, embeds and rows).
pub const MSG: &str = "message";

/// The pings a send may use: only when Owner, Extra Owners or Trusted Admins saved the message last,
/// through this code (`saved_at = updated_at`: a save by an older image after a rollback moves
/// `updated_at` only, and so switches the pings off).
pub const PINGS: &str =
    "case when saved_level >= 3 and saved_at = updated_at then pings else 'none' end";

/// A server's newest settings (empty when it has none).
async fn config_of(db: &PgPool, guild: i64) -> Result<Value, Fail> {
    let c: Option<Value> = sqlx::query_scalar(
        "select config from guild_config where guild_id = $1 order by version desc limit 1",
    )
    .bind(guild)
    .fetch_optional(db)
    .await?;
    Ok(c.unwrap_or_else(|| json!({})))
}

pub fn chars(v: &Value) -> usize {
    v.as_str().map_or(0, |s| s.chars().count())
}

pub fn embeds(m: &Value) -> &[Value] {
    m["embeds"].as_array().map_or(&[][..], Vec::as_slice)
}

pub fn rows(m: &Value) -> &[Value] {
    m["components"].as_array().map_or(&[][..], Vec::as_slice)
}

pub fn buttons(row: &Value) -> &[Value] {
    row["components"].as_array().map_or(&[][..], Vec::as_slice)
}

/// The embed keys that hold a link.
pub const LINKS: [&str; 6] = [
    "/url",
    "/author/url",
    "/author/icon_url",
    "/footer/icon_url",
    "/image/url",
    "/thumbnail/url",
];

/// The `custom_id` Brim answers for a ready-made button. Never read from the saved JSON.
/// `key` is `<message>:<copy>`; an answer button names its place in the message.
pub fn action_id(a: &str, key: &str, row: usize, button: usize) -> String {
    let tail = |p: &str| a.strip_prefix(p).unwrap_or_default();
    if a.starts_with("ticket:") {
        format!("tk2:open:{}", tail("ticket:"))
    } else if a.starts_with("form:") {
        format!("fm:o:{}", tail("form:"))
    } else if a.starts_with("giveaway_plan:") {
        format!("gw:p:{}", tail("giveaway_plan:"))
    } else if a.starts_with("giveaway:") {
        format!("gw:e:{}", tail("giveaway:"))
    } else if a == "answer" || a == "chain" || a.starts_with("info:") {
        format!("mb:{key}:{row}:b{button}")
    } else {
        brim_logging::embed::VERIFY_ACCEPT.into()
    }
}

/// What a saved draft still needs before Discord takes it; `None` when it can be sent.
pub fn missing(m: &Value) -> Option<String> {
    missing_in(m, false)
}

/// [`missing`] for a trigger answer (`answer`), where there is a member who wrote: member
/// variables are allowed there.
pub fn missing_in(m: &Value, answer: bool) -> Option<String> {
    let blank = |v: &Value| v.as_str().is_none_or(|s| s.trim().is_empty());
    if m["content"].as_str().is_none_or(|c| c.trim().is_empty()) && embeds(m).is_empty() {
        return Some("The message is empty: add text or an embed.".into());
    }
    for (i, e) in embeds(m).iter().enumerate() {
        let fields = e["fields"].as_array().map_or(&[][..], Vec::as_slice);
        if fields
            .iter()
            .any(|f| blank(&f["name"]) || blank(&f["value"]))
        {
            return Some(format!(
                "Embed {}: every field needs a name and a value.",
                i + 1
            ));
        }
        let text = ["/title", "/description", "/author/name", "/footer/text"]
            .iter()
            .any(|k| e.pointer(k).is_some_and(|v| !blank(v)));
        let img = |k| e.pointer(k).is_some_and(|v| !blank(v));
        if !text && fields.is_empty() && !img("/image/url") && !img("/thumbnail/url") {
            return Some(format!("Embed {} is empty.", i + 1));
        }
        // Discord refuses a footer without text and an author without a name.
        if e["footer"].is_object() && blank(&e["footer"]["text"]) {
            return Some(format!(
                "Embed {}: the footer needs text when it has an icon.",
                i + 1
            ));
        }
        if e["author"].is_object() && blank(&e["author"]["name"]) {
            return Some(format!(
                "Embed {}: the author needs a name when it has an icon or a link.",
                i + 1
            ));
        }
        let bad_link = LINKS.iter().any(|k| {
            e.pointer(k).and_then(Value::as_str).is_some_and(|u| {
                // An image may be a link variable as a whole: `{guild.icon}`.
                let var = k.ends_with("icon_url")
                    || k.starts_with("/image")
                    || k.starts_with("/thumbnail");
                let var = var && msgvars::LINKS.iter().any(|v| u == format!("{{{v}}}"));
                !u.is_empty() && !https(u) && !var
            })
        });
        if bad_link {
            return Some(format!(
                "Embed {}: links and images must start with https://",
                i + 1
            ));
        }
    }
    let (menus, links): (Vec<&Value>, Vec<&Value>) = rows(m)
        .iter()
        .flat_map(buttons)
        .partition(|c| c["type"] == 3);
    if !links.iter().all(|b| {
        !blank(&b["label"]) && (b["action"].is_string() || b["url"].as_str().is_some_and(https))
    }) {
        return Some(
            "Every button needs a label, and a link button a link that starts with https://".into(),
        );
    }
    for menu in menus {
        let opts = menu["options"].as_array().map_or(&[][..], Vec::as_slice);
        if opts.is_empty() {
            return Some("A menu needs at least one option.".into());
        }
        if opts
            .iter()
            .any(|o| blank(&o["label"]) || blank(&o["answer"]))
        {
            return Some("Every menu option needs a name and an answer.".into());
        }
    }
    // A button and each step of its chain answer alike.
    for b in links
        .iter()
        .flat_map(|b| std::iter::once(*b).chain(b["actions"].as_array().into_iter().flatten()))
        .filter(|b| b["action"] == "answer" && b["answer_from"].is_null())
    {
        if let Some(why) = missing_in(&b["answer"], true) {
            return Some(format!(
                "A private answer button: {}",
                why.trim_end_matches('.').to_lowercase() + "."
            ));
        }
    }
    // A press or a pick has no matched trigger word, so `{msg_trigger}` would show as typed.
    let pressed = rows(m).iter().flat_map(buttons).flat_map(|c| {
        let steps = c["actions"].as_array().into_iter().flatten();
        let opts = c["options"].as_array().into_iter().flatten();
        std::iter::once(&c["answer"]).chain(steps.chain(opts).map(|o| &o["answer"]))
    });
    if pressed
        .map(Value::to_string)
        .any(|t| msgvars::used(&t).contains(&"msg_trigger"))
    {
        return Some(
            "{msg_trigger} only works in a trigger answer: a button or menu answer has no trigger word."
                .into(),
        );
    }
    // A member variable needs a member: only a menu answer has one (the member who picked).
    let mut texts = vec![m["content"].as_str().unwrap_or("")];
    for e in embeds(m) {
        for k in ["/title", "/description", "/author/name", "/footer/text"]
            .iter()
            .chain(LINKS.iter())
        {
            texts.extend(e.pointer(k).and_then(Value::as_str));
        }
        for f in e["fields"].as_array().into_iter().flatten() {
            texts.extend(
                [f["name"].as_str(), f["value"].as_str()]
                    .into_iter()
                    .flatten(),
            );
        }
    }
    for c in rows(m).iter().flat_map(buttons) {
        texts.extend(
            [c["label"].as_str(), c["placeholder"].as_str()]
                .into_iter()
                .flatten(),
        );
        for o in c["options"].as_array().into_iter().flatten() {
            texts.extend(
                [o["label"].as_str(), o["description"].as_str()]
                    .into_iter()
                    .flatten(),
            );
        }
    }
    if let Some(v) = texts
        .iter()
        .flat_map(|t| msgvars::used(t))
        .find(|v| msgvars::MEMBER_ONLY.contains(v))
        .filter(|_| !answer)
    {
        return Some(format!(
            "{{{v}}} only works in a trigger answer or a menu answer, where there is a member who wrote or picked."
        ));
    }
    None
}

pub fn https(u: &str) -> bool {
    u.strip_prefix("https://")
        .is_some_and(|r| !r.trim().is_empty())
}

/// The footer time Discord gets: "now" and "+seconds" count from `now`, the moment of posting.
pub fn resolve_timestamp(e: &mut Value, now: chrono::DateTime<chrono::Utc>) {
    let at = match e["timestamp"].as_str() {
        Some("now") => now,
        Some(t) => match t.strip_prefix('+').and_then(|n| n.parse::<i64>().ok()) {
            Some(n) => now + chrono::Duration::seconds(n),
            None => return,
        },
        None => return,
    };
    e["timestamp"] = json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
}

/// Who a send may ping, from the author's own text before variables are filled, so a filled-in
/// value can never add a ping. `named`: the users and roles the text mentions; `all`: also
/// @everyone and @here. Anything else pings nobody.
/// Whether [`mentions`] lets the message ping anyone: only a Trusted Admin or higher sends such a
/// message, the same bar as saving it (`trusted_only`).
pub fn pings_members(allowed: &Value) -> bool {
    ["parse", "users", "roles"]
        .iter()
        .any(|k| allowed[k].as_array().is_some_and(|a| !a.is_empty()))
}

pub fn mentions(m: &Value, pings: &str) -> Value {
    if pings != "named" && pings != "all" {
        return json!({"parse": []});
    }
    let text = m["content"].as_str().unwrap_or("");
    let (mut users, mut roles) = (Vec::<String>::new(), Vec::<String>::new());
    for part in text.split("<@").skip(1) {
        let (role, rest) = match part.strip_prefix('&') {
            Some(r) => (true, r),
            None => (false, part.strip_prefix('!').unwrap_or(part)),
        };
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        // A real snowflake only: Discord refuses the whole send for a bad id.
        if id.parse::<u64>().map_or(true, |n| n == 0) || !rest[id.len()..].starts_with('>') {
            continue;
        }
        let list = if role { &mut roles } else { &mut users };
        // Discord takes at most 100 of each.
        if !list.contains(&id) && list.len() < 100 {
            list.push(id)
        }
    }
    // Only when the author wrote it: a filled-in name like "@everyone" must not ping everyone.
    let wrote = text.contains("@everyone") || text.contains("@here");
    let parse: Vec<&str> = if pings == "all" && wrote {
        vec!["everyone"]
    } else {
        vec![]
    };
    json!({"parse": parse, "users": users, "roles": roles})
}

/// A DM has no server, so a ready-made button or a menu could do nothing there: a DM copy keeps only
/// its links.
pub fn server_buttons_out(body: &mut Value) {
    let Some(rows) = body["components"].as_array_mut() else {
        return;
    };
    for r in rows.iter_mut() {
        if let Some(items) = r["components"].as_array_mut() {
            items.retain(|c| c["type"] == 2 && c["custom_id"].is_null());
        }
    }
    rows.retain(|r| !buttons(r).is_empty());
}

/// What Discord gets: variables and times filled in, empty text left out, no pings (the caller sets `allowed_mentions`), and
/// each menu given the `custom_id` the bot answers (`mb:<message>:<copy>:<row>`, `key` being
/// `<message>:<copy>`; option values are indexes).
/// `components` is always sent, so an edit in place also removes buttons taken off.
pub fn discord_body(m: &Value, key: &str, ctx: &msgvars::Ctx) -> Value {
    let now = chrono::DateTime::from_timestamp(ctx.now, 0).unwrap_or_else(chrono::Utc::now);
    // Filled text is cut to Discord's limit, since a long value must never stop a send.
    // `plain`: a part Discord shows without markdown, where an escaping backslash would show.
    let fill_as = |v: &mut Value, max: usize, plain: bool| {
        if let Some(t) = v.as_str() {
            let f = if plain {
                msgvars::fill_plain(t, ctx)
            } else {
                msgvars::fill(t, ctx)
            };
            *v = json!(f.chars().take(max).collect::<String>());
        }
    };
    let fill = |v: &mut Value, max: usize| fill_as(v, max, false);
    let embeds: Vec<Value> = embeds(m)
        .iter()
        .map(|e| {
            let mut e = e.clone();
            resolve_timestamp(&mut e, now);
            for (k, max, plain) in [
                ("/title", 256, false),
                ("/description", 4096, false),
                ("/author/name", 256, true),
                ("/footer/text", 2048, true),
            ] {
                if let Some(v) = e.pointer_mut(k) {
                    fill_as(v, max, plain)
                }
            }
            // A link is filled only when it is one link variable as a whole (an image slot); a
            // value inside a link would break it. One with no value (no server icon) is left out.
            for k in LINKS {
                let Some(v) = e.pointer_mut(k) else { continue };
                let whole = v
                    .as_str()
                    .and_then(|u| u.strip_prefix('{')?.strip_suffix('}'))
                    .is_some_and(|n| msgvars::LINKS.contains(&n));
                if whole {
                    fill(v, 2048);
                }
                if !v.as_str().is_some_and(|u| u.starts_with("https://")) {
                    let (parent, key) = k.rsplit_once('/').unwrap_or_default();
                    if let Some(o) = e.pointer_mut(parent).and_then(Value::as_object_mut) {
                        o.remove(key);
                    }
                    let gone = !parent.is_empty()
                        && e.pointer(parent)
                            .and_then(Value::as_object)
                            .is_some_and(|o| o.is_empty());
                    if gone {
                        e.as_object_mut().map(|o| o.remove(&parent[1..]));
                    }
                }
            }
            for f in e
                .get_mut("fields")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(v) = f.get_mut("name") {
                    fill(v, 256)
                }
                if let Some(v) = f.get_mut("value") {
                    fill(v, 1024)
                }
            }
            e
        })
        .collect();
    let components: Vec<Value> = rows(m)
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let items: Vec<Value> = buttons(row)
                .iter()
                .enumerate()
                .map(|(n, c)| {
                    let mut c = c.clone();
                    if c["type"] != 3 {
                        if let Some(v) = c.get_mut("label") {
                            fill_as(v, 80, true)
                        }
                        // The id is ours alone: a stored one is never sent.
                        let action = c.as_object_mut().and_then(|o| {
                            o.remove("custom_id");
                            // The answer stays in the Sent log's copy, never in what Discord gets.
                            o.remove("answer");
                            o.remove("answer_from");
                            o.remove("answer_copy");
                            o.remove("actions");
                            o.remove("action")
                        });
                        if let Some(a) = action.as_ref().and_then(Value::as_str) {
                            c["custom_id"] = json!(action_id(a, key, r, n));
                        }
                        return c;
                    }
                    let options: Vec<Value> = c["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                        .map(|(i, o)| {
                            let mut d = json!({"label": o["label"], "value": i.to_string()});
                            for k in ["description", "emoji"] {
                                if !o[k].is_null() {
                                    d[k] = o[k].clone();
                                }
                            }
                            d
                        })
                        .collect();
                    let mut d =
                        json!({"type": 3, "custom_id": format!("mb:{key}:{r}"), "options": options});
                    if let Some(p) = c["placeholder"].as_str().filter(|p| !p.is_empty()) {
                        d["placeholder"] = json!(p);
                    }
                    d
                })
                .collect();
            json!({"type": 1, "components": items})
        })
        .collect();
    let mut b =
        json!({"embeds": embeds, "components": components, "allowed_mentions": {"parse": []}});
    if chars(&m["content"]) > 0 {
        let t = msgvars::fill(m["content"].as_str().unwrap_or(""), ctx);
        b["content"] = json!(t.chars().take(2000).collect::<String>());
    }
    b
}

/// The values for the variables a message uses, read from Discord when it is sent. `channel` is
/// the channel it goes to, as Discord returned it.
pub async fn vars<R: Rest>(
    st: &R,
    guild: i64,
    channel: &Value,
    msg: &Value,
    answer: Option<&Answer>,
) -> Result<msgvars::Ctx, Fail> {
    let all = msg.to_string();
    let used = msgvars::used(&all);
    let mut c = msgvars::Ctx::now();
    if let Some(a) = answer {
        member_vars(st, guild, &mut c, a, &used).await?;
    }
    c.raw.insert(
        "channel",
        format!("<#{}>", channel["id"].as_str().unwrap_or("0")),
    );
    for (k, v) in [
        ("channel.name", "name"),
        ("channel.id", "id"),
        ("channel.topic", "topic"),
    ] {
        if let Some(x) = channel[v].as_str() {
            c.text.insert(k, x.into());
        }
    }
    if used.contains(&"channel.category") {
        if let Some(p) = channel["parent_id"].as_str() {
            if let Some(cat) = discord(st, Verb::Get, &format!("/channels/{p}"), None).await? {
                c.text.insert(
                    "channel.category",
                    cat["name"].as_str().unwrap_or("").into(),
                );
            }
        }
    }
    if crate::msgvars::needs_guild(&used) {
        if let Some(g) = discord(
            st,
            Verb::Get,
            &format!("/guilds/{guild}?with_counts=true"),
            None,
        )
        .await?
        {
            let count = |k: &str| g[k].as_u64().unwrap_or(0);
            let text = |k: &str| g[k].as_str().map(str::to_string);
            c.guild(msgvars::GuildFields {
                id: guild as u64,
                name: text("name").unwrap_or_default(),
                members: count("approximate_member_count"),
                boosts: count("premium_subscription_count"),
                tier: count("premium_tier"),
                owner: text("owner_id"),
                icon: text("icon"),
            });
        }
    }
    if used.contains(&"role.member_count") {
        // shortcut: counts the first 10 000 members; page further (or ask the bot's cache) for bigger servers.
        let mut after = 0u64;
        for _ in 0..10 {
            let page = discord(
                st,
                Verb::Get,
                &format!("/guilds/{guild}/members?limit=1000&after={after}"),
                None,
            )
            .await?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
            for m in &page {
                for r in m["roles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_str()?.parse().ok())
                {
                    *c.role_counts.entry(r).or_default() += 1;
                }
            }
            match page
                .last()
                .and_then(|m| m["user"]["id"].as_str()?.parse().ok())
            {
                Some(last) if page.len() == 1000 => after = last,
                _ => break,
            }
        }
    }
    Ok(c)
}

/// The emoji picker's custom emojis: this server's and Brim's own. Never other servers'.
/// This server's usable emojis and Brim's own, each as `{id, name, animated}`.
pub async fn emoji_lists<R: Rest>(st: &R, guild: i64) -> Result<(Vec<Value>, Vec<Value>), Fail> {
    let short = |e: &Value| json!({"id": e["id"], "name": e["name"], "animated": e["animated"].as_bool().unwrap_or(false)});
    let server = discord(st, Verb::Get, &format!("/guilds/{guild}/emojis"), None)
        .await?
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    // Brim's own emojis are a nice extra: a failure leaves them out.
    let bot = match st.app_id().await {
        Some(app) => match st
            .call(Verb::Get, &format!("/applications/{app}/emojis"), None)
            .await
        {
            Ok((200..=299, v)) => v["items"].as_array().cloned().unwrap_or_default(),
            _ => vec![],
        },
        None => vec![],
    };
    Ok((
        server
            .iter()
            .filter(|e| e["available"] != false)
            .map(short)
            .collect(),
        bot.iter().map(short).collect(),
    ))
}

/// The custom emoji ids a message uses: `<:name:id>` / `<a:name:id>` in any text, and the emoji
/// of buttons and menu options.
pub fn custom_emojis(m: &Value) -> Vec<String> {
    let mut out = vec![];
    let mut texts = vec![];
    collect_strings(m, &mut texts);
    for t in texts {
        for (i, _) in t.match_indices('<') {
            let r = &t[i + 1..];
            let r = r.strip_prefix('a').unwrap_or(r);
            let Some(r) = r.strip_prefix(':') else {
                continue;
            };
            let Some((name, rest)) = r.split_once(':') else {
                continue;
            };
            let Some((id, _)) = rest.split_once('>') else {
                continue;
            };
            if !name.is_empty() && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                out.push(id.to_string());
            }
        }
    }
    for row in rows(m) {
        for c in buttons(row) {
            let opts = c["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            for e in std::iter::once(&c["emoji"]).chain(opts.iter().map(|o| &o["emoji"])) {
                if let Some(id) = e["id"].as_str() {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

pub fn collect_strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

/// Calls Discord as the bot; `None` means 404, the statuses a user can fix become readable errors.
pub async fn discord<R: Rest>(
    st: &R,
    verb: Verb,
    path: &str,
    body: Option<Value>,
) -> Result<Option<Value>, Fail> {
    let (status, v) = st.call(verb, path, body).await?;
    match status {
        200..=299 => Ok(Some(v)),
        404 => Ok(None),
        _ if verb == Verb::Get => Err(anyhow::anyhow!("discord {status}: {v}").into()),
        403 => Err(Fail::Refused(
            "Brim needs View Channel, Send Messages and Embed Links in that channel".into(),
        )),
        400 => Err(Fail::Refused(format!("Discord refused the message: {v}"))),
        _ => Err(anyhow::anyhow!("discord {status}: {v}").into()),
    }
}

/// How many sends of one message the Sent log keeps.
pub const MAX_SENDS: i64 = 100;

/// A message checked for sending: its name, body, target channel (and Discord's view of it), the
/// `allowed_mentions` to use, and who it sends as (None: Brim).
pub struct Ready {
    pub name: String,
    pub msg: Value,
    pub channel: i64,
    pub ch: Value,
    pub pings: Value,
    pub webhook: Option<Value>,
}

/// Where an answer is taken from a saved message: (JSON pointer of the button or chain step, id).
pub fn answer_spots(msg: &Value) -> Vec<(String, i64)> {
    let mut from = vec![];
    for (r, row) in rows(msg).iter().enumerate() {
        for (n, b) in buttons(row).iter().enumerate() {
            let at = format!("/components/{r}/components/{n}");
            if let Some(f) = b["answer_from"].as_i64() {
                from.push((at.clone(), f));
            }
            for (k, step) in b["actions"].as_array().into_iter().flatten().enumerate() {
                if let Some(f) = step["answer_from"].as_i64() {
                    from.push((format!("{at}/actions/{k}"), f));
                }
            }
        }
    }
    from
}

/// The text and embeds of the saved message `from`, checked as an answer.
pub async fn answer_of<R: Rest>(st: &R, guild: i64, from: i64) -> Result<Value, Fail> {
    let src: Option<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select {MSG} from embeds where id = $1 and guild_id = $2"
    )))
    .bind(from)
    .bind(guild)
    .fetch_optional(st.db())
    .await?;
    let Some(src) = src else {
        return Err(Fail::Refused(
            "a private answer takes its text from a saved message that does not exist".into(),
        ));
    };
    let copy = json!({"content": src["content"], "embeds": src["embeds"]});
    if missing_in(&copy, true).is_some()
        || msgvars::used(&copy.to_string()).contains(&"msg_trigger")
    {
        return Err(Fail::Refused(
            "a private answer takes its text from a saved message that is empty or not ready"
                .into(),
        ));
    }
    Ok(copy)
}

/// An answer button that takes its answer from a saved message gets the text copied at save, so
/// the Sent log holds what this copy says. A message saved before that copy existed takes the
/// saved message's text now.
pub async fn copy_answers<R: Rest>(st: &R, guild: i64, msg: &mut Value) -> Result<(), Fail> {
    for (at, from) in answer_spots(msg) {
        let kept = msg
            .pointer(&format!("{at}/answer_copy"))
            .map(|c| json!({"content": c["content"], "embeds": c["embeds"]}));
        let copy = match kept {
            Some(c) => c,
            None => answer_of(st, guild, from).await?,
        };
        if let Some(o) = msg.pointer_mut(&at).and_then(Value::as_object_mut) {
            o.remove("answer_from");
            o.remove("answer_copy");
            o.insert("answer".into(), copy);
        }
    }
    Ok(())
}

pub async fn ready<R: Rest>(
    st: &R,
    guild: i64,
    id: i64,
    channel: Option<i64>,
    answer: bool,
) -> Result<Ready, Fail> {
    let (name, msg, saved, pings, webhook, trusted): (String, Value, Option<i64>, String, Option<Value>, bool) =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select name, {MSG}, channel_id, {PINGS}, webhook, saved_level >= 3 and saved_at = updated_at
             from embeds where id = $1 and guild_id = $2"
        )))
        .bind(id)
        .bind(guild)
        .fetch_optional(st.db())
        .await?
        .ok_or(Fail::NotFound)?;
    let mut msg = msg;
    copy_answers(st, guild, &mut msg).await?;
    if let Some(why) = missing_in(&msg, answer) {
        return Err(Fail::Refused(why));
    }
    let channel = channel
        .or(saved)
        .ok_or_else(|| Fail::Refused("Choose a channel first.".into()))?;
    // The bot is in many servers: never let an editor of this one post into another's channel.
    let ch = discord(st, Verb::Get, &format!("/channels/{channel}"), None)
        .await?
        .unwrap_or_default();
    if ch["guild_id"].as_str().and_then(|g| g.parse().ok()) != Some(guild) {
        return Err(Fail::Refused("that channel is not in this server".into()));
    }
    // Only this server's emojis and Brim's own: never one seen in another server.
    let used = custom_emojis(&msg);
    if !used.is_empty() {
        let (server, bot) = emoji_lists(st, guild).await?;
        let ok = |id: &String| {
            server
                .iter()
                .chain(&bot)
                .any(|e| e["id"].as_str() == Some(id))
        };
        if let Some(bad) = used.iter().find(|id| !ok(id)) {
            return Err(Fail::Refused(format!(
                "the emoji with id {bad} is not from this server or Brim: pick it again from the emoji button"
            )));
        }
    }
    // A webhook message an older image saved after a rollback (or a lower level, before the rule)
    // is not sent under that name until a Trusted Admin saves it again.
    if webhook.is_some() && !trusted {
        return Err(Fail::Refused(
            "this message sends as a webhook: an Owner, Extra Owner or Trusted Admin must save it again first".into(),
        ));
    }
    let pings = mentions(&msg, &pings);
    Ok(Ready {
        name,
        msg,
        channel,
        ch,
        pings,
        webhook,
    })
}

/// Why automated and lower-level sends wait: Brim protects the server now (the one rule,
/// `crate::protect::why`).
pub async fn emergency<R: Rest>(st: &R, guild: i64) -> Result<Option<&'static str>, Fail> {
    Ok(crate::protect::why(st.db(), guild).await?.map(|w| w.text()))
}

/// The one "may Brim post here" rule (`crate::post_here`) for a channel as Discord returned
/// it: in this server, not one of Brim's own channels (also through its parent or, for a thread,
/// the parent's parent), and, with `typed`, a channel type the sender can post in (`threads`: a
/// thread too). The edit of a copy already posted passes `typed` false.
pub async fn may_post<R: Rest>(
    st: &R,
    guild: i64,
    ch: &Value,
    threads: bool,
    typed: bool,
) -> Result<(), Fail> {
    if ch["guild_id"].as_str().and_then(|g| g.parse().ok()) != Some(guild) {
        return Err(Fail::Refused("that channel is not in this server".into()));
    }
    let id = ch["id"].as_str().and_then(|c| c.parse().ok()).unwrap_or(0);
    let up = parents(st, ch).await?;
    let config = config_of(st.db(), guild).await?;
    let at = crate::post_here::Channel {
        id,
        kind: ch["type"].as_u64().filter(|_| typed),
        up: &up,
    };
    match crate::post_here::refusal(st.db(), guild, &config, &at, threads).await? {
        Some(why) => Err(Fail::Refused(why)),
        None => Ok(()),
    }
}

/// The parent of a channel (Discord's channel object) and, for a thread, the parent's parent.
pub async fn parents<R: Rest>(st: &R, ch: &Value) -> Result<Vec<i64>, Fail> {
    let parent = |c: &Value| c["parent_id"].as_str().and_then(|p| p.parse::<i64>().ok());
    let Some(p) = parent(ch) else {
        return Ok(vec![]);
    };
    // 10, 11 and 12 are the thread types.
    if !matches!(ch["type"].as_u64(), Some(10..=12)) {
        return Ok(vec![p]);
    }
    let up = discord(st, Verb::Get, &format!("/channels/{p}"), None).await?;
    Ok([Some(p), up.as_ref().and_then(parent)]
        .into_iter()
        .flatten()
        .collect())
}

/// Who a copy is sent for: a person (Send), a schedule or a trigger rule (no audit line; its rule
/// id instead).
pub struct Sender {
    pub user: i64,
    /// The Sent log's "how", e.g. "Sent by alex" or "Sent by the schedule “every day at 09:00”".
    pub who: String,
    pub rule: Option<i64>,
    /// A trigger rule's answer to a member's message.
    pub answer: Option<Answer>,
    /// A sticky's repost: not shown in the Sent log, its own per-minute cap.
    pub sticky: bool,
}

/// What a trigger answer needs besides the message: the member who wrote (as Discord's member
/// object), the word or pattern found, where it was written, and how to answer.
pub struct Answer {
    pub member: Value,
    pub matched: String,
    pub channel: i64,
    pub message: i64,
    /// Reply to the member's message (in the channel only).
    pub reply: bool,
    /// Answer by DM to the member instead of in the channel.
    pub dm: bool,
    /// Seconds after which Brim deletes the answer.
    pub delete_after: Option<i64>,
}

/// Trigger answers per server per minute (plan 4: their own budget).
pub const TRIGGER_CAP: i64 = 10;
/// DMs per server per hour (trigger answers and cooldown notes; plan 4, ban risk).
pub const DM_CAP: i64 = 30;

/// Member variables for a trigger answer, from Discord's member object.
pub async fn member_vars<R: Rest>(
    st: &R,
    guild: i64,
    c: &mut msgvars::Ctx,
    a: &Answer,
    used: &[&str],
) -> Result<(), Fail> {
    let m = &a.member;
    let u = &m["user"];
    let uid: u64 = u["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0);
    let joined = m["joined_at"]
        .as_str()
        .and_then(|j| chrono::DateTime::parse_from_rfc3339(j).ok());
    c.member(
        guild,
        msgvars::MemberFields {
            id: uid,
            username: u["username"].as_str().unwrap_or(""),
            nick: m["nick"].as_str(),
            global_name: u["global_name"].as_str(),
            member_avatar: m["avatar"].as_str().map(String::from),
            user_avatar: u["avatar"].as_str().map(String::from),
            joined: joined.map(|j| j.timestamp()),
        },
    );
    c.raw.insert(
        "message.link",
        format!(
            "https://discord.com/channels/{guild}/{}/{}",
            a.channel, a.message
        ),
    );
    c.text.insert("msg_trigger", a.matched.clone());
    if used.contains(&"member.top_role") {
        let roles = discord(st, Verb::Get, &format!("/guilds/{guild}/roles"), None)
            .await?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let pos = |id: &str| {
            roles
                .iter()
                .find(|r| r["id"].as_str() == Some(id))
                .and_then(|r| r["position"].as_i64())
                .unwrap_or(0)
        };
        match m["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .max_by_key(|r| pos(r))
        {
            Some(r) => c.raw.insert("member.top_role", format!("<@&{r}>")),
            None => c.text.insert("member.top_role", "@everyone".into()),
        };
    }
    Ok(())
}

/// Posts one copy of a ready message and logs it in the Sent log: (message id, a warning about
/// pictures Discord could not load). A schedule's copy is refused (`Ok(None)`) past the per-minute
/// cap, counted in the database so a restart cannot reset it.
pub async fn send_copy<R: Rest>(
    st: &R,
    guild: i64,
    id: i64,
    r: Ready,
    by: Sender,
) -> Result<Option<(i64, Option<String>)>, Fail> {
    let Ready {
        msg,
        channel,
        ch,
        pings,
        webhook,
        ..
    } = r;
    let a = by.answer.as_ref();
    let dm_user: Option<i64> = a
        .filter(|a| a.dm)
        .and_then(|a| a.member["user"]["id"].as_str()?.parse().ok());
    // A DM cannot come from a webhook, and a trigger answer never pings (plan 4).
    let webhook = webhook.filter(|_| dm_user.is_none());
    // Nor does a sticky's repost (plan 4: it would ping on every repost).
    let pings = if a.is_some() || by.sticky {
        json!({"parse": []})
    } else {
        pings
    };
    let detail = match &webhook {
        Some(w) => format!(
            "{} as the webhook “{}”",
            by.who,
            w["name"].as_str().unwrap_or("")
        ),
        None => by.who.clone(),
    };
    let (source, cap) = match (a, by.rule) {
        _ if by.sticky => ("sticky", STICKY_CAP),
        (Some(_), _) => ("trigger", TRIGGER_CAP),
        (None, Some(_)) => ("schedule", SCHEDULE_CAP),
        (None, None) => ("manual", 0),
    };
    // A DM goes to the member's DM channel, made (or found) by Discord.
    let target = match dm_user {
        Some(u) => discord(
            st,
            Verb::Post,
            "/users/@me/channels",
            Some(json!({"recipient_id": u.to_string()})),
        )
        .await?
        .and_then(|c| c["id"].as_str()?.parse::<i64>().ok())
        .ok_or_else(|| Fail::Refused("Discord did not open a DM with that member".into()))?,
        None => channel,
    };
    // The log row comes first: its id goes into the menus' custom_id. An automated row is the
    // claim on its per-minute cap (and a DM's on the hourly DM cap).
    let mut tx = st.db().begin().await?;
    if source != "manual" {
        sqlx::query("select pg_advisory_xact_lock(hashtext('message_sends'), $1::int)")
            .bind((guild % i64::from(i32::MAX)) as i32)
            .execute(&mut *tx)
            .await?;
    }
    if dm_user.is_some() && !dm_claim(&mut tx, guild).await? {
        return Ok(None);
    }
    let send: Option<i64> = sqlx::query_scalar(
        "insert into message_sends (embed_id, guild_id, channel_id, body, sent_by, detail, source, rule_id, dm_user, delete_at)
         select $1, $2, $3, $4, $5, $6, $7, $8, $10, now() + make_interval(secs => $11)
         where $7 = 'manual' or (select count(*) from message_sends where guild_id = $2 and source = $7
                                 and sent_at > now() - interval '1 minute') < $9
         returning id",
    )
    .bind(id)
    .bind(guild)
    .bind(target)
    .bind(&msg)
    .bind(by.user)
    .bind(&detail)
    .bind(source)
    .bind(by.rule)
    .bind(cap)
    .bind(dm_user)
    .bind(a.and_then(|a| a.delete_after).map(|d| d as f64))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(send) = send else {
        return Ok(None);
    };
    tx.commit().await?;
    let posted = async {
        let mut body = discord_body(
            &msg,
            &format!("{id}:{send}"),
            &vars(st, guild, &ch, &msg, a).await?,
        );
        body["allowed_mentions"] = pings;
        if dm_user.is_some() {
            server_buttons_out(&mut body);
        }
        if let Some(w) = &webhook {
            let (m, hook, v) = msghook::post(st, guild, channel, w, body).await?;
            // The id at once: Auto Mod waits for it (`msghook::sent_by_us`).
            sqlx::query("update message_sends set webhook_id = $1, posted_id = $3 where id = $2")
                .bind(hook)
                .bind(send)
                .bind(m)
                .execute(st.db())
                .await?;
            return Ok((m, v));
        }
        if let Some(a) = a.filter(|a| a.reply && !a.dm) {
            body["message_reference"] =
                json!({"message_id": a.message.to_string(), "fail_if_not_exists": true});
        }
        let v = discord(
            st,
            Verb::Post,
            &format!("/channels/{target}/messages"),
            Some(body),
        )
        .await?
        .ok_or_else(|| Fail::Refused("that channel no longer exists".into()))?;
        let m = v["id"]
            .as_str()
            .and_then(|m| m.parse::<i64>().ok())
            .ok_or_else(|| Fail::from(anyhow::anyhow!("no message id")))?;
        Ok((m, v))
    }
    .await;
    let (m, answer) = match posted {
        Ok(m) => m,
        Err(e) => {
            sqlx::query("delete from message_sends where id = $1")
                .bind(send)
                .execute(st.db())
                .await?;
            return Err(e);
        }
    };
    // The id before the pauses below: the copy's buttons need it, and the request can end in them.
    sqlx::query("update message_sends set posted_id = $1 where id = $2")
        .bind(m)
        .bind(send)
        .execute(st.db())
        .await?;
    let mut warning = unloaded(&answer);
    // Discord answers before it has fetched a picture it has not seen yet (width 0), then loads
    // it a moment later: read the copy again before calling it not loaded.
    for wait in [2, 3] {
        if warning.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        match discord(
            st,
            Verb::Get,
            &format!("/channels/{target}/messages/{m}"),
            None,
        )
        .await
        {
            Ok(Some(v)) => warning = unloaded(&v),
            // Cannot read it back (no Read Message History, or deleted): keep the first answer.
            _ => break,
        }
    }
    // The warning stays on the copy's row in the Sent log (a toast closes too soon to act on it).
    sqlx::query("update message_sends set warning = $2 where id = $1")
        .bind(send)
        .bind(&warning)
        .execute(st.db())
        .await?;
    // `message_*` and `published`: the newest copy in a channel, for the list's Sent mark and
    // older copies' menus (a DM is not one).
    if dm_user.is_none() && !by.sticky {
        sqlx::query("update embeds set message_channel = $1, message_id = $2, published = $3 where id = $4 and guild_id = $5")
            .bind(channel)
            .bind(m)
            .bind(&msg)
            .bind(id)
            .bind(guild)
            .execute(st.db())
            .await?;
    }
    sqlx::query(
        "delete from message_sends where embed_id = $1 and guild_id = $3 and delete_at is null and source <> 'sticky' and id not in
         (select id from message_sends where embed_id = $1 and guild_id = $3 and source <> 'sticky' order by sent_at desc, id desc limit $2)",
    )
    .bind(id)
    .bind(MAX_SENDS)
    .bind(guild)
    .execute(st.db())
    .await?;
    Ok(Some((m, warning)))
}

/// Claims one DM of the server's hourly budget (call under the `message_sends` advisory lock).
pub async fn dm_claim(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guild: i64,
) -> Result<bool, Fail> {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from message_dms where guild_id = $1 and sent_at > now() - interval '1 hour'",
    )
    .bind(guild)
    .fetch_one(&mut **tx)
    .await?;
    if n >= DM_CAP {
        return Ok(false);
    }
    sqlx::query("insert into message_dms (guild_id) values ($1)")
        .bind(guild)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

/// Scheduled sends per server per minute (plan 4: separate from trigger answers and stickies).
pub const SCHEDULE_CAP: i64 = 10;
/// Sticky reposts per server per minute (plan 4).
pub const STICKY_CAP: i64 = 12;

/// Discord fetches a link's picture when the message is sent and answers with its size; 0 x 0
/// means it could not load it (a page instead of a picture, or a site that blocks Discord), and
/// the slot then shows nothing in Discord although a browser shows the picture. Author and footer
/// icons come back without a size, so only the thumbnail and the big image can be checked.
pub fn unloaded(answer: &Value) -> Option<String> {
    let mut gone = Vec::new();
    let embeds = answer["embeds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for (i, e) in embeds.iter().enumerate() {
        for (k, what) in [("thumbnail", "thumbnail"), ("image", "big image")] {
            if e[k].is_object() && e[k]["width"].as_u64().unwrap_or(0) == 0 {
                gone.push(if embeds.len() > 1 {
                    format!("the {what} of embed {}", i + 1)
                } else {
                    format!("the {what}")
                });
            }
        }
    }
    (!gone.is_empty()).then(|| {
        format!(
            "Discord could not load {}, so it does not show in Discord. Use a direct link to the picture itself (in the browser: right-click the picture > Copy image address), ending in .png, .jpg, .gif or .webp. Some sites block Discord from loading their pictures; upload it to Discord and copy its link instead.",
            gone.join(" and ")
        )
    })
}

/// Deletes a copy Brim posted for a sticky (by the id it stored, never another message) and
/// marks its Sent log row as gone; a copy already gone counts as done. False when the delete
/// failed.
pub async fn remove_sticky_copy<R: Rest>(
    st: &R,
    guild: i64,
    channel: i64,
    posted: i64,
    send: Option<i64>,
) -> bool {
    let hook: Option<i64> = match send {
        Some(s) => sqlx::query_scalar(
            "select webhook_id from message_sends where id = $1 and guild_id = $2",
        )
        .bind(s)
        .bind(guild)
        .fetch_optional(st.db())
        .await
        .ok()
        .flatten()
        .flatten(),
        None => None,
    };
    let r = match hook {
        Some(h) => msghook::delete(st, guild, h, channel, posted).await,
        None => discord(
            st,
            Verb::Delete,
            &format!("/channels/{channel}/messages/{posted}"),
            None,
        )
        .await
        .map(|_| ()),
    };
    if let Err(e) = r {
        tracing::warn!(%e, channel, posted, "deleting an old sticky copy failed");
        return false;
    }
    let q = match send {
        Some(id) => {
            sqlx::query("update message_sends set posted_id = null where id = $1 and guild_id = $2")
                .bind(id)
                .bind(guild)
        }
        None => sqlx::query(
            "update message_sends set posted_id = null where posted_id = $1 and guild_id = $2 and source = 'sticky'",
        )
        .bind(posted)
        .bind(guild),
    };
    if let Err(e) = q.execute(st.db()).await {
        tracing::warn!(?e, "marking an old sticky copy gone failed");
    }
    true
}

/// A copy that is gone in Discord: its row loses Jump and Edit message, and the list's Sent mark
/// goes when it pointed at this copy.
pub async fn copy_gone(db: impl sqlx::PgExecutor<'_>, send: i64) -> sqlx::Result<()> {
    sqlx::query(
        "WITH old AS (SELECT embed_id, guild_id, posted_id FROM message_sends WHERE id = $1),
         off AS (UPDATE message_sends SET posted_id = NULL WHERE id = $1)
         UPDATE embeds e SET message_channel = NULL, message_id = NULL FROM old
         WHERE e.id = old.embed_id AND e.guild_id = old.guild_id AND e.message_id = old.posted_id",
    )
    .bind(send)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a server only a link does something: a press of anything else has no answer.
    #[test]
    fn a_dm_copy_keeps_only_its_links() {
        let link = json!({"type": 2, "style": 5, "label": "x", "url": "https://e.com"});
        let mut body = json!({"components": [
            {"type": 1, "components": [link, {"type": 2, "style": 1, "label": "y", "custom_id": "a"}]},
            {"type": 1, "components": [{"type": 3, "custom_id": "mb:1:2:0", "options": []}]},
        ]});
        server_buttons_out(&mut body);
        let kept = json!([{"type": 1, "components": [link]}]);
        assert_eq!(body["components"], kept);
    }

    /// An answer step of a chain needs text or an embed, as an answer button does.
    #[test]
    fn an_empty_answer_step_is_not_ready() {
        let msg = |second: Value| {
            json!({"content": "hi", "components": [{"type": 1, "components": [
                {"type": 2, "style": 1, "label": "x", "action": "chain", "actions": [
                    {"action": "answer", "answer": {"content": "a"}}, second]}]}]})
        };
        let empty = msg(json!({"action": "answer", "answer": {"content": " "}}));
        assert!(missing(&empty).unwrap().contains("private answer"));
        assert!(missing(&msg(json!({"action": "answer"}))).is_some());
        for ok in [
            json!({"action": "answer", "answer": {"content": "b"}}),
            json!({"action": "answer", "answer_from": 4}),
            json!({"action": "info:me"}),
        ] {
            assert_eq!(missing(&msg(ok)), None);
        }
    }
}
