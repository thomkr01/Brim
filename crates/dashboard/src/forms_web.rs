//! Forms on the website: the member logs in with Discord, sees the whole form on one page and
//! sends it. The rules are the forms engine's (`brim_core::forms`): `can_start` before the page
//! shows the questions and `submit` for the send, the same as the pop-up and the DM. A banned or
//! quarantined person may answer only a form whose switch "Banned and quarantined people may
//! answer" is on, with the appeal page's limits.
use crate::{auth::Sess, ApiError, AppState};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::{
    forms::{self as store, Body, NotSent, QKind, Sent, Submission, Via},
    giveaways::Facts,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use twilight_model::id::{marker::RoleMarker, Id};

type Res = Result<Json<Value>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/form/mine", get(mine))
        .route("/api/form/{guild}/{form}", get(page).post(send))
        .route("/api/form/{guild}/{form}/withdraw", post(withdraw))
        .route("/api/form/{guild}/{form}/members", get(members))
}

/// The appeal page's per-account limit (burst 10, 10 a minute): every look reads Discord with
/// Brim's token, so no account can make Brim ask about many servers.
fn limit(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if brim_core::ratelimit::take(
        &st.rate,
        &format!("appeal:{}", s.user_id),
        10.0,
        10.0 / 60.0,
    ) {
        Ok(())
    } else {
        Err(ApiError::TooMany(
            "too many looks at forms: try again in a minute".into(),
        ))
    }
}

/// How the person stands in the server, from one Discord read (and one ban read for someone who
/// is not in it, only on a form that lets banned people answer).
enum Standing {
    Member {
        roles: Vec<Id<RoleMarker>>,
        joined_ms: Option<i64>,
        timed_out: bool,
    },
    Banned,
    Outside,
}

async fn standing(st: &AppState, guild: i64, user: i64, body: &Body) -> Result<Standing, ApiError> {
    let m = st
        .discord
        .call(
            Method::GET,
            &format!("/guilds/{guild}/members/{user}"),
            None,
        )
        .await;
    match m {
        Ok(m) => {
            let roles = m["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str()?.parse().ok())
                .filter_map(Id::new_checked)
                .collect();
            let time = |k: &str| {
                m[k].as_str()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            };
            Ok(Standing::Member {
                roles,
                joined_ms: time("joined_at").map(|t| t.timestamp_millis()),
                timed_out: time("communication_disabled_until")
                    .is_some_and(|t| t > chrono::Utc::now()),
            })
        }
        Err(e) if !crate::discord::not_found(&e) => Err(e.into()),
        Err(_) if !body.outcasts => Ok(Standing::Outside),
        Err(_) => match st
            .discord
            .call(Method::GET, &format!("/guilds/{guild}/bans/{user}"), None)
            .await
        {
            Ok(_) => Ok(Standing::Banned),
            Err(e) if crate::discord::not_found(&e) => Ok(Standing::Outside),
            Err(e) => Err(e.into()),
        },
    }
}

/// The facts the form's rules read, with Brim's own records. A banned person counts as quarantined:
/// kept out by the server, which only the form's switch lets past.
async fn facts<'a>(
    st: &AppState,
    guild: i64,
    user: i64,
    s: &'a Standing,
) -> Result<Facts<'a>, ApiError> {
    let (roles, joined_ms, timed_out): (&[Id<RoleMarker>], _, _) = match s {
        Standing::Member {
            roles,
            joined_ms,
            timed_out,
        } => (roles, *joined_ms, *timed_out),
        _ => (&[], None, false),
    };
    let (quarantined, flagged, raid_joiner) =
        brim_core::giveaways::flags(&st.db, guild, user, joined_ms).await?;
    let (_, cfg) = crate::store::current(&st.db, guild).await?;
    let verify = brim_automod::join::verify_roles_of(&cfg);
    let unverified = crate::overview::on(&cfg, "verification")
        && !verify.is_empty()
        && !roles
            .iter()
            .any(|r| verify.iter().any(|v| v.as_str() == Some(&r.to_string())));
    Ok(Facts {
        user: user as u64,
        roles,
        bot: false,
        quarantined: quarantined || matches!(s, Standing::Banned),
        flagged,
        timed_out,
        raid_joiner,
        unverified,
        joined_ms,
        now_ms: chrono::Utc::now().timestamp_millis(),
    })
}

/// A form that is on the website, or NotFound: nobody learns about a form that is not.
async fn web_form(st: &AppState, guild: i64, form: i64) -> Result<store::Form, ApiError> {
    store::get(&st.db, guild, form)
        .await?
        .filter(|f| f.body.ways.web)
        .ok_or(ApiError::NotFound)
}

/// The banned or quarantined person's limits: the appeals blacklist of the server and one waiting
/// answer at a time.
async fn outcast_block(
    st: &AppState,
    guild: i64,
    form: i64,
    user: i64,
) -> Result<Option<&'static str>, ApiError> {
    let listed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM appeal_blacklist WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(guild)
    .bind(user)
    .fetch_one(&st.db)
    .await?;
    if listed {
        return Ok(Some("You can no longer answer forms of this server."));
    }
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM form_responses WHERE form_id = $1 AND user_id = $2
           AND status IN ('open', 'collected') AND submitted_at > now() - interval '1 day')",
    )
    .bind(form)
    .bind(user)
    .fetch_one(&st.db)
    .await?;
    Ok(waiting.then_some("You already sent this form. Wait for an answer, or try again tomorrow."))
}

/// The server's name and icon, only for someone the form lets in.
async fn server(st: &AppState, guild: i64) -> Value {
    st.discord
        .memo_get(format!("/guilds/{guild}"))
        .await
        .ok()
        .flatten()
        .map_or(
            Value::Null,
            |g| json!({"name": g["name"], "icon": g["icon"]}),
        )
}

/// The choices of the role and channel questions: the server's roles a member could hold (not
/// @everyone, not bot roles), and the text channels this person can see.
async fn picks(
    st: &AppState,
    guild: i64,
    body: &Body,
    s: &Standing,
    user: i64,
) -> Result<Value, ApiError> {
    let has = |k: QKind| body.questions.iter().any(|q| q.kind == k);
    let (want_roles, want_channels) = (has(QKind::Role), has(QKind::Channel));
    if !want_roles && !want_channels {
        return Ok(json!({}));
    }
    let roles = st
        .discord
        .memo_get(format!("/guilds/{guild}/roles"))
        .await?
        .unwrap_or_default();
    let channels = if want_channels {
        st.discord
            .memo_get(format!("/guilds/{guild}/channels"))
            .await?
            .unwrap_or_default()
    } else {
        json!([])
    };
    let img = brim_core::push::live::live_image(guild, &roles, &channels);
    let mut role_list: Vec<_> = img
        .roles
        .iter()
        .filter(|r| r.id != guild as u64 && !r.managed)
        .collect();
    role_list.sort_by_key(|r| std::cmp::Reverse(r.position));
    // A banned person counts as @everyone only: an old member overwrite no longer applies.
    let (held, member): (Vec<u64>, _) = match s {
        Standing::Member { roles, .. } => {
            (roles.iter().map(|r| r.get()).collect(), Some(user as u64))
        }
        _ => (vec![], None),
    };
    const VIEW: u64 = 1 << 10;
    let channel_list: Vec<Value> = img
        .channels
        .iter()
        .filter(|c| c.kind == 0 || c.kind == 5)
        .filter(|c| {
            brim_antinuke::reach::perms_in(c, &img.roles, guild as u64, &held, member) & VIEW != 0
        })
        .map(|c| json!([c.id.to_string(), format!("#{}", c.name)]))
        .collect();
    Ok(json!({
        "roles": if want_roles { role_list.iter().map(|r| json!([r.id.to_string(), format!("@{}", r.name)])).collect::<Vec<_>>() } else { vec![] },
        "channels": channel_list,
    }))
}

/// The answers of a waiting application as (question, answer) lines, with the names of the
/// members, roles and channels it picked. Questions the form no longer has are left out.
async fn sent_answers(
    st: &AppState,
    guild: i64,
    body: &Body,
    answers: &Map<String, Value>,
) -> Result<Vec<[String; 2]>, ApiError> {
    let picked = |k: QKind| {
        body.questions
            .iter()
            .any(|q| q.kind == k && answers.get(&q.id).is_some_and(|a| !a.is_null()))
    };
    let img = if picked(QKind::Role) || picked(QKind::Channel) {
        let roles = st
            .discord
            .memo_get(format!("/guilds/{guild}/roles"))
            .await?
            .unwrap_or_default();
        let channels = st
            .discord
            .memo_get(format!("/guilds/{guild}/channels"))
            .await?
            .unwrap_or_default();
        Some(brim_core::push::live::live_image(guild, &roles, &channels))
    } else {
        None
    };
    let mut out = vec![];
    for q in body.questions.iter().filter(|q| q.kind != QKind::Text) {
        let Some(a) = answers.get(&q.id).filter(|a| !a.is_null()) else {
            continue;
        };
        let ids: Vec<&str> = a
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut names = vec![];
        for id in &ids {
            let n: u64 = id.parse().unwrap_or(0);
            let name = match (q.kind, &img) {
                (QKind::Role, Some(i)) => i
                    .roles
                    .iter()
                    .find(|r| r.id == n)
                    .map(|r| format!("@{}", r.name)),
                (QKind::Channel, Some(i)) => i
                    .channels
                    .iter()
                    .find(|c| c.id == n)
                    .map(|c| format!("#{}", c.name)),
                (QKind::Member, _) => {
                    st.discord
                        .memo_get(format!("/users/{n}"))
                        .await?
                        .and_then(|u| {
                            u["global_name"]
                                .as_str()
                                .or(u["username"].as_str())
                                .map(|s| format!("@{s}"))
                        })
                }
                _ => Some(id.to_string()),
            };
            names.push(name.unwrap_or_else(|| id.to_string()));
        }
        let text = if ids.is_empty() {
            a.as_str().unwrap_or_default().to_string()
        } else {
            names.join(", ")
        };
        out.push([q.title.clone(), text]);
    }
    Ok(out)
}

/// The page: the form's questions when the person may answer now, else why not; and their
/// answer that waits, with Withdraw.
async fn page(State(st): State<AppState>, s: Sess, Path((guild, form)): Path<(i64, i64)>) -> Res {
    limit(&st, &s)?;
    let f = web_form(&st, guild, form).await?;
    let who = standing(&st, guild, s.user_id, &f.body).await?;
    if matches!(who, Standing::Outside) {
        return Ok(Json(json!({"state": "outside"})));
    }
    let facts = facts(&st, guild, s.user_id, &who).await?;
    // Only the logged-in person's own application, by their Discord user id.
    let waiting = store::waiting(&st.db, guild, form, s.user_id).await?;
    let sent = match &waiting {
        Some(a) => sent_answers(&st, guild, &f.body, a).await?,
        None => vec![],
    };
    let head = json!({"name": f.name, "description": f.description, "kind": f.kind, "server": server(&st, guild).await,
        "waits": waiting.is_some(), "sent": sent});
    let mut out = match store::can_start(&st.db, (guild, form), &facts, Via::Web).await? {
        Err(e) => json!({"state": "refused", "text": e.text()}),
        Ok((_, body)) => {
            let block = if facts.quarantined {
                outcast_block(&st, guild, form, s.user_id).await?
            } else {
                None
            };
            match block {
                Some(t) => json!({"state": "refused", "text": t}),
                None => json!({"state": "open", "questions": body.questions, "seen": body.hash(),
                    "anonymous": body.anonymous, "picks": picks(&st, guild, &body, &who, s.user_id).await?}),
            }
        }
    };
    if let (Some(o), Some(h)) = (out.as_object_mut(), head.as_object()) {
        o.extend(h.clone());
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Answers {
    answers: Map<String, Value>,
    seen: String,
}

/// Send: the same checks as the page, then the one `submit`. A refusal is the member's text.
async fn send(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, form)): Path<(i64, i64)>,
    Json(b): Json<Answers>,
) -> Res {
    limit(&st, &s)?;
    let f = web_form(&st, guild, form).await?;
    let who = standing(&st, guild, s.user_id, &f.body).await?;
    if matches!(who, Standing::Outside) {
        return Err(ApiError::Forbidden(
            "you must be in the server to answer this form",
        ));
    }
    let facts = facts(&st, guild, s.user_id, &who).await?;
    if facts.quarantined {
        if let Some(t) = outcast_block(&st, guild, form, s.user_id).await? {
            return Err(ApiError::BadRequest(t.into()));
        }
    }
    let sub = Submission {
        guild,
        form,
        facts: &facts,
        answers: &b.answers,
        via: Via::Web,
        seen: &b.seen,
        started_at: None,
    };
    match store::submit(&st.db, &sub).await? {
        Ok(Sent::New { number, .. }) => Ok(Json(json!({"number": number, "edited": false}))),
        Ok(Sent::Edited { number, .. }) => Ok(Json(json!({"number": number, "edited": true}))),
        Err(NotSent::Busy) => Err(ApiError::TooMany(NotSent::Busy.text())),
        // Discord time tags mean nothing on a web page.
        Err(e) => Err(ApiError::BadRequest(plain(&e))),
    }
}

/// A refusal's text with a Discord time tag (`<t:123:R>`) written as a date.
fn plain(e: &NotSent) -> String {
    let t = match e {
        NotSent::NotYet(t) => Some(format!(
            "This form opens {}.",
            t.format("%Y-%m-%d %H:%M UTC")
        )),
        NotSent::Cooldown(t) => Some(format!(
            "You can answer again {}.",
            t.format("%Y-%m-%d %H:%M UTC")
        )),
        _ => None,
    };
    t.unwrap_or_else(|| e.text())
}

/// The member's Withdraw of their waiting application.
async fn withdraw(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, form)): Path<(i64, i64)>,
) -> Res {
    web_form(&st, guild, form).await?;
    if !store::withdraw(&st.db, guild, form, s.user_id).await? {
        return Err(ApiError::BadRequest(
            "Nothing waits to be withdrawn.".into(),
        ));
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}

/// Member search of a member question: only on a form with one, only for a member of the server,
/// within the per-account limit. At most 10 names.
async fn members(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, form)): Path<(i64, i64)>,
    Query(q): Query<Search>,
) -> Res {
    limit(&st, &s)?;
    let f = web_form(&st, guild, form).await?;
    if !f.body.questions.iter().any(|q| q.kind == QKind::Member) || q.q.trim().is_empty() {
        return Ok(Json(json!([])));
    }
    // The same checks as the page: only a member the form lets in may search the members.
    let who = standing(&st, guild, s.user_id, &f.body).await?;
    if !matches!(who, Standing::Member { .. }) {
        return Err(ApiError::NotFound);
    }
    let facts = facts(&st, guild, s.user_id, &who).await?;
    if store::can_start(&st.db, (guild, form), &facts, Via::Web)
        .await?
        .is_err()
        || (facts.quarantined && outcast_block(&st, guild, form, s.user_id).await?.is_some())
    {
        return Err(ApiError::NotFound);
    }
    let query: String = q.q.trim().chars().take(32).collect();
    let path = format!(
        "/guilds/{guild}/members/search?limit=10&query={}",
        crate::discord::urlencode(&query)
    );
    let found = st.discord.call(Method::GET, &path, None).await?;
    let list: Vec<Value> = found
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["user"]["bot"] != true)
        .map(|m| {
            let name = m["nick"]
                .as_str()
                .or(m["user"]["global_name"].as_str())
                .or(m["user"]["username"].as_str());
            json!({"id": m["user"]["id"], "name": name})
        })
        .collect();
    Ok(Json(Value::Array(list)))
}

/// The servers where Brim's own records say this person is banned or quarantined, with the forms
/// there that let them answer. A list of candidates: the form page checks each pick with Discord.
async fn mine(State(st): State<AppState>, s: Sess) -> Res {
    limit(&st, &s)?;
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT f.guild_id, f.id, f.name FROM forms f
         WHERE f.open AND (f.body->'ways'->>'web') = 'true' AND (f.body->>'outcasts') = 'true'
           AND f.guild_id IN (
             SELECT guild_id FROM cases WHERE user_id = $1 AND active AND kind IN ('ban', 'tempban')
             UNION SELECT guild_id FROM quarantines WHERE user_id = $1)
         ORDER BY f.guild_id, f.id LIMIT 50",
    )
    .bind(s.user_id)
    .fetch_all(&st.db)
    .await?;
    let mut out: Vec<Value> = vec![];
    for (guild, id, name) in rows {
        if out
            .last()
            .is_none_or(|g| g["id"] != json!(guild.to_string()))
        {
            out.push(
                json!({"id": guild.to_string(), "server": server(&st, guild).await, "forms": []}),
            );
        }
        if let Some(l) = out.last_mut().and_then(|g| g["forms"].as_array_mut()) {
            l.push(json!({"id": id, "name": name}));
        }
    }
    Ok(Json(Value::Array(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing can verify a member while Server Joins is off, so no form calls them unverified.
    #[tokio::test]
    async fn no_member_is_unverified_while_server_joins_is_off() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_953_300_000).await else {
            return;
        };
        let member = Standing::Member {
            roles: vec![],
            joined_ms: None,
            timed_out: false,
        };
        for module in [true, false] {
            sqlx::query("delete from guild_config where guild_id = $1")
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
            let config = json!({"modules": {"server_joins": module}, "verification": {"enabled": true, "roles": ["1"]}});
            sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
                .bind(g)
                .bind(config)
                .execute(&st.db)
                .await
                .unwrap();
            assert_eq!(
                facts(&st, g, 851, &member).await.unwrap().unverified,
                module
            );
        }
        sqlx::query("delete from guild_config where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
