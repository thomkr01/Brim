//! Message Builder menus and answer buttons: a member picks an option of a menu Brim posted
//! (`mb:<message>:<row>`) or presses an answer button (`mb:<message>:<copy>:<row>:b<button>`) and
//! gets the answer as a reply only they can see. Nothing else happens.
use anyhow::Result;
use brim_core::msgvars::{self, Ctx};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{AllowedMentions, Embed, MessageFlags},
    http::attachment::Attachment,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{marker::GuildMarker, Id},
};

use crate::{app::App, infobtn::Out};

pub const PREFIX: &str = "mb:";

/// Last answer per (member, saved message, place), recent answers per server, and recent answers
/// per (server, member), in ms.
type Hits = (
    HashMap<(u64, i64, usize), i64>,
    HashMap<u64, Vec<i64>>,
    HashMap<(u64, u64), Vec<i64>>,
);
static HITS: LazyLock<Mutex<Hits>> = LazyLock::new(Default::default);

/// The answers one member gets a minute in one server, over all buttons and menus, so one member
/// cannot use up the server's `cap` alone.
const MEMBER_MINUTE: usize = 20;

/// 1 answer per 3 seconds per member and menu or button, `MEMBER_MINUTE` a minute per member, and
/// `cap` a minute per server. `slot` tells the places of a message apart: a menu row, or a button
/// after the 5 rows.
fn allowed(guild: u64, user: u64, id: i64, slot: usize, now: i64, cap: usize) -> bool {
    let mut h = HITS.lock().unwrap_or_else(|e| e.into_inner());
    let (per_place, per_server, per_member) = &mut *h;
    if per_place.len() > 10_000 {
        per_place.retain(|_, t| now - *t < 3_000);
    }
    if per_member.len() > 10_000 {
        per_member.retain(|_, t| t.last().is_some_and(|t| now - t < 60_000));
    }
    if per_place
        .get(&(user, id, slot))
        .is_some_and(|t| now - t < 3_000)
    {
        return false;
    }
    let m = per_member.entry((guild, user)).or_default();
    m.retain(|t| now - t < 60_000);
    if m.len() >= MEMBER_MINUTE {
        return false;
    }
    let s = per_server.entry(guild).or_default();
    s.retain(|t| now - t < 60_000);
    if s.len() >= cap {
        return false;
    }
    s.push(now);
    m.push(now);
    per_place.insert((user, id, slot), now);
    true
}

/// What a press answers: text and embeds, as stored in the copy's Sent log row.
struct Said {
    content: String,
    embeds: Vec<Value>,
}

/// The place a press names: an option of the menu in a row, or a button of a row.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Option(usize, usize),
    Button(usize, usize),
}

impl Spot {
    fn slot(self) -> usize {
        match self {
            Self::Option(row, _) => row,
            Self::Button(row, b) => 5 + row * 5 + b,
        }
    }
}

/// The message body of this copy in this server: from that copy's Sent log row (the message as
/// that copy shows it), or, for a copy sent before the Sent log (`send` None), the copy Brim last
/// posted. Never a draft saved since. `None` when the message or the copy is gone. The server must
/// match, so a menu never reads another server's message.
async fn body(
    app: &App,
    guild: i64,
    id: i64,
    send: Option<i64>,
    posted: i64,
) -> Result<Option<Value>> {
    let m: Option<Option<Value>> = match send {
        Some(send) => sqlx::query_scalar(
            "select body from message_sends where id = $1 and embed_id = $2 and guild_id = $3",
        )
        .bind(send)
        .bind(id)
        .bind(guild)
        .fetch_optional(&app.pool)
        .await?
        .map(Some),
        // A copy from before the Sent log: its own seeded row, found by its Discord message id.
        None => match sqlx::query_scalar(
            "select body from message_sends where posted_id = $1 and embed_id = $2 and guild_id = $3",
        )
        .bind(posted)
        .bind(id)
        .bind(guild)
        .fetch_optional(&app.pool)
        .await?
        {
            Some(b) => Some(Some(b)),
            None => sqlx::query_scalar("select published from embeds where id = $1 and guild_id = $2")
                .bind(id)
                .bind(guild)
                .fetch_optional(&app.pool)
                .await?,
        },
    };
    Ok(m.flatten())
}

/// The answer at `spot` of a copy's body. `None` when the menu, option or button is gone, is not an
/// answer, or says nothing.
fn said(body: &Value, spot: Spot) -> Option<Said> {
    let (content, embeds) = match spot {
        Spot::Option(row, opt) => {
            let a = body.pointer(&format!(
                "/components/{row}/components/0/options/{opt}/answer"
            ))?;
            (a.as_str()?.to_string(), vec![])
        }
        Spot::Button(row, b) => {
            let b = body.pointer(&format!("/components/{row}/components/{b}"))?;
            if b["action"] != "answer" {
                return None;
            }
            (
                b["answer"]["content"].as_str().unwrap_or_default().into(),
                b["answer"]["embeds"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            )
        }
    };
    (!content.trim().is_empty() || !embeds.is_empty()).then_some(Said { content, embeds })
}

/// What a press does: give a typed answer, or show one kind of info (`info:<kind>`).
enum Act {
    Say(Said),
    Info(String),
    /// The steps of a chain, in order (`actions` of the button).
    Chain(Vec<Value>),
    /// An answer button that counts its presses: the first press counts and answers, a second
    /// press takes the count back.
    Count(Said),
}

/// The action at `spot` of a copy's body, as [`said`] reads an answer.
fn act(body: &Value, spot: Spot) -> Option<Act> {
    if let Spot::Button(row, b) = spot {
        let a = body.pointer(&format!("/components/{row}/components/{b}/action"));
        if a.is_some_and(|a| a == "chain") {
            let steps = body.pointer(&format!("/components/{row}/components/{b}/actions"));
            return steps.and_then(Value::as_array).cloned().map(Act::Chain);
        }
        if let Some(kind) = a
            .and_then(Value::as_str)
            .and_then(|a| a.strip_prefix("info:"))
        {
            return Some(Act::Info(kind.into()));
        }
    }
    let counts = matches!(spot, Spot::Button(row, b)
        if body.pointer(&format!("/components/{row}/components/{b}/count")).is_some_and(|c| c == true));
    said(body, spot).map(if counts { Act::Count } else { Act::Say })
}

/// Counts the press of `user` on the button at `slot` of copy `send`, or takes it back when it
/// was counted. One statement and one small write, no call to Discord. True when it counted.
async fn toggle(app: &App, guild: i64, send: i64, slot: usize, user: i64) -> Result<bool> {
    let counted: Option<i32> = sqlx::query_scalar(
        "WITH gone AS (DELETE FROM button_presses WHERE send_id = $1 AND slot = $2 AND user_id = $3 RETURNING 1)
         INSERT INTO button_presses (send_id, slot, user_id)
         SELECT $1, $2, $3 WHERE NOT EXISTS (SELECT 1 FROM gone) RETURNING 1",
    )
    .bind(send)
    .bind(slot as i16)
    .bind(user)
    .fetch_optional(&app.pool)
    .await?;
    brim_core::stats::spawn(
        &app.pool,
        guild,
        "button_press",
        "message",
        if counted.is_some() { 1 } else { -1 },
        None,
    );
    Ok(counted.is_some())
}

/// An embed of an answer with its variables filled. Only what Discord takes in an answer stays:
/// no timestamp, and a link only when it starts with https://.
fn embed(e: &Value, ctx: &Ctx) -> Option<Embed> {
    let mut e = e.clone();
    let o = e.as_object_mut()?;
    o.remove("timestamp");
    o.insert("type".into(), "rich".into());
    for (ptr, max) in [
        ("/title", 256),
        ("/description", 4096),
        ("/author/name", 256),
        ("/footer/text", 2048),
    ] {
        if let Some(t) = e.pointer_mut(ptr) {
            if let Some(f) = t.as_str().map(|t| msgvars::fill(t, ctx)) {
                *t = f.chars().take(max).collect::<String>().into();
            }
        }
    }
    for f in e
        .get_mut("fields")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        for (k, max) in [("name", 256), ("value", 1024)] {
            if let Some(t) = f[k].as_str().map(|t| msgvars::fill(t, ctx)) {
                f[k] = t.chars().take(max).collect::<String>().into();
            }
        }
        f["inline"] = f["inline"].as_bool().unwrap_or(false).into();
    }
    // A variable with no value (a channel with no topic) leaves an empty field, which Discord refuses.
    if let Some(f) = e.get_mut("fields").and_then(Value::as_array_mut) {
        f.retain(|f| {
            !f["name"].as_str().unwrap_or("").trim().is_empty()
                && !f["value"].as_str().unwrap_or("").trim().is_empty()
        });
        f.truncate(25);
    }
    for ptr in [
        "/url",
        "/image/url",
        "/thumbnail/url",
        "/author/url",
        "/author/icon_url",
        "/footer/icon_url",
    ] {
        let bad = e
            .pointer(ptr)
            .is_some_and(|u| !u.as_str().is_some_and(|u| u.starts_with("https://")));
        let Some((parent, key)) = ptr.rsplit_once('/').filter(|_| bad) else {
            continue;
        };
        if let Some(o) = e.pointer_mut(parent).and_then(Value::as_object_mut) {
            o.remove(key);
        }
        // An image, thumbnail, author or footer left with nothing goes too.
        if !parent.is_empty()
            && e.pointer(parent)
                .is_some_and(|p| p.as_object().is_some_and(|p| p.is_empty()))
        {
            e.as_object_mut().map(|o| o.remove(&parent[1..]));
        }
    }
    serde_json::from_value(e).ok()
}

/// The characters Discord counts in an embed.
fn embed_len(e: &Embed) -> usize {
    let c = |s: &Option<String>| s.as_ref().map_or(0, |s| s.chars().count());
    c(&e.title)
        + c(&e.description)
        + e.author.as_ref().map_or(0, |a| a.name.chars().count())
        + e.footer.as_ref().map_or(0, |f| f.text.chars().count())
        + e.fields
            .iter()
            .map(|f| f.name.chars().count() + f.value.chars().count())
            .sum::<usize>()
}

/// The values for the variables an answer uses: the member who picked, the server, the channel.
async fn vars(app: &App, i: &Interaction, text: &str) -> Result<Ctx> {
    let used = msgvars::used(text);
    let mut c = Ctx::now();
    // A press has no trigger word: an answer saved before the save refused it shows nothing.
    c.text.insert("msg_trigger", String::new());
    let Some(gid) = i.guild_id else {
        return Ok(c);
    };
    if let Some(m) = &i.member {
        if let Some(u) = &m.user {
            let uid = u.id.get();
            c.raw.insert("member", format!("<@{uid}>"));
            c.text.insert("member.id", uid.to_string());
            c.text.insert("member.username", u.name.clone());
            c.text.insert(
                "member.display_name",
                m.nick
                    .clone()
                    .or_else(|| u.global_name.clone())
                    .unwrap_or_else(|| u.name.clone()),
            );
            let avatar = match (m.avatar, u.avatar) {
                (Some(h), _) => {
                    format!("https://cdn.discordapp.com/guilds/{gid}/users/{uid}/avatars/{h}.png")
                }
                (None, Some(h)) => format!("https://cdn.discordapp.com/avatars/{uid}/{h}.png"),
                (None, None) => format!(
                    "https://cdn.discordapp.com/embed/avatars/{}.png",
                    (uid >> 22) % 6
                ),
            };
            c.raw.insert("member.avatar", avatar);
            c.raw.insert(
                "member.created_at",
                format!("<t:{}:R>", msgvars::snowflake_secs(uid)),
            );
        }
        if let Some(j) = m.joined_at {
            c.raw
                .insert("member.joined_at", format!("<t:{}:R>", j.as_secs()));
        }
        if used.contains(&"member.top_role") {
            let info = app.guild_info(gid).await?;
            match m
                .roles
                .iter()
                .max_by_key(|r| info.roles.get(r).copied().unwrap_or(0))
            {
                Some(r) => c.raw.insert("member.top_role", format!("<@&{r}>")),
                None => c.text.insert("member.top_role", "@everyone".into()),
            };
        }
    }
    if let Some(ch) = &i.channel {
        c.raw.insert("channel", format!("<#{}>", ch.id));
        c.text.insert("channel.id", ch.id.to_string());
        if let Some(n) = &ch.name {
            c.text.insert("channel.name", n.clone());
        }
        if let Some(t) = &ch.topic {
            c.text.insert("channel.topic", t.clone());
        }
        if let (true, Some(p)) = (used.contains(&"channel.category"), ch.parent_id) {
            if let Some(n) = app.http.channel(p).await?.model().await?.name {
                c.text.insert("channel.category", n);
            }
        }
    }
    if let (Some(ch), Some(msg)) = (&i.channel, &i.message) {
        c.raw.insert(
            "message.link",
            format!("https://discord.com/channels/{gid}/{}/{}", ch.id, msg.id),
        );
    }
    if brim_core::msgvars::needs_guild(&used) {
        let g = app.http.guild(gid).with_counts(true).await?.model().await?;
        c.text.insert("guild.name", g.name);
        c.text.insert("guild.id", gid.to_string());
        c.text.insert(
            "guild.member_count",
            g.approximate_member_count.unwrap_or(0).to_string(),
        );
        c.text.insert(
            "guild.premium_subscription_count",
            g.premium_subscription_count.unwrap_or(0).to_string(),
        );
        c.text.insert(
            "guild.premium_tier",
            match u8::from(g.premium_tier) {
                0 => "No level".into(),
                n => format!("Level {n}"),
            },
        );
        c.raw.insert("guild.owner_id", format!("<@{}>", g.owner_id));
        if let Some(h) = g.icon {
            c.raw.insert(
                "guild.icon",
                format!("https://cdn.discordapp.com/icons/{gid}/{h}.png"),
            );
        }
        c.raw.insert(
            "guild.created_at",
            format!("<t:{}:R>", msgvars::snowflake_secs(gid.get())),
        );
    }
    if used.contains(&"role.member_count") {
        c.role_counts = role_counts(app, gid).await?;
    }
    Ok(c)
}

/// Role member counts per server, kept a minute, so many menu clicks do not ask Discord each time.
type Counts = HashMap<u64, (std::time::Instant, HashMap<u64, u64>)>;
static ROLE_COUNTS: LazyLock<Mutex<Counts>> = LazyLock::new(Default::default);

/// One request for every role's member count (Discord's role member counts), for any server size.
pub(crate) async fn role_counts(app: &App, gid: Id<GuildMarker>) -> Result<HashMap<u64, u64>> {
    const FRESH: std::time::Duration = std::time::Duration::from_secs(60);
    {
        let mut all = ROLE_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, (at, _)| at.elapsed() < FRESH);
        if let Some((_, counts)) = all.get(&gid.get()) {
            return Ok(counts.clone());
        }
    }
    let counts: HashMap<u64, u64> = app
        .http
        .role_member_counts(gid)
        .await?
        .model()
        .await?
        .into_iter()
        .map(|(r, n)| (r.get(), n))
        .collect();
    let mut all = ROLE_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    all.insert(gid.get(), (std::time::Instant::now(), counts.clone()));
    Ok(counts)
}

/// `<message>:<copy>:<row>`, or `<message>:<row>` from a copy sent before the Sent log, or
/// `<message>:<copy>:<row>:b<button>` for a button.
fn parse(rest: &str) -> Option<(i64, Option<i64>, usize, Option<usize>)> {
    let p: Vec<&str> = rest.split(':').collect();
    let num = |s: &str| s.parse::<i64>().ok();
    let idx = |s: &str| s.parse::<usize>().ok();
    match p[..] {
        [id, row] => Some((num(id)?, None, idx(row)?, None)),
        [id, send, row] => Some((num(id)?, Some(num(send)?), idx(row)?, None)),
        [id, send, row, b] => Some((
            num(id)?,
            Some(num(send)?),
            idx(row)?,
            Some(idx(b.strip_prefix('b')?)?),
        )),
        _ => None,
    }
}

/// A short reply entry as the answer: the server's own text when it has one.
async fn refusal(app: &App, guild: Option<Id<GuildMarker>>, key: &str) -> Out {
    match guild {
        Some(g) => {
            let said = crate::reply::say(app, g, key, &[]).await;
            Out {
                content: said.text,
                embeds: said.embeds,
                ..Default::default()
            }
        }
        // Outside a server there is no edited version to use.
        None => {
            let def = brim_logging::botmsg::render(key, None, &[]);
            Out {
                content: def["content"].as_str().unwrap_or_default().into(),
                ..Default::default()
            }
        }
    }
}

/// Tries of one chain step that fails for a reason that passes by itself.
const TRIES: u64 = 3;

/// Whether waiting can fix a failure: Discord says "too many requests", has an error of its own or
/// does not answer in time, or Brim's database is busy. Anything else (no permission, a closed
/// target, a refusal) stays.
fn fixable(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<sqlx::Error>()
            .is_some_and(|s| matches!(s, sqlx::Error::PoolTimedOut | sqlx::Error::Io(_)))
            || c.downcast_ref::<twilight_http::Error>().is_some_and(|t| {
                matches!(t.kind(), twilight_http::error::ErrorType::RequestTimedOut)
                    || crate::http_err::status(t).is_some_and(|s| s == 429 || s >= 500)
            })
    })
}

/// One step of a chain: its answer and whether it went through.
async fn run_step(app: &App, i: &Interaction, step: &Value) -> Result<(Out, bool)> {
    let action = step["action"].as_str().unwrap_or_default();
    if let Some(kind) = action.strip_prefix("info:") {
        return Ok(match crate::infobtn::run(app, i, kind).await? {
            Ok(out) => (out, true),
            Err(key) => (refusal(app, i.guild_id, key).await, false),
        });
    }
    if action.starts_with("giveaway") {
        let (text, ok) = crate::giveaways::chain_step(app, i, action).await?;
        return Ok((
            Out {
                content: text,
                ..Default::default()
            },
            ok,
        ));
    }
    let a = &step["answer"];
    let said = Said {
        content: a["content"].as_str().unwrap_or_default().into(),
        embeds: a["embeds"].as_array().cloned().unwrap_or_default(),
    };
    if said.content.trim().is_empty() && said.embeds.is_empty() {
        return Ok((Out::default(), true));
    }
    Ok((answer_out(app, i, said).await, true))
}

/// The steps of a chain in order, joined into one private answer. A step that fails for a
/// passing reason is tried again (3 tries in all). The chain stops at a step that is refused or
/// cannot be fixed, and the member reads the lines of the steps that ran and why it stopped.
async fn run_chain(app: &App, i: &Interaction, steps: &[Value]) -> Out {
    let mut out = Out::default();
    let mut lines: Vec<String> = vec![];
    for (n, step) in steps.iter().enumerate() {
        let mut tried = 0;
        let r = loop {
            tried += 1;
            match run_step(app, i, step).await {
                Err(e) if tried < TRIES && fixable(&e) => {
                    tokio::time::sleep(std::time::Duration::from_secs(tried)).await
                }
                r => break r,
            }
        };
        let (o, ok) = match r {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("button chain step {}: {e:#}", n + 1);
                let step = (n + 1).to_string();
                // A chain only runs on a server message.
                if let Some(g) = i.guild_id {
                    let vars = [("step_number", step.as_str())];
                    lines.push(
                        crate::reply::say_line(app, g, "reply.menu.chain_stopped", &vars).await,
                    );
                }
                break;
            }
        };
        if !o.content.trim().is_empty() {
            lines.push(o.content);
        }
        out.embeds.extend(o.embeds);
        out.embeds.truncate(10);
        // Discord takes 6000 characters in all the embeds of a message.
        while out.embeds.iter().map(embed_len).sum::<usize>() > 6000 {
            out.embeds.pop();
        }
        if !o.rows.is_empty() {
            out.rows = o.rows;
        }
        if o.picture.is_some() {
            out.picture = o.picture;
        }
        if !ok {
            break;
        }
    }
    out.content = lines.join("\n");
    out
}

/// A typed answer with its variables filled in, as embeds Discord takes.
async fn answer_out(app: &App, i: &Interaction, a: Said) -> Out {
    // A failed lookup (a hidden category, no member list) leaves those variables as typed.
    let seen = format!("{}{}", a.content, Value::Array(a.embeds.clone()));
    let ctx = vars(app, i, &seen).await.unwrap_or_else(|e| {
        tracing::warn!("menu answer variables: {e:#}");
        Ctx::now()
    });
    // At most 10 embeds and 6000 characters together, as Discord takes them.
    let mut total = 0;
    let embeds: Vec<Embed> = a
        .embeds
        .iter()
        .filter_map(|e| embed(e, &ctx))
        .take(10)
        .take_while(|e| {
            total += embed_len(e);
            total <= 6000
        })
        .collect();
    let text = msgvars::fill(&a.content, &ctx);
    if text.trim().is_empty() && embeds.is_empty() {
        // Everything filled to nothing: say the button is not in use rather than fail.
        return refusal(app, i.guild_id, "reply.menu.button_unused").await;
    }
    Out {
        content: text,
        embeds,
        ..Default::default()
    }
}

/// Answers a pick in a Message Builder menu or a press of an answer button. Returns false for
/// other interactions.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    pressed(app, i, crate::automod::now_ms()).await
}

/// [`handle`] for a press at `now` (ms).
async fn pressed(app: &App, i: &Interaction, now: i64) -> Result<bool> {
    let Some(InteractionData::MessageComponent(c)) = &i.data else {
        return Ok(false);
    };
    let Some(rest) = c.custom_id.strip_prefix(PREFIX) else {
        return Ok(false);
    };
    let user = i.author_id().map_or(0, |u| u.get());
    // A button has no values; a menu names the option it was given.
    let parsed = parse(rest);
    let button = parsed.is_some_and(|p| p.3.is_some());
    let spot = parsed.and_then(|(id, send, row, button)| {
        let spot = match button {
            Some(b) if row < 5 && b < 5 => Spot::Button(row, b),
            None if row < 5 => {
                let o = c.values.first()?.parse().ok().filter(|o| *o < 25)?;
                Spot::Option(row, o)
            }
            _ => return None,
        };
        Some((id, send, spot))
    });
    let found = match (i.guild_id, spot) {
        (Some(g), Some((id, send, spot))) => {
            let cap = app.cfg(g.get()).await?.misc.answers_per_minute.max(1) as usize;
            if !allowed(g.get(), user, id, spot.slot(), now, cap) {
                Err("reply.menu.slow_down")
            } else {
                let posted = i.message.as_ref().map_or(0, |m| m.id.get() as i64);
                let b = body(app, g.get() as i64, id, send, posted).await?;
                Ok(b.and_then(|b| act(&b, spot)))
            }
        }
        _ => Ok(None),
    };
    // A short reply entry when the pick gets no answer of the builder's own.
    let (answer, refused) = match found {
        Err(key) => (None, Some(key)),
        Ok(None) if button => (None, Some("reply.menu.button_unused")),
        Ok(None) => (None, Some("reply.menu.unused")),
        Ok(Some(a)) => (Some(a), None),
    };
    // Discord waits 3 seconds for the first reply; reading members or the server can take longer,
    // so the private reply is announced first and filled in after.
    let client = app.http.interaction(app.me.cast());
    client
        .create_response(
            i.id,
            &i.token,
            &InteractionResponse {
                kind: InteractionResponseType::DeferredChannelMessageWithSource,
                data: Some(InteractionResponseData {
                    flags: Some(MessageFlags::EPHEMERAL),
                    ..Default::default()
                }),
            },
        )
        .await?;
    let out = match (refused, answer) {
        (Some(key), _) => refusal(app, i.guild_id, key).await,
        (None, Some(Act::Info(kind))) => match crate::infobtn::run(app, i, &kind).await {
            Ok(Ok(out)) => out,
            Ok(Err(key)) => refusal(app, i.guild_id, key).await,
            Err(e) => {
                tracing::warn!("info button {kind}: {e:#}");
                refusal(app, i.guild_id, "reply.menu.button_unused").await
            }
        },
        (None, Some(Act::Say(a))) => answer_out(app, i, a).await,
        (None, Some(Act::Chain(steps))) => run_chain(app, i, &steps).await,
        (None, Some(Act::Count(a))) => match (i.guild_id, spot) {
            (Some(g), Some((_, Some(send), place))) => {
                // Place of the button in the copy; a copy from before the Sent log has no row to count on.
                match toggle(app, g.get() as i64, send, place.slot(), user as i64).await {
                    Ok(true) => answer_out(app, i, a).await,
                    Ok(false) => refusal(app, i.guild_id, "reply.menu.count_off").await,
                    Err(e) => {
                        tracing::warn!("button count: {e:#}");
                        refusal(app, i.guild_id, "reply.menu.button_unused").await
                    }
                }
            }
            _ => answer_out(app, i, a).await,
        },
        (None, None) => refusal(app, i.guild_id, "reply.menu.button_unused").await,
    };
    let content: String = out.content.chars().take(2000).collect();
    let file = out.picture.as_ref().map(|p| {
        [Attachment::from_bytes(
            "protection.png".into(),
            p.to_vec(),
            1,
        )]
    });
    let no_pings = AllowedMentions::default();
    let mut done = client
        .update_response(&i.token)
        .content(Some(content.as_str()).filter(|c| !c.is_empty()))
        .embeds(Some(&out.embeds))
        .components(Some(&out.rows))
        // Names and mentions in an answer never notify anyone.
        .allowed_mentions(Some(&no_pings));
    if let Some(f) = &file {
        done = done.attachments(f);
    }
    done.await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reads_the_custom_id_shapes() {
        use super::parse;
        assert_eq!(parse("9:2"), Some((9, None, 2, None)));
        assert_eq!(parse("9:15:2"), Some((9, Some(15), 2, None)));
        assert_eq!(parse("9:15:2:b3"), Some((9, Some(15), 2, Some(3))));
        assert_eq!(parse("9:x:2"), None);
        assert_eq!(parse("9:1:2:3"), None);
        assert_eq!(parse("9:1:2:bx"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn answers_are_rate_limited() {
        use super::allowed;
        assert!(allowed(1, 2, 3, 0, 0, 30));
        assert!(
            !allowed(1, 2, 3, 0, 2_999, 30),
            "same member and menu within 3 s"
        );
        assert!(allowed(1, 2, 3, 1, 10, 30), "another menu row");
        assert!(allowed(1, 2, 3, 0, 3_000, 30));
        for u in 10..37 {
            assert!(allowed(1, u, 3, 0, 4_000, 30));
        }
        assert!(!allowed(1, 99, 3, 0, 4_001, 30), "30 a minute per server");
        assert!(
            allowed(5, 99, 3, 0, 4_001, 30),
            "other servers are not counted"
        );
        assert!(allowed(1, 99, 3, 0, 64_001, 30));
    }

    #[test]
    fn one_member_cannot_use_the_server_budget() {
        use super::{allowed, MEMBER_MINUTE};
        for slot in 0..MEMBER_MINUTE {
            assert!(allowed(7, 8, 9, slot, 10, 600), "place {slot}");
        }
        assert!(
            !allowed(7, 8, 9, 99, 11, 600),
            "the member's minute is used"
        );
        assert!(
            allowed(7, 6, 9, 99, 11, 600),
            "another member still gets an answer"
        );
        assert!(allowed(7, 8, 9, 99, 60_011, 600), "a minute later");
    }

    #[test]
    fn the_server_cap_is_a_setting() {
        use super::allowed;
        // 600 a minute for one server, each member once: all 600 pass, the 601st waits.
        for u in 0..600 {
            assert!(allowed(77, u, 4_242, 0, 1_000, 600), "answer {u}");
        }
        assert!(!allowed(77, 600, 4_242, 0, 1_001, 600));
        assert!(allowed(77, 600, 4_242, 0, 61_001, 600), "a minute later");
    }

    #[test]
    fn a_button_and_a_menu_row_do_not_share_the_member_limit() {
        use super::Spot;
        let slots: Vec<usize> = [
            Spot::Option(0, 0),
            Spot::Option(4, 9),
            Spot::Button(0, 0),
            Spot::Button(4, 4),
        ]
        .iter()
        .map(|s| s.slot())
        .collect();
        assert_eq!(slots, [0, 4, 5, 29]);
    }

    /// A press of component `custom` on message `msg` by member `user`, in server `guild`.
    fn press(
        guild: u64,
        user: u64,
        msg: u64,
        custom: &str,
        values: &[&str],
    ) -> twilight_model::application::interaction::Interaction {
        let u = json!({"id": user.to_string(), "username": "ann", "discriminator": "0", "avatar": null});
        serde_json::from_value(json!({
            "id": "5", "application_id": "1", "type": 3, "token": "tok", "version": 1,
            "guild_id": guild.to_string(), "channel_id": "1",
            "data": {"custom_id": custom, "component_type": if values.is_empty() { 2 } else { 3 }, "values": values},
            "member": {"user": u, "roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
                "deaf": false, "mute": false, "flags": 0, "permissions": "0"},
            "message": {"id": msg.to_string(), "channel_id": "1", "content": "",
                "author": {"id": "1", "username": "bot", "discriminator": "0", "avatar": null},
                "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
                "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
                "embeds": [], "components": [], "pinned": false, "type": 0},
            "entitlements": [], "authorizing_integration_owners": {}, "attachment_size_limit": 8388608
        }))
        .unwrap()
    }

    /// One saved message with an answer button, a rules button and a menu, and its one copy.
    async fn copy(t: &crate::test_support::T, cap: u32) -> (i64, i64) {
        t.server_config(0, t.owner(), json!({"misc": {"answers_per_minute": cap}}))
            .await;
        let body = json!({"components": [
            {"type": 1, "components": [
                {"type": 2, "style": 1, "label": "Hi", "action": "answer",
                 "answer": {"content": "Hello {member.username}", "embeds": [{"title": "Welcome {member.username}"}]}},
                {"type": 2, "style": 3, "label": "Rules", "action": "rules"}]},
            {"type": 1, "components": [{"type": 3, "options": [{"label": "a", "answer": "From the menu"}]}]}
        ]});
        let e: i64 = sqlx::query_scalar("INSERT INTO embeds (guild_id, name, message, updated_by) VALUES ($1, 'Hi', '{}', 1) RETURNING id")
            .bind(t.base as i64).fetch_one(&t.app.pool).await.unwrap();
        let send: i64 = sqlx::query_scalar(
            "INSERT INTO message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail)
             VALUES ($1, $2, 1, $3, $4, 1, '') RETURNING id")
            .bind(e).bind(t.base as i64).bind(t.base as i64 + 50).bind(body)
            .fetch_one(&t.app.pool).await.unwrap();
        (e, send)
    }

    #[tokio::test]
    async fn an_answer_button_answers_only_on_a_copy_brim_sent() {
        let Some(t) = crate::test_support::T::new(630).await else {
            return;
        };
        let (e, send) = copy(&t, 600).await;
        let (g, post) = (t.g(0).get(), t.base + 50);
        let id = format!("mb:{e}:{send}:0:b0");
        super::handle(&t.app, &press(g, 1, post, &id, &[]))
            .await
            .unwrap();
        assert_eq!(t.calls("Hello ann"), 1, "text with the presser's name");
        assert_eq!(t.calls("Welcome ann"), 1, "and the embed");
        // The same member again at once, and a button that is not an answer, a copy that was not
        // sent, and a button that is not there.
        super::handle(&t.app, &press(g, 1, post, &id, &[]))
            .await
            .unwrap();
        assert_eq!(t.calls("Slow down"), 1);
        for custom in [
            format!("mb:{e}:{send}:0:b1"),
            format!("mb:{e}:{send}:0:b7"),
            format!("mb:{e}:{}:0:b0", send + 1000),
        ] {
            super::handle(&t.app, &press(g, 2, post, &custom, &[]))
                .await
                .unwrap();
        }
        assert_eq!(t.calls("This button is no longer in use"), 3);
        // Another server never reads this server's copy.
        t.server_config(1, t.owner(), json!({})).await;
        super::handle(&t.app, &press(t.g(1).get(), 3, post, &id, &[]))
            .await
            .unwrap();
        assert_eq!(t.calls("This button is no longer in use"), 4);
        // A menu on the same copy still answers.
        super::handle(
            &t.app,
            &press(g, 4, post, &format!("mb:{e}:{send}:1"), &["0"]),
        )
        .await
        .unwrap();
        assert_eq!(t.calls("From the menu"), 1);
        t.exec("DELETE FROM embeds WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// 10,000 members press one button inside a minute: the server's limit lets 600 through, the
    /// rest get the short line, and nothing is written to the database.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn ten_thousand_presses_in_a_minute_stay_inside_the_limit() {
        let Some(t) = crate::test_support::T::new(631).await else {
            return;
        };
        let (e, send) = copy(&t, 600).await;
        let (g, post) = (t.g(0).get(), t.base + 50);
        let id = format!("mb:{e}:{send}:0:b0");
        let before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM message_sends WHERE guild_id = $1")
                .bind(t.base as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        t.open_connections().await;
        // The presses say when they were made, so the minute is one on any machine.
        let start = crate::automod::now_ms() - 60_000;
        let calls = t.calls("");
        let app = t.app.clone();
        let mut work = tokio::task::JoinSet::new();
        for chunk in 0..100u64 {
            let (app, id) = (app.clone(), id.clone());
            work.spawn(async move {
                for u in 0..100u64 {
                    let n = chunk * 100 + u;
                    let at = start + n as i64 * 6;
                    super::pressed(&app, &press(g, 1_000 + n, post, &id, &[]), at)
                        .await
                        .unwrap();
                }
            });
        }
        while let Some(done) = work.join_next().await {
            done.unwrap();
        }
        assert_eq!(t.calls("") - calls, 20_000, "two calls for each press");
        assert_eq!(t.calls("Hello ann"), 600);
        assert_eq!(t.calls("Slow down"), 9_400);
        let after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM message_sends WHERE guild_id = $1")
                .bind(t.base as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(before, after, "a press writes nothing");
        t.exec("DELETE FROM embeds WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// A chain gives the lines of its steps in one private answer, and a step that is refused stops it.
    #[tokio::test]
    async fn a_chain_joins_its_steps_and_stops_at_a_refusal() {
        let Some(t) = crate::test_support::T::new(632).await else {
            return;
        };
        let (e, _) = copy(&t, 600).await;
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "Go", "action": "chain", "actions": [
                {"action": "answer", "answer": {"content": "Step one for {member.username}"}},
                {"action": "answer", "answer": {"content": "Step two"}}]},
            {"type": 2, "style": 1, "label": "Stop", "action": "chain", "actions": [
                {"action": "answer", "answer": {"content": "Before the stop"}},
                {"action": "giveaway:987654321"},
                {"action": "answer", "answer": {"content": "Never shown"}}]}]}]});
        let send: i64 = sqlx::query_scalar(
            "INSERT INTO message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail)
             VALUES ($1, $2, 1, $3, $4, 1, '') RETURNING id")
            .bind(e).bind(t.base as i64).bind(t.base as i64 + 51).bind(body)
            .fetch_one(&t.app.pool).await.unwrap();
        let (g, post) = (t.g(0).get(), t.base + 51);
        super::handle(
            &t.app,
            &press(g, 1, post, &format!("mb:{e}:{send}:0:b0"), &[]),
        )
        .await
        .unwrap();
        assert_eq!(t.calls("Step one for ann"), 1);
        assert_eq!(t.calls("Step two"), 1, "one reply holds both lines");
        super::handle(
            &t.app,
            &press(g, 2, post, &format!("mb:{e}:{send}:0:b1"), &[]),
        )
        .await
        .unwrap();
        assert_eq!(t.calls("Before the stop"), 1);
        assert_eq!(
            t.calls("Never shown"),
            0,
            "the chain stopped at the giveaway"
        );
        t.exec("DELETE FROM embeds WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// A counting button counts one press for each member; a second press takes it back. 10,000
    /// members press: every press is one small write and no call to Discord.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_counting_button_counts_each_member_once() {
        let Some(t) = crate::test_support::T::new(633).await else {
            return;
        };
        let (e, _) = copy(&t, 600).await;
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "In", "action": "answer", "count": true, "answer": {"content": "Counted"}}]}]});
        let send: i64 = sqlx::query_scalar(
            "INSERT INTO message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail)
             VALUES ($1, $2, 1, $3, $4, 1, '') RETURNING id")
            .bind(e).bind(t.base as i64).bind(t.base as i64 + 52).bind(body)
            .fetch_one(&t.app.pool).await.unwrap();
        let (g, post) = (t.g(0).get(), t.base + 52);
        let id = format!("mb:{e}:{send}:0:b0");
        let n = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM button_presses WHERE send_id = $1")
                .bind(send)
                .fetch_one(&t.app.pool)
                .await
                .unwrap()
        };
        super::handle(&t.app, &press(g, 1, post, &id, &[]))
            .await
            .unwrap();
        assert_eq!((t.calls("Counted"), n().await), (1, 1));
        // The same member after the 3 seconds: the press is taken back.
        assert!(!super::toggle(&t.app, t.base as i64, send, 5, 1)
            .await
            .unwrap());
        assert_eq!(n().await, 0);
        t.open_connections().await;
        let calls = t.calls("");
        let mut work = tokio::task::JoinSet::new();
        for chunk in 0..100i64 {
            let (app, base) = (t.app.clone(), t.base as i64);
            work.spawn(async move {
                for u in 0..100i64 {
                    assert!(super::toggle(&app, base, send, 5, 10_000 + chunk * 100 + u)
                        .await
                        .unwrap());
                }
            });
        }
        while let Some(done) = work.join_next().await {
            done.unwrap();
        }
        assert_eq!(t.calls(""), calls, "a count calls Discord");
        assert_eq!(n().await, 10_000);
        t.exec("DELETE FROM embeds WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[test]
    fn only_passing_failures_are_tried_again() {
        use super::fixable;
        assert!(fixable(&anyhow::Error::new(sqlx::Error::PoolTimedOut)));
        assert!(!fixable(&anyhow::anyhow!("no permission")));
        assert!(!fixable(&anyhow::Error::new(sqlx::Error::RowNotFound)));
    }

    #[test]
    fn reads_the_answer_of_a_button_and_of_a_menu_option() {
        use super::{said, Spot};
        let b = json!({"components": [
            {"type": 1, "components": [
                {"type": 2, "action": "answer", "answer": {"content": "hi", "embeds": [{"title": "t"}]}},
                {"type": 2, "action": "rules"},
                {"type": 2, "action": "answer", "answer": {"content": " "}}
            ]},
            {"type": 1, "components": [{"type": 3, "options": [{"label": "a", "answer": "menu"}]}]}
        ]});
        let a = said(&b, Spot::Button(0, 0)).unwrap();
        assert_eq!((a.content.as_str(), a.embeds.len()), ("hi", 1));
        assert!(
            said(&b, Spot::Button(0, 1)).is_none(),
            "not an answer button"
        );
        assert!(said(&b, Spot::Button(0, 2)).is_none(), "says nothing");
        assert!(said(&b, Spot::Button(0, 3)).is_none(), "no such button");
        assert_eq!(said(&b, Spot::Option(1, 0)).unwrap().content, "menu");
        assert!(said(&b, Spot::Option(1, 1)).is_none());
    }

    #[test]
    fn an_answer_embed_is_filled_and_loses_unsafe_links() {
        use super::embed;
        let mut ctx = brim_core::msgvars::Ctx::now();
        ctx.text.insert("member.username", "Ann".into());
        let e = embed(
            &json!({"title": "Hi {member.username}", "color": 255, "timestamp": "now",
                    "image": {"url": "javascript:x"}, "footer": {"text": "f", "icon_url": "https://a.b/c.png"},
                    "fields": [{"name": "n", "value": "v"}]}),
            &ctx,
        )
        .unwrap();
        assert_eq!(e.title.as_deref(), Some("Hi Ann"));
        assert!(e.image.is_none() && e.timestamp.is_none());
        assert_eq!(
            e.footer.unwrap().icon_url.as_deref(),
            Some("https://a.b/c.png")
        );
        assert_eq!(e.fields.len(), 1);
    }
}
