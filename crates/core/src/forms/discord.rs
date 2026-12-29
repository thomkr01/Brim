//! The Discord side of forms, in core so the bot and the dashboard read the same rows and rules:
//! pop-up pages, drafts, panels, and the reads and marks of the review post.
use super::*;

/// Parts in one Discord pop-up (Discord's limit). A text block uses one.
pub const PAGE_PARTS: usize = 5;
/// A draft lives this long after its last page.
pub const DRAFT_MINUTES: i64 = 30;
/// Panels per server (abuse limit); a panel holds one button per form, at most 25 (Discord).
pub const MAX_PANELS: i64 = 25;
pub const MAX_BUTTONS: usize = 25;
/// Roles pinged in a review post.
pub const MAX_PING: usize = 5;
/// Roles given when a response is sent.
pub const MAX_ROLES: usize = 10;
/// Responses that wait for their review post above which one summary line replaces the posts.
pub const SUMMARY_ABOVE: i64 = 20;
/// A button label (Discord's limit).
pub const MAX_LABEL: usize = 80;
/// Queued by [`decide`]: edits the review post and tells the member. Payload `{"id": response}`.
pub const DECIDED_JOB: &str = "form_decided";
/// Queued for a response of a form that gives roles. Payload `{"id": response}`.
pub const ROLES_JOB: &str = "form_roles";
/// Queued by the dashboard's Open ticket button. Payload `{"id": response, "by": user}`.
pub const TICKET_JOB: &str = "form_ticket";
/// Takes the buttons off the review posts of a deleted form (payload `posts`: `[channel, message]`).
pub const POSTS_GONE_JOB: &str = "form_posts_gone";

impl Body {
    /// The questions cut into pop-ups of [`PAGE_PARTS`], in their order. A question is never split.
    pub fn pages(&self) -> Vec<&[Question]> {
        self.questions.chunks(PAGE_PARTS).collect()
    }
}

/// A member's half-finished pop-up chain.
pub struct Draft {
    /// What the member typed so far, by question id (also a page that did not pass its checks).
    pub answers: Map<String, Value>,
    /// The page to show next, from 0.
    pub step: i16,
    /// [`Body::hash`] of the questions the member saw.
    pub seen: String,
    pub started_at: DateTime<Utc>,
}

type DraftRow = (Json<Map<String, Value>>, i16, String, DateTime<Utc>);

/// The member's draft of a form, unless it has run out.
pub async fn draft(pool: &PgPool, form: i64, user: i64) -> Result<Option<Draft>> {
    let row: Option<DraftRow> = sqlx::query_as(
        "SELECT answers, step, seen, started_at FROM form_drafts
         WHERE form_id = $1 AND user_id = $2 AND via = 'popup' AND expires_at > now()",
    )
    .bind(form)
    .bind(user)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(a, step, seen, started_at)| Draft {
        answers: a.0,
        step,
        seen,
        started_at,
    }))
}

/// One upsert per page, and the 30 minutes start again.
pub async fn save_draft(pool: &PgPool, form: i64, user: i64, d: &Draft) -> Result<()> {
    sqlx::query(
        "INSERT INTO form_drafts (form_id, user_id, via, answers, step, seen, started_at, expires_at)
         VALUES ($1, $2, 'popup', $3, $4, $5, $6, now() + make_interval(mins => $7))
         ON CONFLICT (user_id, form_id) DO UPDATE SET via = 'popup', answers = $3, step = $4,
           seen = $5, started_at = $6, expires_at = now() + make_interval(mins => $7)",
    )
    .bind(form)
    .bind(user)
    .bind(Json(&d.answers))
    .bind(d.step)
    .bind(&d.seen)
    .bind(d.started_at)
    .bind(DRAFT_MINUTES as i32)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn drop_draft(pool: &PgPool, form: i64, user: i64) -> Result<()> {
    sqlx::query("DELETE FROM form_drafts WHERE form_id = $1 AND user_id = $2")
        .bind(form)
        .bind(user)
        .execute(pool)
        .await?;
    Ok(())
}

/// The answers of one pop-up page, checked on their own, so a member hears about a wrong answer
/// at its page and not after the last one. The first wrong answer.
pub fn check_page(page: &[Question], given: &Map<String, Value>) -> Result<(), String> {
    page.iter()
        .try_for_each(|q| q.answer(given.get(&q.id)).map(drop))
}

/// A response with the form it belongs to, as the review post and the decision need it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Review {
    pub id: i64,
    pub form_id: i64,
    pub guild_id: i64,
    pub number: i32,
    /// NULL on an anonymous form.
    pub user_id: Option<i64>,
    pub status: String,
    pub answers: Json<Map<String, Value>>,
    pub submitted_at: DateTime<Utc>,
    pub decided_by: Option<i64>,
    pub reason: Option<String>,
    /// The review post. 0: a summary line stood for it. NULL: not posted yet.
    pub review_msg: Option<i64>,
    pub review_channel: Option<i64>,
    pub ticket_number: Option<i32>,
    pub ticket_note: Option<String>,
    pub name: String,
    pub kind: String,
    pub body: Json<Body>,
}

const REVIEW: &str = "SELECT r.id, r.form_id, r.guild_id, r.number, r.user_id, r.status, r.answers,
    r.submitted_at, r.decided_by, r.reason, r.review_msg, r.review_channel, r.ticket_number, r.ticket_note,
    f.name, f.kind, f.body
    FROM form_responses r JOIN forms f ON f.id = r.form_id";

/// A response of this server.
pub async fn review(pool: &PgPool, guild: i64, id: i64) -> Result<Option<Review>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{REVIEW} WHERE r.id = $1 AND r.guild_id = $2"
    )))
    .bind(id)
    .bind(guild)
    .fetch_optional(pool)
    .await?)
}

/// The response whose review post is this message of this server. A button id names the response
/// too, and both must agree, so a forged id cannot reach another server's response or another post.
pub async fn review_at(pool: &PgPool, guild: i64, id: i64, message: i64) -> Result<Option<Review>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{REVIEW} WHERE r.id = $1 AND r.guild_id = $2 AND r.review_msg = $3"
    )))
    .bind(id)
    .bind(guild)
    .bind(message)
    .fetch_optional(pool)
    .await?)
}

/// Where the review post is. Message 0 (with no channel): no post will come, a summary line or a
/// channel Brim cannot post in stands for it.
pub async fn set_review_msg(
    pool: &PgPool,
    id: i64,
    channel: Option<i64>,
    message: i64,
) -> Result<()> {
    sqlx::query("UPDATE form_responses SET review_msg = $3, review_channel = $2 WHERE id = $1")
        .bind(id)
        .bind(channel)
        .bind(message)
        .execute(pool)
        .await?;
    Ok(())
}

/// Responses of a form that wait for their review post, counting up to `SUMMARY_ABOVE + 1`.
pub async fn backlog(pool: &PgPool, form: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM form_responses
           WHERE form_id = $1 AND review_msg IS NULL LIMIT $2) w",
    )
    .bind(form)
    .bind(SUMMARY_ABOVE + 1)
    .fetch_one(pool)
    .await?)
}

/// Marks every response of the form that waits for a post as covered by one summary line and
/// returns their ids. Two jobs at once cannot both get rows, so one summary is posted.
pub async fn take_backlog(pool: &PgPool, form: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "UPDATE form_responses SET review_msg = 0 WHERE form_id = $1 AND review_msg IS NULL
         RETURNING id",
    )
    .bind(form)
    .fetch_all(pool)
    .await?)
}

/// The summary line of [`take_backlog`] did not go out: its responses wait for a post again.
pub async fn give_backlog_back(pool: &PgPool, ids: &[i64]) -> Result<()> {
    sqlx::query(
        "UPDATE form_responses SET review_msg = NULL WHERE id = ANY($1) AND review_msg = 0",
    )
    .bind(ids)
    .execute(pool)
    .await?;
    Ok(())
}

/// The ticket opened for a response (a second open finds it), or why none was opened.
pub async fn set_ticket(
    pool: &PgPool,
    id: i64,
    number: Option<i32>,
    note: Option<&str>,
) -> Result<()> {
    sqlx::query("UPDATE form_responses SET ticket_number = $2, ticket_note = $3 WHERE id = $1")
        .bind(id)
        .bind(number)
        .bind(note)
        .execute(pool)
        .await?;
    Ok(())
}

/// One button of a panel: the form it opens and how it looks. The label is the form's name and
/// the emoji none until the owner sets them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Btn {
    pub form: i64,
    pub label: String,
    /// A Brim emoji tag (`{e:name}`) or one typed emoji.
    pub emoji: String,
    /// The website button Brim adds when the form is on the website: its text (empty: "<form> on
    /// the website") and emoji.
    pub web_label: String,
    pub web_emoji: String,
}

/// The page of a form on the website, when the dashboard has an address (`DASHBOARD_URL`).
pub fn web_link(guild: i64, form: i64) -> Option<String> {
    let base = std::env::var("DASHBOARD_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())?;
    Some(format!(
        "{}/#/form/{guild}/{form}",
        base.trim_end_matches('/')
    ))
}

/// The website button of a form: a link button with the panel's text and emoji.
pub fn web_button(name: &str, link: &str, b: &Btn) -> Value {
    let label = Some(b.web_label.trim())
        .filter(|l| !l.is_empty())
        .map_or_else(|| format!("{name} on the website"), String::from);
    let mut j =
        serde_json::json!({"type": 2, "style": 5, "label": clip(&label, MAX_LABEL), "url": link});
    if let Some(e) = brim_logging::emoji::button_json(b.web_emoji.trim()) {
        j["emoji"] = e;
    }
    j
}

/// A saved panel. `message_id` is the post in `channel_id`, once it is posted.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct Panel {
    pub id: i64,
    pub channel_id: Option<i64>,
    pub message_id: Option<i64>,
    pub message: Json<Vec<Btn>>,
}

pub async fn panels(pool: &PgPool, guild: i64) -> Result<Vec<Panel>> {
    Ok(sqlx::query_as(
        "SELECT id, channel_id, message_id, message FROM form_panels WHERE guild_id = $1 ORDER BY id",
    )
    .bind(guild)
    .fetch_all(pool)
    .await?)
}

pub async fn panel(pool: &PgPool, guild: i64, id: i64) -> Result<Option<Panel>> {
    Ok(sqlx::query_as(
        "SELECT id, channel_id, message_id, message FROM form_panels WHERE id = $1 AND guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .fetch_optional(pool)
    .await?)
}

/// Saves the buttons of a panel (a new one when `id` is none) after the checks, or says which
/// check failed. Every form must be of this server.
pub async fn save_panel(
    pool: &PgPool,
    guild: i64,
    id: Option<i64>,
    buttons: &[Btn],
) -> Result<Result<i64, String>> {
    if buttons.is_empty() {
        return Ok(Err("Pick at least one form.".into()));
    }
    if buttons.len() > MAX_BUTTONS {
        return Ok(Err(format!("A panel has at most {MAX_BUTTONS} buttons.")));
    }
    let mut seen = std::collections::HashSet::new();
    for b in buttons {
        if !seen.insert(b.form) {
            return Ok(Err("A form is on the panel twice.".into()));
        }
        if [&b.label, &b.emoji, &b.web_label, &b.web_emoji]
            .iter()
            .any(|t| long(t, MAX_LABEL))
        {
            return Ok(Err(format!(
                "A button text is longer than {MAX_LABEL} characters."
            )));
        }
    }
    let ids: Vec<i64> = buttons.iter().map(|b| b.form).collect();
    let known: i64 =
        sqlx::query_scalar("SELECT count(*) FROM forms WHERE guild_id = $1 AND id = ANY($2)")
            .bind(guild)
            .bind(&ids)
            .fetch_one(pool)
            .await?;
    if known != ids.len() as i64 {
        return Ok(Err("A form of the panel does not exist anymore.".into()));
    }
    // A form on the website adds its website button: Discord takes 25 buttons in all.
    let web: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM forms WHERE guild_id = $1 AND id = ANY($2) AND body->'ways'->>'web' = 'true'",
    )
    .bind(guild)
    .bind(&ids)
    .fetch_one(pool)
    .await?;
    if buttons.len() as i64 + web > MAX_BUTTONS as i64 {
        return Ok(Err(format!(
            "A panel has at most {MAX_BUTTONS} buttons, website buttons included."
        )));
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('form_panels:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let id = match id {
        Some(id) => {
            let done = sqlx::query(
                "UPDATE form_panels SET forms = $3, message = $4 WHERE id = $1 AND guild_id = $2",
            )
            .bind(id)
            .bind(guild)
            .bind(&ids)
            .bind(Json(buttons))
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() == 0 {
                return Ok(Err("This panel does not exist anymore.".into()));
            }
            id
        }
        None => {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM form_panels WHERE guild_id = $1")
                .bind(guild)
                .fetch_one(&mut *tx)
                .await?;
            if n >= MAX_PANELS {
                return Ok(Err(format!(
                    "This server has {n} panels. The limit is {MAX_PANELS}."
                )));
            }
            sqlx::query_scalar(
                "INSERT INTO form_panels (guild_id, forms, message) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(guild)
            .bind(&ids)
            .bind(Json(buttons))
            .fetch_one(&mut *tx)
            .await?
        }
    };
    tx.commit().await?;
    Ok(Ok(id))
}

/// Where the panel is posted now.
pub async fn record_post(
    pool: &PgPool,
    guild: i64,
    id: i64,
    channel: i64,
    message: i64,
) -> Result<()> {
    sqlx::query(
        "UPDATE form_panels SET channel_id = $3, message_id = $4 WHERE id = $1 AND guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .bind(channel)
    .bind(message)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes a panel; its old post is the caller's to take down. False: no such panel here.
pub async fn delete_panel(pool: &PgPool, guild: i64, id: i64) -> Result<bool> {
    let r = sqlx::query("DELETE FROM form_panels WHERE id = $1 AND guild_id = $2")
        .bind(id)
        .bind(guild)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// Whether `message` is a posted panel of this server with a button for `form` (or the form's own
/// panel in its channel, or a copy of a saved message with an Open a form button): a button id of
/// any other message, or of a panel that no longer offers the form, is refused.
pub async fn on_panel(pool: &PgPool, guild: i64, message: i64, form: i64) -> Result<bool> {
    let own: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM form_panels
           WHERE message_id = $1 AND guild_id = $2 AND $3 = ANY (forms))
         OR EXISTS (SELECT 1 FROM forms WHERE id = $3 AND guild_id = $2 AND channel_panel = $1)",
    )
    .bind(message)
    .bind(guild)
    .bind(form)
    .fetch_one(pool)
    .await?;
    Ok(own || crate::msgaction::sent_with(pool, guild, message, &format!("form:{form}")).await?)
}

/// The panel message: the `form.panel` entry (`look` is the server's edited copy) with the forms
/// that have a description listed as `{fm_forms}`, and one button per form in the order of the panel,
/// each followed by its website button when `links` has the form's page. `forms` gives each button's
/// form name and description. The button ids are the ones the bot reads. At most 25 buttons.
pub fn panel_message(
    buttons: &[Btn],
    forms: &[(String, String)],
    links: &[Option<String>],
    look: Option<&Value>,
) -> Value {
    use serde_json::json;
    let text: Vec<String> = forms
        .iter()
        .filter(|(_, d)| !d.is_empty())
        .map(|(n, d)| format!("**{n}**\n{d}"))
        .collect();
    let vars = [("forms", text.join("\n\n"))];
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut m = brim_logging::botmsg::render("form.panel", look, &vars);
    // An edited version with only text has no embed: the default one.
    if m["embeds"].as_array().is_none_or(Vec::is_empty) {
        m = brim_logging::botmsg::render("form.panel", None, &vars);
    }
    brim_logging::emoji::fill_embeds(&mut m);
    // Form buttons come first: website buttons use only the room the form buttons leave.
    let shown = buttons.len().min(forms.len()).min(MAX_BUTTONS);
    let mut room = MAX_BUTTONS - shown;
    let buttons: Vec<Value> = buttons
        .iter()
        .zip(forms)
        .take(shown)
        .enumerate()
        .flat_map(|(n, (b, (name, _)))| {
            let label = Some(b.label.trim())
                .filter(|l| !l.is_empty())
                .unwrap_or(name);
            let mut j = json!({"type": 2, "style": 1, "label": clip(label, MAX_LABEL),
                "custom_id": format!("{OPEN_ID}{}", b.form)});
            if let Some(e) = brim_logging::emoji::button_json(b.emoji.trim()) {
                j["emoji"] = e;
            }
            let web = links
                .get(n)
                .cloned()
                .flatten()
                .filter(|_| room > 0)
                .map(|l| {
                    room -= 1;
                    web_button(name, &l, b)
                });
            std::iter::once(j).chain(web)
        })
        .collect();
    let rows: Vec<Value> = buttons
        .chunks(5)
        .map(|r| json!({"type": 1, "components": r}))
        .collect();
    json!({
        "content": m["content"],
        "embeds": m["embeds"].clone(),
        "components": rows,
        "allowed_mentions": {"parse": []},
    })
}

/// The start of a panel button's custom id; the form's id follows.
pub const OPEN_ID: &str = "fm:o:";

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn button(label: &str, id: &str, style: u8, emoji: &str) -> serde_json::Value {
    let mut b = serde_json::json!({"type": 2, "style": style, "label": label, "custom_id": id});
    if let Some(e) = brim_logging::emoji::button_json(emoji) {
        b["emoji"] = e;
    }
    b
}

/// Continue and Cancel under "page saved". The bot sends this row and the dashboard draws it.
pub fn page_buttons(form: i64, page: usize, hash: &str) -> serde_json::Value {
    serde_json::json!({"type": 1, "components": [
        button("Continue", &format!("fm:n:{form}:{page}:{hash}"), 1, "{e:approve}"),
        button("Cancel", &format!("fm:x:{form}"), 2, "{e:deny}"),
    ]})
}

/// The Withdraw button under the member's own answer to an application.
pub fn withdraw_button(form: i64) -> serde_json::Value {
    serde_json::json!({"type": 1, "components": [
        button("Withdraw", &format!("fm:w:{form}"), 4, "{e:close}"),
    ]})
}

/// The buttons under a review post: Accept and Deny while an application waits, and Open ticket
/// (or a link to the ticket made) when tickets are on and the member is known. None when empty.
/// The bot sends this row and the dashboard draws it, so a preview never depends on the bot.
pub fn review_buttons(
    id: i64,
    decide: bool,
    ticket: Option<(i32, Option<&str>)>,
    can_open: bool,
) -> Option<serde_json::Value> {
    let mut b = vec![];
    if decide {
        b.push(button("Accept", &format!("fm:a:{id}"), 3, "{e:approve}"));
        b.push(button("Deny", &format!("fm:d:{id}"), 4, "{e:deny}"));
    }
    match ticket {
        Some((n, Some(url))) => {
            let mut l = button(&format!("Ticket #{n}"), "", 5, "{e:ticket}");
            l.as_object_mut()?.remove("custom_id");
            l["url"] = url.into();
            b.push(l);
        }
        _ if can_open => b.push(button(
            "Open ticket",
            &format!("fm:t:{id}"),
            2,
            "{e:ticket}",
        )),
        _ => {}
    }
    (!b.is_empty()).then(|| serde_json::json!({"type": 1, "components": b}))
}
