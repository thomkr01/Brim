//! Raw Discord REST calls twilight-http 0.17 has no methods for: invite pausing and native AutoMod rules.
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use twilight_http_ratelimiting::{
    pace::{self, Answer},
    Endpoint, Method, RateLimiter,
};

const API: &str = "https://discord.com/api/v10";
/// Name of the keyword rule the bot keeps in step with the word lists.
pub const KEYWORD_RULE: &str = "Brim keywords";
/// The rule's name before the bot was renamed: still found, and renamed on its next sync.
const OLD_KEYWORD_RULE: &str = "TommyBot keywords";

/// True for the bot's keyword rule, under its current or its old name.
pub fn is_keyword_rule(name: &str) -> bool {
    name == KEYWORD_RULE || name == OLD_KEYWORD_RULE
}
/// Discord caps one keyword rule at 1000 keywords of at most 60 chars.
const MAX_KEYWORDS: usize = 1000;
const MAX_KEYWORD_LEN: usize = 60;
/// Discord allows 10 regex patterns of up to 260 characters per keyword rule.
const MAX_REGEX: usize = 10;
const MAX_REGEX_LEN: usize = 260;
/// Discord pauses invites for at most 24 hours.
pub const MAX_INVITE_PAUSE_MS: i64 = 24 * 3_600_000;

const MAX_RETRIES: u32 = 4;
/// A longer wait than this is not waited in place, as a person or a lock can stand behind the call:
/// the call ends with [`Limited`], and a job runs again when Discord takes it.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// Discord takes the call only after this time. A try before it would only make the wait longer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limited(pub Duration);

/// Discord answered with this status (not 2xx) and body.
#[derive(Debug)]
pub struct Refused(pub u16, pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "discord {}: {}", self.0, self.1)
    }
}

impl std::error::Error for Refused {}

impl std::fmt::Display for Limited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secs = self.0.as_secs_f64().ceil() as u64;
        let (n, unit) = match secs {
            0..=90 => (secs.max(1), "second"),
            91..=5400 => (secs.div_ceil(60), "minute"),
            _ => (secs.div_ceil(3600), "hour"),
        };
        let s = if n == 1 { "" } else { "s" };
        write!(
            f,
            "Discord asks Brim to wait {n} {unit}{s}. Try again then."
        )
    }
}

impl std::error::Error for Limited {}

/// Largest server icon a revert downloads.
pub const ICON_MAX: usize = 10 * 1024 * 1024;

/// A server icon from Discord's CDN as the `data:` URI that sets it again. Sends no token; the
/// caller's client must have a timeout. Used by the bot and the dashboard revert.
pub async fn icon_data_uri(http: &reqwest::Client, guild: u64, hash: &str) -> Result<String> {
    picture_data_uri(http, "icons", guild, hash).await
}

/// A picture of the CDN (`brim_antinuke::cdn_url`) as a `data:` URI.
pub async fn picture_data_uri(
    http: &reqwest::Client,
    kind: &str,
    id: u64,
    hash: &str,
) -> Result<String> {
    let Some(url) = brim_antinuke::cdn_url(kind, id, hash) else {
        bail!("not a Discord picture hash: {hash:?}");
    };
    let res = http.get(&url).send().await?;
    // A redirect must not take the download off the CDN.
    if res.url().host_str() != Some("cdn.discordapp.com") {
        bail!("the icon download left the Discord CDN");
    }
    image_data_uri(res).await
}

/// Icon copies kept per server besides the ones a backup or an anti-nuke revert row names (so an
/// attacker's many changes cannot push out the icon from before the attack).
const ICONS_KEPT: i64 = 3;

/// Saves Brim's copy of a server's current icon, because Discord's CDN deletes an icon as soon
/// as it changes (live test 11-15). Downloads only a hash that is not stored yet.
pub async fn save_icon(
    db: &sqlx::PgPool,
    http: &reqwest::Client,
    guild: u64,
    hash: &str,
) -> Result<()> {
    let g = guild as i64;
    let had =
        sqlx::query("UPDATE guild_icons SET saved_at = now() WHERE guild_id = $1 AND hash = $2")
            .bind(g)
            .bind(hash)
            .execute(db)
            .await?
            .rows_affected()
            > 0;
    if !had {
        let uri = icon_data_uri(http, guild, hash).await?;
        sqlx::query(
            "INSERT INTO guild_icons (guild_id, hash, data_uri) VALUES ($1, $2, $3)
             ON CONFLICT (guild_id, hash) DO UPDATE SET saved_at = now()",
        )
        .bind(g)
        .bind(hash)
        .bind(uri)
        .execute(db)
        .await?;
    }
    sqlx::query(
        "DELETE FROM guild_icons i WHERE guild_id = $1
           AND hash NOT IN (SELECT hash FROM guild_icons WHERE guild_id = $1 ORDER BY saved_at DESC LIMIT $2)
           AND NOT EXISTS (SELECT 1 FROM backups b WHERE b.guild_id = $1 AND b.image->'settings'->>'icon' = i.hash)
           AND NOT EXISTS (SELECT 1 FROM action_log a WHERE a.guild_id = $1 AND a.inverse->>'op' = 'guild_icon' AND a.inverse->>'hash' = i.hash)",
    )
    .bind(g)
    .bind(ICONS_KEPT)
    .execute(db)
    .await?;
    Ok(())
}

/// A server icon as the `data:` URI that sets it again: Brim's copy, else the CDN (which still
/// has it only while it is the live icon).
pub async fn stored_icon(
    db: &sqlx::PgPool,
    http: &reqwest::Client,
    guild: u64,
    hash: &str,
) -> Result<String> {
    let copy: Option<String> =
        sqlx::query_scalar("SELECT data_uri FROM guild_icons WHERE guild_id = $1 AND hash = $2")
            .bind(guild as i64)
            .bind(hash)
            .fetch_optional(db)
            .await?;
    match copy {
        Some(uri) => Ok(uri),
        None => icon_data_uri(http, guild, hash).await,
    }
}

/// The body as a `data:` URI: an `image/*` type only, at most [`ICON_MAX`] bytes.
async fn image_data_uri(res: reqwest::Response) -> Result<String> {
    media_data_uri(res, "image", ICON_MAX, "the icon").await
}

/// What the server owns besides its layout, on Discord's CDN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Emoji { animated: bool },
    Sticker { gif: bool },
    Sound,
}

impl Item {
    /// The CDN address of item `id`.
    pub fn url(self, id: u64) -> String {
        match self {
            Item::Emoji { animated } => format!(
                "https://cdn.discordapp.com/emojis/{id}.{}",
                if animated { "gif" } else { "png" }
            ),
            // Discord serves GIF stickers only from its media host.
            Item::Sticker { gif: true } => {
                format!("https://media.discordapp.net/stickers/{id}.gif")
            }
            Item::Sticker { gif: false } => format!("https://cdn.discordapp.com/stickers/{id}.png"),
            Item::Sound => format!("https://cdn.discordapp.com/soundboard-sounds/{id}"),
        }
    }
}

/// An emoji, sticker or soundboard sound of the CDN as a `data:` URI, within Discord's own size
/// for it. Sends no token.
pub async fn item_data_uri(http: &reqwest::Client, item: Item, id: u64) -> Result<String> {
    let res = http.get(item.url(id)).send().await?;
    if !matches!(
        res.url().host_str(),
        Some("cdn.discordapp.com" | "media.discordapp.net")
    ) {
        bail!("the download left the Discord CDN");
    }
    let (top, max) = match item {
        Item::Emoji { .. } => ("image", 256 * 1024),
        Item::Sticker { .. } => ("image", 512 * 1024),
        Item::Sound => ("audio", 512 * 1024),
    };
    media_data_uri(res, top, max, "the file").await
}

/// A download of type `top` (image or audio) of at most `max` bytes as a `data:` URI.
async fn media_data_uri(
    res: reqwest::Response,
    top: &str,
    max: usize,
    what: &str,
) -> Result<String> {
    use base64::Engine as _;
    let mut res = res.error_for_status()?;
    let kind = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    // Only token characters, so the type cannot reshape the data URI.
    let sub = kind
        .strip_prefix(top)
        .and_then(|k| k.strip_prefix('/'))
        .unwrap_or("");
    if sub.is_empty()
        || !sub
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    {
        let noun = if top == "image" { "an image" } else { top };
        bail!("{what} download is not {noun} ({kind:?})");
    }
    let big = || {
        let mb = max / (1024 * 1024);
        if mb > 0 {
            format!("{what} is larger than {mb} MB")
        } else {
            format!("{what} is larger than {} KB", max / 1024)
        }
    };
    if res.content_length().is_some_and(|n| n > max as u64) {
        bail!(big());
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if body.len() + chunk.len() > max {
            bail!(big());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(format!(
        "data:{kind};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(body)
    ))
}

/// The rate limit bucket of a request to [`API`]; none for any other URL.
fn endpoint(req: &reqwest::RequestBuilder) -> Option<Endpoint> {
    let r = req.try_clone()?.build().ok()?;
    let path = r.url().path().strip_prefix("/api/v10/")?.to_string();
    let method = match *r.method() {
        reqwest::Method::GET => Method::Get,
        reqwest::Method::POST => Method::Post,
        reqwest::Method::PUT => Method::Put,
        reqwest::Method::PATCH => Method::Patch,
        reqwest::Method::DELETE => Method::Delete,
        _ => return None,
    };
    Some(Endpoint { method, path })
}

/// What an answer says about Discord's limits, as the twilight client reads it.
pub fn limits(r: &reqwest::Response) -> Answer {
    Answer::read(r.status().as_u16(), |name| {
        r.headers().get(name)?.to_str().ok()
    })
}

/// `retry_after` seconds from a 429 body. A block page has none: then the header's time.
fn retry_after(body: &str, header: Option<Duration>) -> Duration {
    let secs = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["retry_after"].as_f64());
    match secs {
        Some(secs) => Duration::from_secs_f64(secs.clamp(0.0, 7.0 * 86_400.0)),
        None => header.unwrap_or(Duration::from_secs(1)),
    }
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    token: String,
    /// The API's address: Discord's, or a local stand-in in tests.
    base: String,
    /// The bot's one rate limiter: Discord counts every client of the token together.
    limiter: Option<RateLimiter>,
}

impl Api {
    pub fn new(token: &str) -> Self {
        Self {
            // A hung request would otherwise hold its caller (a lockdown, a rule sync) forever.
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                // Discord asks for this form; Cloudflare can refuse requests without one.
                .user_agent(concat!(
                    "DiscordBot (https://github.com/thomkr01/Brim, ",
                    env!("CARGO_PKG_VERSION"),
                    ")"
                ))
                .build()
                .unwrap_or_default(),
            token: token.into(),
            base: API.into(),
            limiter: None,
        }
    }

    /// Waits on `limiter` (the one the twilight clients use) before each request.
    pub fn with_limiter(mut self, limiter: RateLimiter) -> Self {
        self.limiter = Some(limiter);
        self
    }

    /// Sends every call to `base` (ending in `/api/v10`) instead of Discord: for tests.
    pub fn with_base(mut self, base: &str) -> Self {
        self.base = base.into();
        self
    }

    /// The client with the timeout and User-Agent, for downloads that need no token.
    pub fn client(&self) -> &reqwest::Client {
        &self.http
    }

    async fn send(&self, req: reqwest::RequestBuilder, body: Option<Value>) -> Result<Value> {
        self.send_tries(req, body, MAX_RETRIES).await
    }

    /// `send` with at most `tries` attempts; the last 429 fails at once instead of waiting.
    async fn send_tries(
        &self,
        req: reqwest::RequestBuilder,
        body: Option<Value>,
        tries: u32,
    ) -> Result<Value> {
        let (status, text) = self.exchange(req, body, tries).await?;
        if !(200..300).contains(&status) {
            return Err(Refused(status, text).into());
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// One request with the token, through the shared rate limiter: Discord's status and body.
    /// On 429 it waits what Discord says and tries again, at most `tries` attempts and [`MAX_WAIT`]
    /// at a time; then it ends with [`Limited`].
    async fn exchange(
        &self,
        req: reqwest::RequestBuilder,
        body: Option<Value>,
        tries: u32,
    ) -> Result<(u16, String)> {
        let req = req.header("Authorization", format!("Bot {}", self.token));
        let req = if let Some(b) = body {
            req.json(&b)
        } else {
            req
        };
        let endpoint = endpoint(&req);
        let once = req.try_clone().and_then(|r| r.build().ok()).and_then(|r| {
            let path = r.url().path().rsplit_once("/v10")?.1;
            let post = *r.method() == reqwest::Method::POST;
            pace::with_nonce(post, path, r.body()?.as_bytes()?)
        });
        let req = match once {
            Some(body) => req.body(body),
            None => req,
        };
        for n in 1..=tries {
            let permit = match (&self.limiter, &endpoint) {
                (Some(l), Some(e)) => {
                    let permit = l.acquire_within(e.clone(), Some(MAX_WAIT));
                    Some(permit.await.map_err(Limited)?)
                }
                _ => None,
            };
            let res = req
                .try_clone()
                .expect("json body is cloneable")
                .send()
                .await;
            // Without the URL: a webhook path holds its token, and errors reach the logs.
            let res = res.map_err(reqwest::Error::without_url)?;
            let limits = limits(&res);
            let asked = limits.wait();
            if let Some(p) = permit {
                p.answered(limits);
            }
            let status = res.status();
            let text = res.text().await.map_err(reqwest::Error::without_url)?;
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let wait = retry_after(&text, asked);
                if n >= tries || wait > MAX_WAIT {
                    return Err(Limited(wait).into());
                }
                tokio::time::sleep(wait).await;
                continue;
            }
            return Ok((status.as_u16(), text));
        }
        bail!("discord rate limit: still limited after {tries} tries")
    }

    /// Any API call by its path (`/channels/1/messages`), for callers that read the status
    /// themselves: Discord's status and its JSON answer (Null when empty).
    pub async fn raw(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value)> {
        let req = self.http.request(method, format!("{}{path}", self.base));
        let (status, text) = self.exchange(req, body, MAX_RETRIES).await?;
        Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    /// Pause invites and DMs between members until `until_ms` (unix ms, clamped to 24h from
    /// `now_ms`), or lift both pauses with `None`.
    pub async fn pause_invites(&self, guild: u64, until: Option<(i64, i64)>) -> Result<()> {
        let body = invites_body(until);
        self.send(
            self.http
                .put(format!("{}/guilds/{guild}/incident-actions", self.base)),
            Some(body),
        )
        .await?;
        Ok(())
    }

    /// The guild's invite and DM pause ends (unix ms), each None when off. One try: a lock
    /// waits on it.
    pub async fn pauses(&self, guild: u64) -> Result<Pauses> {
        let v = self
            .send_tries(
                self.http.get(format!("{}/guilds/{guild}", self.base)),
                None,
                1,
            )
            .await?;
        Ok(pauses_of(&v["incidents_data"]))
    }

    /// Sets the invite and DM pauses to `p` (from [`Self::pauses`]); an end already past lifts
    /// that pause.
    pub async fn set_pauses(&self, guild: u64, now_ms: i64, p: Pauses) -> Result<()> {
        self.send(
            self.http
                .put(format!("{}/guilds/{guild}/incident-actions", self.base)),
            Some(pauses_body(now_ms, p)),
        )
        .await?;
        Ok(())
    }

    /// The raw `public_flags` of a user, with the bits twilight drops (see [`crate::join::SPAMMER_FLAG`]).
    /// One try, no wait on a 429: the verify button has to answer within 3 seconds.
    pub async fn public_flags(&self, user: u64) -> Result<u64> {
        let v = self
            .send_tries(
                self.http.get(format!("{}/users/{user}", self.base)),
                None,
                1,
            )
            .await?;
        Ok(v["public_flags"].as_u64().unwrap_or(0))
    }

    /// Create or update our keyword rule so it blocks exactly `words`. An empty list disables it.
    /// A rule that is right already is only read.
    /// The bot owns the whole rule (owner decision): `exempt_roles` are the roles whose permits are
    /// exempt from the word filter, no channel is exempt, and the full trigger is sent.
    /// The rule as Discord returns it, or `None` when there was nothing to write.
    pub async fn sync_keyword_rule(
        &self,
        guild: u64,
        words: &[String],
        regex: &[String],
        exempt_roles: &[String],
    ) -> Result<Option<Value>> {
        let url = format!("{}/guilds/{guild}/auto-moderation/rules", self.base);
        let rules = self.send(self.http.get(&url), None).await?;
        let ours = rules
            .as_array()
            .context("Discord sent no rule list")?
            .iter()
            .find(|r| r["name"].as_str().is_some_and(is_keyword_rule));
        let body = keyword_rule_body(words, regex, exempt_roles);
        let rule = match ours {
            Some(r) if rule_matches(words, regex, exempt_roles, r) => r.clone(),
            Some(r) => {
                let id = r["id"].as_str().context("a Discord rule has no id")?;
                self.send(self.http.patch(format!("{url}/{id}")), Some(body))
                    .await?
            }
            None if words.is_empty() && regex.is_empty() => return Ok(None),
            None => self.send(self.http.post(&url), Some(body)).await?,
        };
        Ok(Some(rule))
    }

    pub async fn delete_rule(&self, guild: u64, rule: &str) -> Result<()> {
        self.send(
            self.http.delete(format!(
                "{}/guilds/{guild}/auto-moderation/rules/{rule}",
                self.base
            )),
            None,
        )
        .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BotAction {
    Report,
    Warn,
    Timeout,
    Kick,
    Ban,
    Lock,
}

/// "Mention Scope" for a mention rule: the bot only runs the rule's actions once a member
/// (`user`) or the whole server (`server`) hit the rule `triggers` times within `duration_s`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct MentionScope {
    pub scope: String,
    pub triggers: u32,
    pub duration_s: u32,
}

impl Default for MentionScope {
    fn default() -> Self {
        Self {
            scope: "user".into(),
            triggers: 1,
            duration_s: 5,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DiscordAutomodCfg {
    /// An action this version does not know is skipped, not its rule or the section.
    #[serde(deserialize_with = "brim_logging::lenient::map_of_lists")]
    pub actions: std::collections::HashMap<String, Vec<BotAction>>,
    /// Rule id -> its mention scope.
    #[serde(deserialize_with = "brim_logging::lenient::map")]
    pub scopes: std::collections::HashMap<String, MentionScope>,
    /// Rule id -> lock submode of its Lock action ("channel", "server", "kick", "ban", "invites");
    /// missing means the server-wide lockdown kind.
    #[serde(deserialize_with = "brim_logging::lenient::map")]
    pub locks: std::collections::HashMap<String, String>,
}

/// Records a rule hit at `now` (seconds) and says whether the scope's trigger count is reached;
/// the hits are cleared when it is.
pub fn scope_tripped(hits: &mut Vec<i64>, now: i64, s: &MentionScope) -> bool {
    hits.retain(|t| now - t < i64::from(s.duration_s));
    hits.push(now);
    let tripped = hits.len() >= s.triggers.max(1) as usize;
    if tripped {
        hits.clear();
    }
    tripped
}

#[derive(Debug, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct RuleSpec {
    pub name: String,
    pub enabled: bool,
    pub trigger: String,
    pub keywords: Vec<String>,
    pub allow: Vec<String>,
    /// Regex patterns of a keyword rule, set in Discord. No page shows them: a save sends them back.
    pub regex: Vec<String>,
    /// 1 profanity, 2 sexual content, 3 slurs.
    pub presets: Vec<u8>,
    pub mention_limit: u32,
    /// Mention rules: "discord" (Discord's mention raid detection), "user" or "server" (bot-side
    /// scope), anything else a plain per-message limit.
    pub scope: String,
    pub scope_triggers: u32,
    pub scope_duration_s: u32,
    /// Discord's mention raid detection is on while `scope` shows a Brim scope.
    pub raid_protection: bool,
    pub block_message: bool,
    pub custom_message: String,
    pub alert_channel: String,
    pub timeout_s: u32,
    pub exempt_roles: Vec<String>,
    pub exempt_channels: Vec<String>,
    pub bot_actions: Vec<BotAction>,
    /// Submode of the Lock bot action, see `DiscordAutomodCfg::locks`.
    pub lock: String,
}

impl RuleSpec {
    pub fn from_discord(v: &Value) -> Self {
        let strs = |x: &Value| -> Vec<String> {
            x.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let meta = &v["trigger_metadata"];
        let mut r = Self {
            name: v["name"].as_str().unwrap_or_default().into(),
            enabled: v["enabled"].as_bool().unwrap_or(false),
            trigger: match v["trigger_type"].as_u64() {
                Some(1) => "keyword",
                Some(3) => "spam",
                Some(4) => "preset",
                Some(5) => "mention",
                _ => "other",
            }
            .into(),
            keywords: strs(&meta["keyword_filter"]),
            allow: strs(&meta["allow_list"]),
            regex: strs(&meta["regex_patterns"]),
            presets: meta["presets"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|n| n.as_u64().map(|n| n as u8))
                        .collect()
                })
                .unwrap_or_default(),
            mention_limit: meta["mention_total_limit"].as_u64().unwrap_or(0) as u32,
            scope: if meta["mention_raid_protection_enabled"].as_bool() == Some(true) {
                "discord".into()
            } else {
                String::new()
            },
            exempt_roles: strs(&v["exempt_roles"]),
            exempt_channels: strs(&v["exempt_channels"]),
            ..Default::default()
        };
        for a in v["actions"].as_array().into_iter().flatten() {
            let m = &a["metadata"];
            match a["type"].as_u64() {
                Some(1) => {
                    r.block_message = true;
                    r.custom_message = m["custom_message"].as_str().unwrap_or_default().into();
                }
                Some(2) => r.alert_channel = m["channel_id"].as_str().unwrap_or_default().into(),
                Some(3) => r.timeout_s = m["duration_seconds"].as_u64().unwrap_or(0) as u32,
                _ => {}
            }
        }
        r
    }
}

/// Discord limits: custom block message 150 chars, timeout 4 weeks, mention limit 50 (min 1).
pub fn rule_body(r: &RuleSpec) -> Result<Value> {
    let (trigger_type, meta) = match r.trigger.as_str() {
        "keyword" => (
            1,
            json!({ "keyword_filter": r.keywords.iter().filter(|w| !w.is_empty() && w.chars().count() <= MAX_KEYWORD_LEN).take(MAX_KEYWORDS).collect::<Vec<_>>(),
                    "regex_patterns": r.regex,
                    "allow_list": r.allow.iter().take(100).collect::<Vec<_>>() }),
        ),
        "spam" => (3, json!({})),
        "preset" => (
            4,
            json!({ "presets": r.presets, "allow_list": r.allow.iter().take(1000).collect::<Vec<_>>() }),
        ),
        "mention" => (
            5,
            json!({ "mention_total_limit": r.mention_limit.clamp(1, 50),
                    "mention_raid_protection_enabled": r.scope == "discord"
                        || r.raid_protection && matches!(r.scope.as_str(), "user" | "server") }),
        ),
        other => bail!("unknown trigger {other:?}"),
    };
    if r.name.trim().is_empty() {
        bail!("rule needs a name");
    }
    let mut actions = vec![];
    if r.block_message {
        let msg: String = r.custom_message.chars().take(150).collect();
        actions.push(json!({ "type": 1, "metadata": { "custom_message": msg } }));
    }
    if !r.alert_channel.is_empty() {
        actions.push(json!({ "type": 2, "metadata": { "channel_id": r.alert_channel } }));
    }
    // Discord rejects timeouts on the spam and preset triggers.
    if r.timeout_s > 0 && matches!(trigger_type, 1 | 5) {
        actions.push(
            json!({ "type": 3, "metadata": { "duration_seconds": r.timeout_s.min(2_419_200) } }),
        );
    }
    if actions.is_empty() {
        bail!("rule needs at least one action");
    }
    if !r.bot_actions.is_empty() && !r.block_message {
        bail!("bot actions need the block message action");
    }
    Ok(json!({
        "name": r.name,
        "event_type": 1,
        "trigger_type": trigger_type,
        "trigger_metadata": meta,
        "actions": actions,
        "enabled": r.enabled,
        "exempt_roles": r.exempt_roles.iter().take(20).collect::<Vec<_>>(),
        "exempt_channels": r.exempt_channels.iter().take(50).collect::<Vec<_>>(),
    }))
}

/// `until` is `(now_ms, until_ms)`.
fn invites_body(until: Option<(i64, i64)>) -> Value {
    let until = until.map(|(now, until)| {
        let ms = until.min(now + MAX_INVITE_PAUSE_MS);
        chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339())
    });
    let until = until.flatten();
    json!({ "invites_disabled_until": until, "dms_disabled_until": until })
}

/// (invite pause end, DM pause end) in unix ms; None when that pause is off.
pub type Pauses = (Option<i64>, Option<i64>);

fn pauses_of(v: &Value) -> Pauses {
    let end = |k: &str| {
        let d = chrono::DateTime::parse_from_rfc3339(v[k].as_str()?).ok()?;
        Some(d.timestamp_millis())
    };
    (end("invites_disabled_until"), end("dms_disabled_until"))
}

fn pauses_body(now_ms: i64, (invites, dms): Pauses) -> Value {
    let at = |end: Option<i64>| {
        let d = chrono::DateTime::from_timestamp_millis(end.filter(|&e| e > now_ms)?)?;
        Some(d.to_rfc3339())
    };
    json!({ "invites_disabled_until": at(invites), "dms_disabled_until": at(dms) })
}

/// Which entries of `list` our keyword rule sends to Discord: non-empty, within `len` chars, the first `max`.
fn fits(list: &[String], len: usize, max: usize) -> Vec<bool> {
    let mut n = 0;
    list.iter()
        .map(|w| {
            let ok = !w.is_empty() && w.chars().count() <= len && n < max;
            n += usize::from(ok);
            ok
        })
        .collect()
}

/// Per word and per regex pattern: true when it fits in Discord's keyword rule.
fn on_discord(words: &[String], regex: &[String]) -> (Vec<bool>, Vec<bool>) {
    (
        fits(words, MAX_KEYWORD_LEN, MAX_KEYWORDS),
        fits(regex, MAX_REGEX_LEN, MAX_REGEX),
    )
}

/// The keyword rule Discord holds (its JSON, or twilight's model of it) is the whole rule the bot
/// would send for these lists: trigger, actions, switch and exemptions, order, repeats and keyword
/// case aside.
pub fn rule_matches(
    words: &[String],
    regex: &[String],
    exempt_roles: &[String],
    rule: &Value,
) -> bool {
    let fold = |v: &Value| {
        let mut v = v.clone();
        // Discord folds keyword case, never regex case; a repeated entry decides nothing.
        for (k, lower) in [("keyword_filter", true), ("regex_patterns", false)] {
            let l = &mut v["trigger_metadata"][k];
            let mut list: Vec<String> = l
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str())
                .map(|x| {
                    if lower {
                        x.to_lowercase()
                    } else {
                        x.to_string()
                    }
                })
                .collect();
            list.sort();
            list.dedup();
            *l = json!(list);
        }
        rule_fingerprint(&v)
    };
    fold(&keyword_rule_body(words, regex, exempt_roles)) == fold(rule)
}

/// Hash of everything that decides a native rule's hits, from the rule JSON Discord returns (or
/// twilight's model of it). Lists are sorted and a missing field reads as empty, so neither order
/// nor form changes it.
pub fn rule_fingerprint(v: &Value) -> String {
    let sorted = |x: &Value| -> Vec<String> {
        let mut l: Vec<String> = x
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| s.as_str().map_or_else(|| s.to_string(), String::from))
            .collect();
        l.sort();
        l
    };
    let m = &v["trigger_metadata"];
    let mut actions: Vec<String> = v["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let md = &a["metadata"];
            json!([
                a["type"].as_u64(),
                md["channel_id"].as_str().unwrap_or_default(),
                md["custom_message"].as_str().unwrap_or_default(),
                md["duration_seconds"].as_u64().unwrap_or(0),
            ])
            .to_string()
        })
        .collect();
    actions.sort();
    let canon = json!([
        v["name"].as_str().unwrap_or_default(),
        v["event_type"].as_u64(),
        v["trigger_type"].as_u64(),
        sorted(&m["keyword_filter"]),
        sorted(&m["regex_patterns"]),
        sorted(&m["allow_list"]),
        sorted(&m["presets"]),
        m["mention_total_limit"].as_u64().unwrap_or(0),
        m["mention_raid_protection_enabled"]
            .as_bool()
            .unwrap_or(false),
        actions,
        v["enabled"].as_bool().unwrap_or(false),
        sorted(&v["exempt_roles"]),
        sorted(&v["exempt_channels"]),
    ]);
    use sha2::Digest;
    sha2::Sha256::digest(canon.to_string())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `rule` (Discord's JSON) as `by` approved it: the bot acts on its hits while it stays so. `by`
/// is 0 for the one approval at the update to permit-checked rules.
pub async fn approve_rule(
    db: &sqlx::PgPool,
    guild: i64,
    rule: &Value,
    by: i64,
) -> sqlx::Result<()> {
    let Some(id) = rule["id"].as_str().and_then(|i| i.parse::<i64>().ok()) else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO automod_rule_approved (guild_id, rule_id, fingerprint, approved_by)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (guild_id, rule_id) DO UPDATE
           SET fingerprint = $3, approved_by = $4, at = now()",
    )
    .bind(guild)
    .bind(id)
    .bind(rule_fingerprint(rule))
    .bind(by)
    .execute(db)
    .await?;
    Ok(())
}

fn keyword_rule_body(words: &[String], regex: &[String], exempt_roles: &[String]) -> Value {
    let fit = |list: &[String], ok: Vec<bool>| -> Vec<String> {
        list.iter()
            .zip(ok)
            .filter(|(_, ok)| *ok)
            .map(|(w, _)| w.clone())
            .collect()
    };
    let (w_ok, r_ok) = on_discord(words, regex);
    let words = fit(words, w_ok);
    let regex = fit(regex, r_ok);
    json!({
        "name": KEYWORD_RULE,
        "event_type": 1,
        "trigger_type": 1,
        "trigger_metadata": { "keyword_filter": words, "regex_patterns": regex, "allow_list": [] },
        "actions": [{ "type": 1 }],
        "enabled": !words.is_empty() || !regex.is_empty(),
        "exempt_roles": exempt_roles.iter().take(20).collect::<Vec<_>>(),
        "exempt_channels": [],
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn requests_map_to_twilights_buckets() {
        let c = reqwest::Client::new();
        let e = endpoint(&c.put(format!("{API}/guilds/5/incident-actions"))).unwrap();
        assert_eq!(
            (e.method, e.path.as_str()),
            (Method::Put, "guilds/5/incident-actions")
        );
        assert!(endpoint(&c.get("https://cdn.discordapp.com/icons/1/a.png")).is_none());
    }

    use super::*;

    /// Runs only when DATABASE_URL points at a scratch Postgres. The copy is served before the CDN
    /// (which deletes an old icon at once), and pruning keeps the newest icons and any a backup names.
    #[tokio::test]
    async fn icon_copies_are_served_and_pruned() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_929_000_000 + std::process::id() as i64;
        let hash = |i: u32| format!("{i:032x}");
        for i in 0..5u32 {
            sqlx::query("INSERT INTO guild_icons (guild_id, hash, data_uri, saved_at) VALUES ($1, $2, $3, now() - make_interval(mins => $4))")
                .bind(g).bind(hash(i)).bind(format!("data:image/png;base64,{i}")).bind(10 - i as i32)
                .execute(&db).await.unwrap();
        }
        sqlx::query("INSERT INTO backups (guild_id, image) VALUES ($1, $2)")
            .bind(g)
            .bind(json!({"settings": {"icon": hash(0)}}))
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, inverse) VALUES ($1, 1, 'GuildUpdate', $2)")
            .bind(g)
            .bind(json!({"op": "guild_icon", "hash": hash(2)}))
            .execute(&db)
            .await
            .unwrap();
        let http = reqwest::Client::new();
        // An icon already stored is not downloaded again (the CDN would refuse a made-up hash).
        save_icon(&db, &http, g as u64, &hash(1)).await.unwrap();
        let kept: Vec<String> =
            sqlx::query_scalar("SELECT hash FROM guild_icons WHERE guild_id = $1 ORDER BY hash")
                .bind(g)
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(kept, vec![hash(0), hash(1), hash(2), hash(3), hash(4)]);
        sqlx::query("DELETE FROM action_log WHERE guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        save_icon(&db, &http, g as u64, &hash(1)).await.unwrap();
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM guild_icons WHERE guild_id = $1")
            .bind(g)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(kept, 4, "the newest 3 and the one a backup names");
        assert_eq!(
            stored_icon(&db, &http, g as u64, &hash(4)).await.unwrap(),
            "data:image/png;base64,4"
        );
        for q in [
            "DELETE FROM guild_icons WHERE guild_id = $1",
            "DELETE FROM backups WHERE guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(&db).await.unwrap();
        }
    }

    /// A rule save once stored `"scopes": null`; the section must still load with its actions (live test 11-15).
    #[test]
    fn null_scopes_and_locks_keep_the_actions() {
        let c: DiscordAutomodCfg = serde_json::from_value(
            json!({"actions": {"5": ["timeout"]}, "scopes": null, "locks": null}),
        )
        .unwrap();
        assert_eq!(c.actions["5"], vec![BotAction::Timeout]);
        assert!(c.scopes.is_empty() && c.locks.is_empty());
    }

    /// Serves one raw HTTP answer on a local port and fetches it.
    async fn fetch(head: &str, body: Vec<u8>) -> Result<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let head = head.to_string();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(&body).await;
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        image_data_uri(http.get(url).send().await?).await
    }

    #[tokio::test]
    async fn icon_download_takes_only_small_images() {
        let ok = "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: 3\r\n\r\n";
        assert_eq!(
            fetch(ok, b"abc".to_vec()).await.unwrap(),
            "data:image/png;base64,YWJj"
        );
        let html = "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 3\r\n\r\n";
        assert!(fetch(html, b"abc".to_vec()).await.is_err());
        let odd = "HTTP/1.1 200 OK\r\ncontent-type: image/png,x\r\ncontent-length: 3\r\n\r\n";
        assert!(fetch(odd, b"abc".to_vec()).await.is_err());
        let gone = "HTTP/1.1 404 Not Found\r\ncontent-type: image/png\r\ncontent-length: 3\r\n\r\n";
        assert!(fetch(gone, b"abc".to_vec()).await.is_err());
        let big = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: {}\r\n\r\n",
            ICON_MAX + 1
        );
        // The declared length is refused before any body is read (an empty body would fail anyway).
        let e = fetch(&big, vec![]).await.unwrap_err().to_string();
        assert!(e.contains("larger than 10 MB"), "{e}");
        // No length given: the cap holds while reading.
        let open = "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\nconnection: close\r\n\r\n";
        assert!(fetch(open, vec![0; ICON_MAX + 1]).await.is_err());
    }

    /// Discord says how long to wait: a long wait ends the call at once with that time, and Brim
    /// sends nothing more before it.
    #[tokio::test]
    async fn a_long_wait_ends_the_call_with_its_time() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let n = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = s.read(&mut [0; 2048]).await;
                let body = r#"{"retry_after": 600.0}"#;
                let head = "HTTP/1.1 429 X\r\nconnection: close\r\ncontent-length:";
                let answer = format!("{head} {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(answer.as_bytes()).await;
            }
        });
        let api = Api::new("t").with_base(&base);
        let call = api.raw(reqwest::Method::GET, "/guilds/1", None);
        let e = tokio::time::timeout(Duration::from_secs(5), call).await;
        let e = e.expect("it waits in place").unwrap_err();
        let limited = e.downcast_ref::<Limited>();
        assert_eq!(limited, Some(&Limited(Duration::from_secs(600))));
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn icon_download_refuses_a_bad_hash_before_any_request() {
        let e = icon_data_uri(&reqwest::Client::new(), 1, "../x")
            .await
            .unwrap_err();
        assert!(e.to_string().contains("not a Discord picture hash"));
    }

    #[test]
    fn old_configs_without_locks_still_load() {
        let c: DiscordAutomodCfg =
            serde_json::from_value(json!({"actions": {"1": ["lock"]}})).unwrap();
        assert!(c.locks.is_empty());
        let c: DiscordAutomodCfg = serde_json::from_value(json!({"locks": {"1": "ban"}})).unwrap();
        assert_eq!(c.locks["1"], "ban");
    }

    #[test]
    fn mention_scope_counts_triggers_in_the_window() {
        let s = MentionScope {
            scope: "user".into(),
            triggers: 2,
            duration_s: 5,
        };
        let mut hits = vec![];
        assert!(!scope_tripped(&mut hits, 100, &s));
        assert!(!scope_tripped(&mut hits, 106, &s)); // first hit expired
        assert!(scope_tripped(&mut hits, 108, &s));
        assert!(hits.is_empty());
    }

    #[test]
    fn retry_after_reads_the_body() {
        assert_eq!(
            retry_after(r#"{"retry_after":0.5}"#, None),
            Duration::from_millis(500)
        );
        assert_eq!(retry_after("<html>", None), Duration::from_secs(1));
        let page = Duration::from_secs(600);
        assert_eq!(retry_after("<html>", Some(page)), page);
        let long = retry_after(r#"{"retry_after":600}"#, None);
        assert_eq!(long, Duration::from_secs(600));
        assert_eq!(
            Limited(long).to_string(),
            "Discord asks Brim to wait 10 minutes. Try again then."
        );
    }

    #[test]
    fn invite_pause_is_capped_and_lifted_with_null() {
        let v = invites_body(Some((0, 10 * MAX_INVITE_PAUSE_MS)));
        assert_eq!(v["invites_disabled_until"], "1970-01-02T00:00:00+00:00");
        assert_eq!(v["dms_disabled_until"], v["invites_disabled_until"]);
        assert!(invites_body(None)["invites_disabled_until"].is_null());
        assert!(invites_body(None)["dms_disabled_until"].is_null());
    }

    #[test]
    fn pauses_read_back_and_restore_only_ends_still_ahead() {
        let p = pauses_of(&json!({
            "invites_disabled_until": "1970-01-01T00:00:10+00:00",
            "dms_disabled_until": null
        }));
        assert_eq!(p, (Some(10_000), None));
        assert_eq!(pauses_of(&Value::Null), (None, None));
        let v = pauses_body(5_000, (Some(10_000), Some(4_000)));
        assert_eq!(v["invites_disabled_until"], "1970-01-01T00:00:10+00:00");
        assert!(v["dms_disabled_until"].is_null(), "an end already past");
        assert!(pauses_body(0, (None, None))["invites_disabled_until"].is_null());
    }

    #[test]
    fn rule_body_builds_each_trigger_and_rejects_empty_rules() {
        let mut r = RuleSpec {
            name: "n".into(),
            trigger: "mention".into(),
            mention_limit: 99,
            timeout_s: 60,
            block_message: true,
            ..Default::default()
        };
        let v = rule_body(&r).unwrap();
        assert_eq!(v["trigger_metadata"]["mention_total_limit"], 50);
        assert_eq!(v["actions"].as_array().unwrap().len(), 2);
        let back = RuleSpec::from_discord(&v);
        assert_eq!(
            (back.trigger.as_str(), back.mention_limit, back.timeout_s),
            ("mention", 50, 60)
        );
        r.timeout_s = 0;
        r.trigger = "spam".into();
        assert_eq!(
            rule_body(&r).unwrap()["actions"].as_array().unwrap().len(),
            1
        );
        r.bot_actions = vec![BotAction::Warn];
        assert!(rule_body(&r).is_ok());
        r.block_message = false;
        r.alert_channel = "1".into();
        assert!(rule_body(&r).is_err(), "bot actions need block message");
        r.alert_channel.clear();
        r.bot_actions.clear();
        assert!(rule_body(&r).is_err(), "no actions");
        r.trigger = "nope".into();
        assert!(rule_body(&r).is_err());
    }

    #[test]
    fn keyword_rule_is_found_under_its_old_name_and_renamed() {
        assert!(is_keyword_rule("Brim keywords"));
        assert!(
            is_keyword_rule("TommyBot keywords"),
            "rules made before the rename"
        );
        assert!(!is_keyword_rule("Server keywords"));
        // The sync PATCHes the found rule with this body, so the old name is replaced.
        assert_eq!(keyword_rule_body(&[], &[], &[])["name"], "Brim keywords");
    }

    #[test]
    fn keyword_rule_drops_bad_keywords_and_disables_when_empty() {
        let long = "x".repeat(61);
        let v = keyword_rule_body(&["bad".into(), "".into(), long], &[], &[]);
        assert_eq!(v["trigger_metadata"]["keyword_filter"], json!(["bad"]));
        assert_eq!(v["enabled"], true);
        assert_eq!(keyword_rule_body(&[], &[], &[])["enabled"], false);
        let w = ["Bad".to_string(), "x".repeat(61)];
        let roles = ["7".to_string()];
        // As Discord returns it: an id, metadata on each action, keywords lowercased.
        let held = json!({
            "id": "1", "guild_id": "2", "name": KEYWORD_RULE, "creator_id": "3", "event_type": 1,
            "trigger_type": 1, "enabled": true,
            "trigger_metadata": {"keyword_filter": ["bad"], "regex_patterns": [], "allow_list": []},
            "actions": [{"type": 1, "metadata": {}}], "exempt_roles": ["7"], "exempt_channels": [],
        });
        assert!(rule_matches(&w, &[], &roles, &held));
        let changed = |k: &str, v: Value| {
            let mut r = held.clone();
            r[k] = v;
            !rule_matches(&w, &[], &roles, &r)
        };
        assert!(changed("enabled", json!(false)), "switched off");
        assert!(
            changed("trigger_metadata", json!({"keyword_filter": []})),
            "keywords removed"
        );
        assert!(changed(
            "trigger_metadata",
            json!({"keyword_filter": ["bad"], "allow_list": ["b"]})
        ));
        assert!(
            changed("exempt_roles", json!(["7", "8"])),
            "a role exempted in Discord"
        );
        assert!(
            changed("exempt_channels", json!(["9"])),
            "a channel exempted in Discord"
        );
        let mut twice = held.clone();
        twice["trigger_metadata"]["keyword_filter"] = json!(["bad", "BAD"]);
        assert!(
            rule_matches(&w, &[], &roles, &twice),
            "a repeat decides nothing"
        );
        let re = |held_re: &str| {
            let mut r = held.clone();
            r["trigger_metadata"]["regex_patterns"] = json!([held_re]);
            rule_matches(&w, &["(?i)Ab".to_string()], &roles, &r)
        };
        assert!(re("(?i)Ab") && !re("(?i)ab"), "regex case counts");
        assert!(changed(
            "actions",
            json!([{"type": 1}, {"type": 3, "metadata": {"duration_seconds": 60}}])
        ));
        let r = keyword_rule_body(&[], &["b[a4]d".into()], &[]);
        assert_eq!(r["trigger_metadata"]["regex_patterns"], json!(["b[a4]d"]));
        assert_eq!(r["enabled"], true);
    }

    #[test]
    fn fingerprint_ignores_order_and_form_but_not_content() {
        let a = json!({
            "id": "5", "name": "r", "event_type": 1, "trigger_type": 1, "enabled": true,
            "trigger_metadata": {"keyword_filter": ["a", "b"], "allow_list": []},
            "actions": [{"type": 1, "metadata": {}}, {"type": 3, "metadata": {"duration_seconds": 60}}],
            "exempt_roles": ["2", "1"], "exempt_channels": [], "creator_id": "9",
        });
        let b = json!({
            "id": "5", "name": "r", "event_type": 1, "trigger_type": 1, "enabled": true,
            "trigger_metadata": {"keyword_filter": ["b", "a"], "regex_patterns": []},
            "actions": [{"type": 3, "metadata": {"duration_seconds": 60}}, {"type": 1}],
            "exempt_roles": ["1", "2"], "creator_id": "8",
        });
        assert_eq!(rule_fingerprint(&a), rule_fingerprint(&b));
        for (k, v) in [
            ("name", json!("s")),
            ("enabled", json!(false)),
            ("exempt_channels", json!(["3"])),
            ("trigger_metadata", json!({"keyword_filter": ["a", "c"]})),
            ("actions", json!([{"type": 1}])),
        ] {
            let mut c = a.clone();
            c[k] = v;
            assert_ne!(rule_fingerprint(&a), rule_fingerprint(&c), "{k}");
        }
    }

    #[test]
    fn emojis_stickers_and_sounds_come_from_discords_cdn() {
        assert_eq!(
            Item::Emoji { animated: true }.url(5),
            "https://cdn.discordapp.com/emojis/5.gif"
        );
        assert_eq!(
            Item::Sticker { gif: false }.url(6),
            "https://cdn.discordapp.com/stickers/6.png"
        );
        assert_eq!(
            Item::Sticker { gif: true }.url(6),
            "https://media.discordapp.net/stickers/6.gif"
        );
        assert_eq!(
            Item::Sound.url(7),
            "https://cdn.discordapp.com/soundboard-sounds/7"
        );
    }
}
