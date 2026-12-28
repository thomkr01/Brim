//! Forms: one engine for applications (staff accept or deny) and plain forms (answers are only
//! collected). The stored rows, the typed body with its checks, the starters, the open and close
//! jobs, and [`submit`], the one write path of the pop-up, the DM and the website.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{
    types::{
        chrono::{DateTime, Utc},
        Json,
    },
    PgPool,
};

use crate::giveaways::{refusal, Facts, Refusal, Req};
use twilight_model::id::{
    marker::{ChannelMarker, RoleMarker},
    Id,
};

mod channel;
mod discord;
mod dm;
mod staff;
pub use channel::*;
pub use discord::*;
pub use dm::*;
pub use staff::*;

/// Forms per server (abuse limit).
pub const MAX_FORMS: i64 = 50;
pub const MAX_QUESTIONS: usize = 100;
pub const MAX_NAME: usize = 45;
pub const MAX_DESCRIPTION: usize = 1000;
/// A question's text: Discord's limit for a pop-up label.
pub const MAX_TITLE: usize = 45;
/// A question's description and placeholder, an option's label and description.
pub const MAX_HINT: usize = 100;
/// The text of a text block.
pub const MAX_BLOCK: usize = 1000;
pub const MAX_ANSWER: usize = 4000;
/// Options of a choice or checkboxes question; a dropdown takes up to [`MAX_DROPDOWN`].
pub const MAX_OPTIONS: usize = 10;
pub const MAX_DROPDOWN: usize = 25;
/// Picks of a checkboxes, member, role or channel question.
pub const MAX_PICKS: u8 = 25;
pub const MAX_PATTERN: usize = 300;
pub const MAX_ID: usize = 16;
/// Between two responses of one member: 0 (none), or 1 minute to 1 year.
pub const COOLDOWN_SECS: (u32, u32) = (60, 31_536_000);
/// "Open at" and "close at" lie at most this far ahead.
pub const MAX_AHEAD_SECS: i64 = 31_536_000;
/// Stored responses per form; above it the oldest decided ones go (open ones stay).
pub const MAX_RESPONSES: i64 = 50_000;

/// Sets `open` at `opens_at`. Payload `{"id": form, "at": unix seconds}`.
pub const OPEN_JOB: &str = "form_open";
/// Clears `open` at `closes_at`. Payload as [`OPEN_JOB`].
pub const CLOSE_JOB: &str = "form_close";
/// Queued by [`submit`] for the bot: the review post, the member's DM and the roles. Payload
/// `{"id": response, "edited": bool}`.
pub const RESPONSE_JOB: &str = "form_response";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Staff accept or deny each response.
    Application,
    /// The answers are only collected.
    Form,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Application => "application",
            Kind::Form => "form",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QKind {
    #[default]
    Short,
    Paragraph,
    /// One of the options.
    Choice,
    /// Any of the options.
    Checkboxes,
    /// One of the options, in a menu.
    Dropdown,
    Member,
    Role,
    Channel,
    /// Text to read, not a question.
    Text,
}

impl QKind {
    /// Discord gives no server pickers in a DM.
    pub fn picker(self) -> bool {
        matches!(self, QKind::Member | QKind::Role | QKind::Channel)
    }

    fn options(self) -> Option<usize> {
        match self {
            QKind::Choice | QKind::Checkboxes => Some(MAX_OPTIONS),
            QKind::Dropdown => Some(MAX_DROPDOWN),
            _ => None,
        }
    }

    fn typed(self) -> bool {
        matches!(self, QKind::Short | QKind::Paragraph)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opt {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Question {
    /// Stable, so answers keep their question when the questions move.
    pub id: String,
    pub kind: QKind,
    pub title: String,
    /// Under the question; the text itself for a text block.
    pub description: String,
    pub placeholder: String,
    pub required: bool,
    /// Answer length for short and paragraph.
    pub min: Option<u16>,
    pub max: Option<u16>,
    pub options: Vec<Opt>,
    /// Picks for checkboxes, member, role and channel.
    pub min_picks: Option<u8>,
    pub max_picks: Option<u8>,
    /// The whole answer must match this regular expression (short and paragraph).
    pub pattern: String,
}

impl Default for Question {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: QKind::Short,
            title: String::new(),
            description: String::new(),
            placeholder: String::new(),
            required: true,
            min: None,
            max: None,
            options: Vec::new(),
            min_picks: None,
            max_picks: None,
            pattern: String::new(),
        }
    }
}

/// `pattern` as Brim runs it: on the whole answer, with a size cap. Rust's regex runs in linear
/// time, so no pattern can hang the bot.
fn compile(pattern: &str) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(&format!(r"\A(?:{pattern})\z"))
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
}

fn long(s: &str, max: usize) -> bool {
    s.chars().count() > max
}

impl Question {
    /// The first rule this question breaks, as a sentence for the person who set it.
    pub fn problem(&self) -> Option<String> {
        if self.id.is_empty()
            || self.id.len() > MAX_ID
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Some("The question has a bad id.".into());
        }
        let block = self.kind == QKind::Text;
        if self.title.trim().is_empty() && !block {
            return Some("The question has no text.".into());
        }
        if long(&self.title, MAX_TITLE) {
            return Some(format!(
                "The question is longer than {MAX_TITLE} characters."
            ));
        }
        if block && self.description.trim().is_empty() {
            return Some("The text block is empty.".into());
        }
        let max_desc = if block { MAX_BLOCK } else { MAX_HINT };
        if long(&self.description, max_desc) {
            return Some(format!(
                "The description is longer than {max_desc} characters."
            ));
        }
        if long(&self.placeholder, MAX_HINT) {
            return Some(format!(
                "The placeholder is longer than {MAX_HINT} characters."
            ));
        }
        let (min, max) = (self.min.unwrap_or(0), self.max.unwrap_or(MAX_ANSWER as u16));
        if max as usize > MAX_ANSWER || min > max {
            return Some(format!(
                "Set a length from 0 to {MAX_ANSWER}, with the minimum not above the maximum."
            ));
        }
        if let Some(top) = self.kind.options() {
            if !(2..=top).contains(&self.options.len()) {
                return Some(format!("Give 2 to {top} options."));
            }
            let mut seen = std::collections::HashSet::new();
            for o in &self.options {
                if o.label.trim().is_empty() {
                    return Some("An option has no text.".into());
                }
                if long(&o.label, MAX_HINT) || long(&o.description, MAX_HINT) {
                    return Some(format!(
                        "An option or its description is longer than {MAX_HINT} characters."
                    ));
                }
                if !seen.insert(o.label.trim()) {
                    return Some(format!("Two options say \"{}\".", o.label.trim()));
                }
            }
        }
        if let Some((lo, hi, top)) = self.picks() {
            if hi > top || hi == 0 || lo > hi {
                return Some(format!(
                    "Set 1 to {top} picks, with the minimum not above the maximum."
                ));
            }
        }
        if !self.pattern.is_empty() {
            if !self.kind.typed() {
                return Some("Only short and paragraph answers can have an answer check.".into());
            }
            if long(&self.pattern, MAX_PATTERN) {
                return Some(format!(
                    "The answer check is longer than {MAX_PATTERN} characters."
                ));
            }
            if compile(&self.pattern).is_err() {
                return Some("The answer check is not a valid regular expression.".into());
            }
        }
        None
    }

    /// (fewest, most, the top for most) picks of a checkboxes or picker question.
    fn picks(&self) -> Option<(usize, usize, usize)> {
        let top = match self.kind {
            QKind::Checkboxes => self.options.len().min(MAX_PICKS as usize),
            k if k.picker() => MAX_PICKS as usize,
            _ => return None,
        };
        let most = self.max_picks.map_or(
            if self.kind == QKind::Checkboxes {
                top
            } else {
                1
            },
            usize::from,
        );
        Some((self.min_picks.unwrap_or(1).max(1) as usize, most, top))
    }

    /// The stored form of one answer: None when it is empty and not required.
    fn answer(&self, v: Option<&Value>) -> Result<Option<Value>, String> {
        let q = self.title.trim();
        let none = || {
            if self.required {
                Err(format!("\"{q}\" needs an answer."))
            } else {
                Ok(None)
            }
        };
        let picks = |v: Option<&Value>| -> Result<Vec<String>, String> {
            match v {
                None | Some(Value::Null) => Ok(Vec::new()),
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| format!("\"{q}\" has a bad answer.")),
                Some(_) => Err(format!("\"{q}\" has a bad answer.")),
            }
        };
        let text = match v {
            None | Some(Value::Null) => Some(String::new()),
            Some(Value::String(s)) => Some(s.trim().to_string()),
            Some(_) => None,
        };
        let is_option = |s: &str| self.options.iter().any(|o| o.label.trim() == s);
        match self.kind {
            QKind::Text => Ok(None),
            QKind::Short | QKind::Paragraph => {
                let a = text.ok_or_else(|| format!("\"{q}\" has a bad answer."))?;
                if a.is_empty() {
                    return none();
                }
                let n = a.chars().count();
                let min = self.min.unwrap_or(0) as usize;
                let max = (self.max.map_or(MAX_ANSWER, usize::from)).min(MAX_ANSWER);
                if n < min || n > max {
                    return Err(format!(
                        "\"{q}\" needs {min} to {max} characters. Yours has {n}."
                    ));
                }
                if !self.pattern.is_empty() && !compile(&self.pattern).is_ok_and(|r| r.is_match(&a))
                {
                    return Err(format!("\"{q}\" does not have the right form."));
                }
                Ok(Some(Value::String(a)))
            }
            QKind::Choice | QKind::Dropdown => {
                let a = text.ok_or_else(|| format!("\"{q}\" has a bad answer."))?;
                if a.is_empty() {
                    return none();
                }
                if !is_option(&a) {
                    return Err(format!("\"{q}\": pick one of the options."));
                }
                Ok(Some(Value::String(a)))
            }
            QKind::Checkboxes | QKind::Member | QKind::Role | QKind::Channel => {
                let mut seen = std::collections::HashSet::new();
                let mut a = picks(v)?;
                a.retain(|s| seen.insert(s.clone()));
                if a.is_empty() {
                    return none();
                }
                let ok = if self.kind == QKind::Checkboxes {
                    a.iter().all(|s| is_option(s))
                } else {
                    // Stored as Discord writes the ID, never as typed ("+0012").
                    a.iter_mut().all(|s| match s.parse::<u64>() {
                        Ok(n) if n > 0 => {
                            *s = n.to_string();
                            true
                        }
                        _ => false,
                    })
                };
                let (lo, hi, _) = self.picks().unwrap_or((1, 1, 1));
                if !ok || a.len() < lo || a.len() > hi {
                    return Err(format!("\"{q}\": pick {lo} to {hi}."));
                }
                Ok(Some(Value::Array(
                    a.into_iter().map(Value::String).collect(),
                )))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ways {
    pub popup: bool,
    pub dm: bool,
    pub web: bool,
}

impl Default for Ways {
    fn default() -> Self {
        Self {
            popup: true,
            dm: false,
            web: false,
        }
    }
}

/// What the form's button opens when more than one way is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Opens {
    #[default]
    Popup,
    Dm,
    /// The member picks one of the ways that are on.
    Choose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Popup,
    Dm,
    Web,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Popup => "popup",
            Via::Dm => "dm",
            Via::Web => "web",
        }
    }
}

/// What the `body` column holds: the questions and the settings of the form's tabs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Body {
    pub questions: Vec<Question>,
    pub ways: Ways,
    /// What the button opens when more than one way is on.
    pub opens: Opens,
    /// Who can answer: the giveaway entry rules (extra entries do not apply).
    pub who: Req,
    /// Answering again replaces the member's latest response until staff decide on it.
    pub edit: bool,
    /// Keep each response. Off: once only, but a denied member may answer again.
    pub several: bool,
    /// From the member's last send; 0 is none.
    pub cooldown_secs: u32,
    /// Only with "only collect": no user ID is stored, only a keyed hash.
    pub anonymous: bool,
    /// Where Brim posts each response for staff.
    pub review_channel: Option<Id<ChannelMarker>>,
    /// Send each question in a DM as an embed (the default message `form.dm_question`), not plain text.
    pub dm_embed: bool,
    /// Pinged in each review post (up to [`MAX_PING`]).
    pub ping_roles: Vec<Id<RoleMarker>>,
    /// Given to the member when a response is sent (up to [`MAX_ROLES`]). Only an Owner, Extra Owner
    /// or Trusted Admin with a fresh 2FA code changes this list.
    pub roles_on_submit: Vec<Id<RoleMarker>>,
    /// Open a ticket for each response. Off by default.
    pub ticket_each: bool,
    /// The ticket type of those tickets and of the Open ticket button: one of the server's ticket
    /// types, or empty for none.
    pub ticket_type: String,
    /// A channel for the form while it is planned and open.
    pub channel: Choice,
    /// On the website only: people banned from the server or in its quarantine may answer. Off by
    /// default; turning it on is as strong as giving roles (Trusted Admin with 2FA).
    pub outcasts: bool,
}

impl Body {
    /// The first rule this body breaks for a form of `kind`, as a sentence for the person who set it.
    pub fn problem(&self, kind: Kind) -> Option<String> {
        if self.questions.iter().all(|q| q.kind == QKind::Text) {
            return Some("Add at least one question.".into());
        }
        if self.questions.len() > MAX_QUESTIONS {
            return Some(format!("A form has at most {MAX_QUESTIONS} questions."));
        }
        let mut ids = std::collections::HashSet::new();
        for (n, q) in self.questions.iter().enumerate() {
            if let Some(p) = q.problem() {
                return Some(format!("Question {}: {p}", n + 1));
            }
            if !ids.insert(q.id.as_str()) {
                return Some(format!("Question {}: two questions have one id.", n + 1));
            }
        }
        if !(self.ways.popup || self.ways.dm || self.ways.web) {
            return Some("Turn on at least one way to answer.".into());
        }
        if self.ways.dm && self.questions.iter().any(|q| q.kind.picker()) {
            return Some(
                "Member, role and channel questions cannot be answered in DMs. Turn DMs off or remove them."
                    .into(),
            );
        }
        if self.cooldown_secs > 0
            && !(COOLDOWN_SECS.0..=COOLDOWN_SECS.1).contains(&self.cooldown_secs)
        {
            return Some("The cooldown is 1 minute to 1 year.".into());
        }
        if self.anonymous && kind == Kind::Application {
            return Some(
                "Anonymous responses work only on a form that only collects answers.".into(),
            );
        }
        let dup = |l: &[Id<RoleMarker>]| {
            let mut seen = std::collections::HashSet::new();
            !l.iter().all(|r| seen.insert(*r))
        };
        if self.ping_roles.len() > MAX_PING || dup(&self.ping_roles) {
            return Some(format!("Ping at most {MAX_PING} different roles."));
        }
        if self.roles_on_submit.len() > MAX_ROLES || dup(&self.roles_on_submit) {
            return Some(format!("Give at most {MAX_ROLES} different roles."));
        }
        // A role or a ticket would let a quarantined member past the quarantine.
        if self.outcasts && (!self.roles_on_submit.is_empty() || self.ticket_each) {
            return Some(
                "A form that banned and quarantined people may answer cannot give roles or open tickets."
                    .into(),
            );
        }
        // Staff must see who answers, or a banned person could send without end and not be blocked.
        if self.outcasts && self.anonymous {
            return Some(
                "A form that banned and quarantined people may answer cannot be anonymous.".into(),
            );
        }
        // Brim must know the member to give a role or open a ticket.
        if self.anonymous && (!self.roles_on_submit.is_empty() || self.ticket_each) {
            return Some("An anonymous form cannot give roles or open tickets.".into());
        }
        if long(&self.ticket_type, MAX_HINT) {
            return Some("The ticket type is too long.".into());
        }
        if let Some(p) = self.channel.problem() {
            return Some(p.into());
        }
        self.who.problem()
    }

    /// The way the form's button opens, or None when the member picks one of the ways that are on.
    /// With one way on, the button opens it. A website-only form answers with its link.
    pub fn opens_way(&self) -> Option<Via> {
        let w = self.ways;
        let on: Vec<Via> = [(w.popup, Via::Popup), (w.dm, Via::Dm), (w.web, Via::Web)]
            .into_iter()
            .filter_map(|(on, v)| on.then_some(v))
            .collect();
        match (on.as_slice(), self.opens) {
            ([one], _) => Some(*one),
            (_, Opens::Popup) if w.popup => Some(Via::Popup),
            (_, Opens::Dm) if w.dm => Some(Via::Dm),
            _ => None,
        }
    }

    /// A short hash of the questions and the anonymous switch. A pop-up page or a web page carries it, so a send after
    /// staff changed the questions is refused instead of stored against the new ones.
    pub fn hash(&self) -> String {
        use sha2::{Digest, Sha256};
        // With the anonymous switch: a member who saw "anonymous" is never stored by ID.
        let json = serde_json::to_vec(&(&self.questions, self.anonymous)).unwrap_or_default();
        Sha256::digest(json)[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The answers as they are stored (question id to answer), or the first wrong one.
    pub fn answers(&self, given: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for q in &self.questions {
            if let Some(a) = q.answer(given.get(&q.id))? {
                out.insert(q.id.clone(), a);
            }
        }
        Ok(out)
    }
}

/// A form as the dashboard saves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub open: bool,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub opens_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub closes_at: Option<DateTime<Utc>>,
}

fn yes() -> bool {
    true
}

impl Setup {
    /// The first rule this setup breaks. `now`: the times must lie within a year from it.
    pub fn problem(&self, now: DateTime<Utc>) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("The form has no name.".into());
        }
        if long(self.name.trim(), MAX_NAME) {
            return Some(format!("The name is longer than {MAX_NAME} characters."));
        }
        if long(&self.description, MAX_DESCRIPTION) {
            return Some(format!(
                "The description is longer than {MAX_DESCRIPTION} characters."
            ));
        }
        let far =
            |t: &Option<DateTime<Utc>>| t.is_some_and(|t| (t - now).num_seconds() > MAX_AHEAD_SECS);
        if far(&self.opens_at) || far(&self.closes_at) {
            return Some("Open and close times are at most 1 year ahead.".into());
        }
        if let (Some(o), Some(c)) = (self.opens_at, self.closes_at) {
            if c <= o {
                return Some("The form must close after it opens.".into());
            }
        }
        if self.body.anonymous && !anonymous_ready() {
            return Some(
                "Anonymous forms need FORMS_KEY in the server's .env (DEPLOY.md, Forms key)."
                    .into(),
            );
        }
        self.body.problem(self.kind)
    }
}

/// One stored form.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct Form {
    pub id: i64,
    pub guild_id: i64,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub open: bool,
    pub body: Json<Body>,
    pub opens_at: Option<DateTime<Utc>>,
    pub closes_at: Option<DateTime<Utc>>,
    pub next_number: i32,
    pub created_by: i64,
    pub updated_at: DateTime<Utc>,
    /// What Brim did for the form's channel (see `channel.rs`).
    pub channel_id: Option<i64>,
    pub channel_made: bool,
    pub channel_panel: Option<i64>,
    pub channel_issue: Option<String>,
}

const COLS: &str = "id, guild_id, kind, name, description, open, body, opens_at, closes_at,
    next_number, created_by, updated_at, channel_id, channel_made, channel_panel, channel_issue";

pub async fn get(pool: &PgPool, guild: i64, id: i64) -> Result<Option<Form>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM forms WHERE id = $1 AND guild_id = $2"
    )))
    .bind(id)
    .bind(guild)
    .fetch_optional(pool)
    .await?)
}

/// Whole seconds, so a job's time compares equal to the stored one.
fn secs(t: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    t.and_then(|t| DateTime::from_timestamp(t.timestamp(), 0))
}

/// "Open at" and "close at".
type Times = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// Queues the open or close job for a time ahead that was not set before.
async fn queue_times(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    id: i64,
    old: Times,
    new: Times,
) -> Result<()> {
    let now = Utc::now();
    for (kind, was, at) in [(OPEN_JOB, old.0, new.0), (CLOSE_JOB, old.1, new.1)] {
        if let Some(at) = at.filter(|t| *t > now && Some(*t) != was) {
            let p = serde_json::json!({"id": id, "at": at.timestamp()});
            crate::jobs::enqueue(&mut *tx, guild, kind, p, at.timestamp()).await?;
        }
    }
    Ok(())
}

/// A form that opens later is closed until its open job runs.
fn open_now(s: &Setup, now: DateTime<Utc>) -> bool {
    s.open && s.opens_at.is_none_or(|t| t <= now)
}

/// Saves a new form, or says which limit it breaks. The count and the insert are one transaction
/// under a per-server lock.
pub async fn create(pool: &PgPool, guild: i64, by: i64, s: &Setup) -> Result<Result<i64, String>> {
    let now = Utc::now();
    if let Some(p) = s.problem(now) {
        return Ok(Err(p));
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('forms:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM forms WHERE guild_id = $1")
        .bind(guild)
        .fetch_one(&mut *tx)
        .await?;
    if n >= MAX_FORMS {
        return Ok(Err(format!(
            "This server has {n} forms. The limit is {MAX_FORMS}."
        )));
    }
    // Off stays off: no open job may turn on a form staff switched off.
    let opens = secs(s.opens_at).filter(|_| s.open);
    // An open form with a close time that is over would refuse everyone.
    let closes = secs(s.closes_at).filter(|t| !(s.open && *t <= now));
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO forms (guild_id, kind, name, description, open, body, opens_at, closes_at, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(guild)
    .bind(s.kind.as_str())
    .bind(s.name.trim())
    .bind(&s.description)
    .bind(open_now(s, now))
    .bind(Json(&s.body))
    .bind(opens)
    .bind(closes)
    .bind(by)
    .fetch_one(&mut *tx)
    .await?;
    queue_times(&mut tx, guild, id, (None, None), (opens, closes)).await?;
    channel::queue(&mut tx, guild, id).await?;
    tx.commit().await?;
    Ok(Ok(id))
}

/// Saves a changed form. Ok(false): no such form in this server.
pub async fn update(pool: &PgPool, guild: i64, id: i64, s: &Setup) -> Result<Result<bool, String>> {
    let now = Utc::now();
    if let Some(p) = s.problem(now) {
        return Ok(Err(p));
    }
    let mut tx = pool.begin().await?;
    let old: Option<(_, _, bool, String)> = sqlx::query_as(
        "SELECT opens_at, closes_at, open, kind FROM forms
         WHERE id = $1 AND guild_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((opened, closed, was_open, kind)) = old else {
        return Ok(Ok(false));
    };
    // Off stays off: no open job may turn on a form staff switched off.
    let opens = secs(s.opens_at).filter(|_| s.open);
    // Opened again after its close time: that time is over, else the form says open and refuses
    // everyone. One that was still open closes now.
    let passed = |t: &DateTime<Utc>| *t <= now;
    let closes = secs(s.closes_at).filter(|t| !(s.open && !was_open && passed(t)));
    let open = open_now(s, now) && !closes.as_ref().is_some_and(passed);
    sqlx::query(
        "UPDATE forms SET kind = $3, name = $4, description = $5, open = $6, body = $7,
           opens_at = $8, closes_at = $9, updated_at = now() WHERE id = $1 AND guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .bind(s.kind.as_str())
    .bind(s.name.trim())
    .bind(&s.description)
    .bind(open)
    .bind(Json(&s.body))
    .bind(opens)
    .bind(closes)
    .execute(&mut *tx)
    .await?;
    if kind == Kind::Application.as_str() && s.kind == Kind::Form {
        collect_waiting(&mut tx, guild, id).await?;
    }
    queue_times(&mut tx, guild, id, (opened, closed), (opens, closes)).await?;
    channel::queue(&mut tx, guild, id).await?;
    tx.commit().await?;
    Ok(Ok(true))
}

/// A form that only collects has nothing to decide: what waited is collected, and each review
/// post is drawn again without its buttons.
async fn collect_waiting(tx: &mut sqlx::PgConnection, guild: i64, form: i64) -> Result<()> {
    let posted: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "UPDATE form_responses SET status = 'collected'
         WHERE form_id = $1 AND guild_id = $2 AND status = 'open'
         RETURNING id, review_msg",
    )
    .bind(form)
    .bind(guild)
    .fetch_all(&mut *tx)
    .await?;
    for (id, _) in posted.iter().filter(|p| p.1.is_some_and(|m| m > 0)) {
        let p = serde_json::json!({"id": id});
        crate::jobs::enqueue(&mut *tx, guild, DECIDED_JOB, p, Utc::now().timestamp()).await?;
    }
    Ok(())
}

/// The open or close job. A job whose time was changed or removed since it was queued does nothing.
pub async fn time_job(pool: &PgPool, guild: i64, kind: &str, payload: &Value) -> Result<()> {
    let sql = if kind == OPEN_JOB {
        "UPDATE forms SET open = true WHERE id = $1 AND guild_id = $2 AND opens_at = to_timestamp($3::float8)"
    } else {
        "UPDATE forms SET open = false WHERE id = $1 AND guild_id = $2 AND closes_at = to_timestamp($3::float8)"
    };
    let id = payload["id"].as_i64().unwrap_or(0);
    let done = sqlx::query(sql)
        .bind(id)
        .bind(guild)
        .bind(payload["at"].as_i64().unwrap_or(0) as f64)
        .execute(pool)
        .await?;
    // The channel and the panel follow the form's state.
    if done.rows_affected() > 0 {
        channel::queue(&mut *pool.acquire().await?, guild, id).await?;
    }
    Ok(())
}

/// One send of a form.
pub struct Submission<'a> {
    pub guild: i64,
    pub form: i64,
    /// The member, checked by the same rules as a giveaway entry.
    pub facts: &'a Facts<'a>,
    /// Question id to answer: a string, or a list of strings for checkboxes and pickers.
    pub answers: &'a Map<String, Value>,
    pub via: Via,
    /// [`Body::hash`] of the questions the member saw.
    pub seen: &'a str,
    /// When the member started (the first pop-up page or the first DM question).
    pub started_at: Option<DateTime<Utc>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    New {
        id: i64,
        number: i32,
    },
    /// Answering again replaced the member's open response.
    Edited {
        id: i64,
        number: i32,
    },
}

/// Why a send was not stored.
#[derive(Debug, PartialEq, Eq)]
pub enum NotSent {
    /// No such form in this server.
    Gone,
    /// This way to answer is off for the form.
    WayOff,
    Closed,
    /// Opens at this time.
    NotYet(DateTime<Utc>),
    /// The questions changed since the member saw them.
    Changed,
    Refused(Refusal),
    /// An answer breaks its question's rules; the text says which.
    Bad(String),
    /// Once only, and the member already sent it.
    Already,
    /// The member may answer again at this time.
    Cooldown(DateTime<Utc>),
    /// The form holds [`MAX_RESPONSES`]; the hourly prune makes room.
    Full,
    /// Too many sends are at work at this moment; this one did not get a turn in time. Nothing
    /// was stored, and the member's draft stays.
    Busy,
}

impl NotSent {
    /// The answer the member reads. Times are Discord time tags.
    pub fn text(&self) -> String {
        match self {
            Self::Gone => "This form does not exist anymore.".into(),
            Self::WayOff => "This form cannot be answered here.".into(),
            Self::Closed => "This form is closed.".into(),
            Self::NotYet(t) => format!("This form opens <t:{}:R>.", t.timestamp()),
            Self::Changed => "This form changed. Please start again.".into(),
            Self::Refused(r) => format!("You cannot answer this form: {}", r.text_for("form")),
            Self::Bad(why) => why.clone(),
            Self::Already => "You already answered this form.".into(),
            Self::Cooldown(t) => format!("You can answer again <t:{}:R>.", t.timestamp()),
            Self::Full => "This form is full. Please try again later.".into(),
            Self::Busy => {
                "Sorry, too many people are answering at once. Please try again in a moment.".into()
            }
        }
    }
}

/// The secret of anonymous forms: `FORMS_KEY` in .env, which only the bot and the dashboard get.
/// It is never in the database, so no dump or database role can tie a response to a member.
fn secret() -> Option<String> {
    let key = std::env::var("FORMS_KEY").ok().filter(|k| k.len() >= 32);
    if cfg!(test) {
        return key.or_else(|| Some("a test key that is long enough..".into()));
    }
    key
}

/// A key of its own for `purpose`, made from `FORMS_KEY`: the same after every restart and update,
/// never in the database, and a key of one purpose says nothing about another. None without the key.
pub fn derived_key(purpose: &str) -> Option<[u8; 32]> {
    use hmac::{Hmac, KeyInit, Mac};
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(secret()?.as_bytes()).ok()?;
    m.update(format!("key:{purpose}").as_bytes());
    Some(m.finalize().into_bytes().into())
}

/// Anonymous forms work only when the key is set.
pub fn anonymous_ready() -> bool {
    secret().is_some()
}

/// The keyed hash that stands for `user` on anonymous form `form`.
fn user_key(form: i64, user: u64) -> Option<String> {
    use hmac::{Hmac, KeyInit, Mac};
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(secret()?.as_bytes())
        .expect("HMAC takes any key length");
    m.update(format!("brim form\0{form}\0{user}").as_bytes());
    Some(
        m.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// The one write path of every way to answer: checks that the form is open, the member may answer
/// (the giveaway rules, so a timeout or quarantine blocks), the questions are the ones the member
/// saw, every answer, "once only" and the cooldown; then stores the response, clears the draft and
/// queues [`RESPONSE_JOB`]. One transaction with the form row locked, so two sends of one member
/// and an edit of the form never cross.
/// How many sends write at the same moment, and how long one waits for its turn. Every send locks
/// the form's row, so more at once would only queue on the database pool (10 connections) and
/// run into its 30 second limit. Discord wants an answer in 3 seconds, so a send that gets no turn
/// in 2 seconds is turned away with [`NotSent::Busy`] and nothing is stored.
const SEND_SLOTS: usize = 8;
const SEND_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(SEND_SLOTS);

pub async fn submit(pool: &PgPool, s: &Submission<'_>) -> Result<Result<Sent, NotSent>> {
    let Ok(Ok(_slot)) = tokio::time::timeout(SEND_WAIT, SLOTS.acquire()).await else {
        return Ok(Err(NotSent::Busy));
    };
    let mut tx = pool.begin().await?;
    let r = submit_in(&mut tx, s).await?;
    // A refusal ends the transaction at once: the form row stays locked until it does.
    if r.is_ok() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(r)
}

/// What the checks before the answers read.
struct Gate {
    name: String,
    kind: String,
    body: Body,
    next: i32,
}

/// The form row (locked with `lock`) and the checks every send and every pop-up start passes:
/// the way is on, the form is open, the questions are the ones the member saw (`seen`), and the
/// giveaway rules (a timeout or quarantine blocks).
async fn gate(
    tx: &mut sqlx::PgConnection,
    (guild, form): (i64, i64),
    facts: &Facts<'_>,
    via: Via,
    seen: Option<&str>,
    lock: bool,
) -> Result<Result<Gate, NotSent>> {
    type Row = (
        String,
        String,
        bool,
        Json<Body>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
        i32,
        bool,
    );
    // The Community module's switch closes every form (a missing switch is on).
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT name, kind, open, body, opens_at, closes_at, next_number,
                coalesce((SELECT c.config->'modules'->>'community' FROM guild_config c
                          WHERE c.guild_id = forms.guild_id ORDER BY c.version DESC LIMIT 1), 'true') <> 'false'
         FROM forms WHERE id = $1 AND guild_id = $2 {}",
        if lock { "FOR UPDATE OF forms" } else { "" }
    )))
    .bind(form)
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((name, kind, open, Json(body), opens_at, closes_at, next, module_on)) = row else {
        return Ok(Err(NotSent::Gone));
    };
    if !module_on {
        return Ok(Err(NotSent::Closed));
    }
    let now = Utc::now();
    let way = match via {
        Via::Popup => body.ways.popup,
        Via::Dm => body.ways.dm,
        Via::Web => body.ways.web,
    };
    if !way {
        return Ok(Err(NotSent::WayOff));
    }
    if let Some(t) = opens_at.filter(|t| !open && *t > now) {
        return Ok(Err(NotSent::NotYet(t)));
    }
    if !open || closes_at.is_some_and(|t| t <= now) {
        return Ok(Err(NotSent::Closed));
    }
    if seen.is_some_and(|h| body.hash() != h) {
        return Ok(Err(NotSent::Changed));
    }
    // The one named exception to "quarantine blocks": a form that lets banned and quarantined
    // people answer, on the website only. The website marks a banned person as quarantined (kept
    // out by the server). Their roles were taken, so "not verified" is lifted with it; nothing else.
    let lifted;
    let facts = if via == Via::Web && body.outcasts && facts.quarantined {
        lifted = Facts {
            quarantined: false,
            unverified: false,
            ..*facts
        };
        &lifted
    } else {
        facts
    };
    if let Some(r) = refusal(&body.who, None, None, facts) {
        return Ok(Err(NotSent::Refused(r)));
    }
    Ok(Ok(Gate {
        name,
        kind,
        body,
        next,
    }))
}

/// A member's latest response of a form: id, number, status and send time.
type Last = (i64, i32, String, DateTime<Utc>);

/// How the member stands in a form: the user ID or the keyed hash that stands for them, and their
/// latest response.
async fn standing(
    tx: &mut sqlx::PgConnection,
    form: i64,
    body: &Body,
    user: u64,
) -> Result<(Option<i64>, Option<String>, Option<Last>)> {
    let (uid, ukey) = if body.anonymous {
        let key = user_key(form, user).context("FORMS_KEY is not set in .env")?;
        (None, Some(key))
    } else {
        (Some(user as i64), None)
    };
    let last = sqlx::query_as(
        "SELECT id, number, status, submitted_at FROM form_responses
         WHERE form_id = $1 AND (user_id = $2 OR user_key = $3)
         ORDER BY submitted_at DESC LIMIT 1",
    )
    .bind(form)
    .bind(uid)
    .bind(&ukey)
    .fetch_optional(&mut *tx)
    .await?;
    Ok((uid, ukey, last))
}

/// Why the member may not send now, from their latest response: a cooldown that runs (it holds
/// for an edit too, so answering again cannot flood the review channel), or "once only". Only an
/// application waits for a decision and can be edited; a denied or withdrawn member may answer again.
fn blocked(body: &Body, last: &Option<Last>, now: DateTime<Utc>) -> Option<NotSent> {
    let (_, _, status, at) = last.as_ref()?;
    let until = *at + chrono::TimeDelta::seconds(body.cooldown_secs as i64);
    if body.cooldown_secs > 0 && until > now {
        return Some(NotSent::Cooldown(until));
    }
    let edits = body.edit && status == "open";
    (!edits && !body.several && status != "denied" && status != "withdrawn")
        .then_some(NotSent::Already)
}

/// Whether the member may start answering now: the checks of [`submit`] that need no answers.
/// Gives the form's name and questions.
/// Nothing is written. A pop-up opens only after this passes, so nobody fills in a long form to
/// be refused at the end.
pub async fn can_start(
    pool: &PgPool,
    (guild, form): (i64, i64),
    facts: &Facts<'_>,
    via: Via,
) -> Result<Result<(String, Body), NotSent>> {
    let mut c = pool.acquire().await?;
    let g = match gate(&mut c, (guild, form), facts, via, None, false).await? {
        Ok(g) => g,
        Err(e) => return Ok(Err(e)),
    };
    let (_, _, last) = standing(&mut c, form, &g.body, facts.user).await?;
    Ok(match blocked(&g.body, &last, Utc::now()) {
        Some(e) => Err(e),
        None => Ok((g.name, g.body)),
    })
}

async fn submit_in(
    tx: &mut sqlx::PgConnection,
    s: &Submission<'_>,
) -> Result<Result<Sent, NotSent>> {
    let g = match gate(tx, (s.guild, s.form), s.facts, s.via, Some(s.seen), true).await? {
        Ok(g) => g,
        Err(e) => return Ok(Err(e)),
    };
    let Gate {
        kind, body, next, ..
    } = g;
    let now = Utc::now();
    let answers = match body.answers(s.answers) {
        Ok(a) => a,
        Err(why) => return Ok(Err(NotSent::Bad(why))),
    };
    let user = s.facts.user;
    let (uid, ukey, last) = standing(tx, s.form, &body, user).await?;
    let dropped = sqlx::query("DELETE FROM form_drafts WHERE form_id = $1 AND user_id = $2")
        .bind(s.form)
        .bind(user as i64)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // A DM send uses up its draft. The form row lock queues a second press of Send, and it then
    // finds no draft: the first press sent the answers.
    if s.via == Via::Dm && dropped == 0 {
        return Ok(Err(NotSent::Already));
    }
    if let Some(e) = blocked(&body, &last, now) {
        return Ok(Err(e));
    }
    let sent = match last {
        Some((id, number, status, _)) if body.edit && status == "open" => {
            // Staff may decide at this moment: a decided response keeps the answers they read.
            let done = sqlx::query(
                "UPDATE form_responses SET answers = $2, via = $3, started_at = $4, submitted_at = now()
                 WHERE id = $1 AND status = 'open'",
            )
            .bind(id)
            .bind(Json(&answers))
            .bind(s.via.as_str())
            .bind(s.started_at)
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() == 0 {
                return Ok(Err(NotSent::Already));
            }
            Sent::Edited { id, number }
        }
        _ => {
            // Only a form that numbered past the cap can hold it: no count on a normal send.
            if next as i64 > MAX_RESPONSES {
                let n: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM form_responses WHERE form_id = $1")
                        .bind(s.form)
                        .fetch_one(&mut *tx)
                        .await?;
                if n >= MAX_RESPONSES {
                    return Ok(Err(NotSent::Full));
                }
            }
            let number: i32 = sqlx::query_scalar(
                "UPDATE forms SET next_number = next_number + 1 WHERE id = $1 AND guild_id = $2
                 RETURNING next_number - 1",
            )
            .bind(s.form)
            .bind(s.guild)
            .fetch_one(&mut *tx)
            .await?;
            let status = if kind == "application" {
                "open"
            } else {
                "collected"
            };
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO form_responses (form_id, guild_id, number, user_id, user_key, status, answers, via, started_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
            )
            .bind(s.form)
            .bind(s.guild)
            .bind(number)
            .bind(uid)
            .bind(&ukey)
            .bind(status)
            .bind(Json(&answers))
            .bind(s.via.as_str())
            .bind(s.started_at)
            .fetch_one(&mut *tx)
            .await?;
            Sent::New { id, number }
        }
    };
    let (id, edited) = match sent {
        Sent::New { id, .. } => (id, false),
        Sent::Edited { id, .. } => (id, true),
    };
    let p = serde_json::json!({"id": id, "edited": edited});
    crate::jobs::enqueue(&mut *tx, s.guild, RESPONSE_JOB, p, now.timestamp()).await?;
    Ok(Ok(sent))
}

/// The hourly prunes of every server: drafts after their 30 minutes, and per form the oldest
/// decided responses above [`MAX_RESPONSES`]. In batches, so no statement holds many rows.
pub async fn prune(pool: &PgPool) -> Result<()> {
    sqlx::query("DELETE FROM form_drafts WHERE expires_at < now()")
        .execute(pool)
        .await?;
    while sqlx::query(
        "DELETE FROM form_responses WHERE id IN (
           SELECT r.id FROM (SELECT form_id, count(*) - $1 AS over FROM form_responses
                             GROUP BY form_id HAVING count(*) > $1) b
           CROSS JOIN LATERAL (SELECT id FROM form_responses WHERE form_id = b.form_id
                               AND status <> 'open' ORDER BY number LIMIT LEAST(b.over, 10000)) r)",
    )
    .bind(MAX_RESPONSES)
    .execute(pool)
    .await?
    .rows_affected()
        > 0
    {}
    Ok(())
}

/// The four starters. A starter only fills a new form; after that it is a normal form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Starter {
    StaffApplication,
    PartnershipRequest,
    PrizeClaim,
    Feedback,
}

fn ask(id: &str, kind: QKind, title: &str) -> Question {
    Question {
        id: id.into(),
        kind,
        title: title.into(),
        ..Question::default()
    }
}

fn options(q: Question, labels: &[&str]) -> Question {
    let options = labels
        .iter()
        .map(|l| Opt {
            label: (*l).into(),
            description: String::new(),
        })
        .collect();
    Question { options, ..q }
}

impl Starter {
    pub const ALL: [Starter; 4] = [
        Starter::StaffApplication,
        Starter::PartnershipRequest,
        Starter::PrizeClaim,
        Starter::Feedback,
    ];

    pub fn setup(self) -> Setup {
        use QKind::*;
        let (kind, name, questions, several, cooldown_secs) = match self {
            Starter::StaffApplication => (
                Kind::Application,
                "Staff application",
                vec![
                    Question {
                        max: Some(50),
                        ..ask("q1", Short, "Which time zone are you in?")
                    },
                    ask("q2", Paragraph, "Why do you want to help as staff?"),
                    // Without the full stop: a pop-up label holds 45 characters.
                    ask("q3", Paragraph, "Tell us about your experience with moderation"),
                    options(
                        ask("q4", Choice, "How many hours each week can you be active?"),
                        &["Less than 5", "5 to 10", "10 to 20", "More than 20"],
                    ),
                    ask("q5", Paragraph, "What do you do when a member breaks a rule?"),
                ],
                false,
                0,
            ),
            Starter::PartnershipRequest => (
                Kind::Application,
                "Partnership request",
                vec![
                    Question {
                        pattern: r"(https?://)?(www\.)?(discord\.gg|discord(app)?\.com/invite)/[A-Za-z0-9-]{2,32}/?".into(),
                        ..ask("q1", Short, "Invite link to your server")
                    },
                    Question {
                        pattern: "[0-9]{1,9}".into(),
                        ..ask("q2", Short, "How many members does your server have?")
                    },
                    ask("q3", Paragraph, "What is your server about?"),
                    ask("q4", Paragraph, "What can you offer our server?"),
                ],
                false,
                0,
            ),
            Starter::PrizeClaim => (
                Kind::Form,
                "Prize claim",
                vec![
                    Question {
                        max: Some(200),
                        placeholder: "in-game name, username or email".into(),
                        ..ask("q1", Short, "Where do we send your prize?")
                    },
                    Question {
                        max: Some(100),
                        required: false,
                        ..ask("q2", Short, "Which region or platform?")
                    },
                    Question {
                        required: false,
                        ..ask("q3", Paragraph, "Anything else for the host?")
                    },
                ],
                false,
                0,
            ),
            Starter::Feedback => (
                Kind::Form,
                "Feedback",
                vec![
                    options(
                        ask("q1", Choice, "How do you rate the server?"),
                        &["1", "2", "3", "4", "5"],
                    ),
                    ask("q2", Paragraph, "What do you like most?"),
                    Question {
                        required: false,
                        ..ask("q3", Paragraph, "What should we change?")
                    },
                ],
                true,
                7 * 86_400,
            ),
        };
        Setup {
            kind,
            name: name.into(),
            description: String::new(),
            open: true,
            body: Body {
                questions,
                several,
                cooldown_secs,
                ..Body::default()
            },
            opens_at: None,
            closes_at: None,
        }
    }
}

#[cfg(test)]
mod tests;
