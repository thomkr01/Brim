//! Auto Setup as a background run: one run per server at a time (a row in `auto_setup_runs`,
//! migration 4235), the step it is on and each step's result saved as it goes, a Stop that ends it
//! at the next step, and a wait while Brim protects the server (protection first). The page asks
//! the run's state every second. The roles and channels each run made are kept, so a later run
//! changes only what Brim made (owner decision 2026-12-09, question 10).
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    channel_access,
    sections::{self, Setup},
    store, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/guilds/{guild}/wizard/auto-setup",
            get(state).post(start),
        )
        .route("/api/guilds/{guild}/wizard/auto-setup/stop", post(stop))
}

/// The steps in the order they run; the page lists these names.
pub const STEPS: [&str; 7] = [
    "Roles",
    "Logs",
    "Staff channels",
    "Information",
    "Verification channel",
    "Quarantine",
    "Member-only channels",
];

/// A run that has not moved for this long was cut off (a dashboard restart): a new one may start.
const STALE: &str = "15 minutes";
/// How long a run waits for Brim to end a protection before it stops.
const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// The roles and channels Auto Setup made in this server, over every run, and in the run now
/// going on. Only these does a run recolour, hoist, re-order or move.
#[derive(Default)]
pub(crate) struct Made {
    pub roles: HashSet<String>,
    pub channels: HashSet<String>,
}

pub(crate) async fn made(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<Made> {
    let v: Option<Value> =
        sqlx::query_scalar("SELECT made FROM auto_setup_runs WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    let v = v.unwrap_or_default();
    let ids = |k: &str| -> HashSet<String> {
        v[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    let now = crate::discord::touched_now();
    let mut m = Made {
        roles: ids("roles"),
        channels: ids("channels"),
    };
    m.roles.extend(now.made_roles.iter().map(u64::to_string));
    m.channels
        .extend(now.made_channels.iter().map(u64::to_string));
    Ok(m)
}

async fn state(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let row: Option<(String, i32, Value, Option<String>, bool)> = sqlx::query_as(
        "SELECT CASE WHEN state IN ('running', 'waiting') AND updated_at < now() - $2::interval
                     THEN 'cut' ELSE state END, step, steps, note, stop
           FROM auto_setup_runs WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(STALE)
    .fetch_optional(&st.db)
    .await?;
    let (state, step, steps, note, stop) =
        row.unwrap_or(("none".into(), 0, json!([]), None, false));
    Ok(Json(json!({
        "names": STEPS, "state": state, "step": step, "steps": steps, "note": note, "stopping": stop,
    })))
}

async fn stop(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    sqlx::query(
        "UPDATE auto_setup_runs SET stop = true WHERE guild_id = $1 AND state IN ('running', 'waiting')",
    )
    .bind(guild)
    .execute(&st.db)
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// Starts a run. Without an answer about the channels outside a category it first counts them:
/// when there are any, it answers `ask_loose` and starts nothing, so the page can ask (question 10:
/// "ask before moving your loose channels").
async fn start(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, true).await?;
    crate::discord_edit::not_on(&st, guild).await?;
    sections::not_protecting(&st, guild).await?;
    let (cur, config) = store::current(&st.db, guild).await?;
    if cur != b.expected_version {
        return Err(ApiError::Conflict(cur));
    }
    if b.member_name
        .as_deref()
        .is_some_and(|n| n.trim().chars().count() > 100)
    {
        return Err(ApiError::BadRequest(
            "the Member role name is longer than 100 characters".into(),
        ));
    }
    if b.move_loose.is_none() {
        let n = channel_access::loose(&st, guild, &config).await?;
        if n > 0 {
            return Ok(Json(json!({"ask_loose": n})));
        }
    }
    // The one lock: a second press or tab starts no second run.
    let run: i64 = rand::random();
    let claimed: Option<i64> = sqlx::query_scalar(
        "INSERT INTO auto_setup_runs (guild_id, run, state, step, steps, note, stop, started_by, updated_at)
         VALUES ($1, $4, 'running', 0, '[]', NULL, false, $2, now())
         ON CONFLICT (guild_id) DO UPDATE SET run = $4, state = 'running', step = 0, steps = '[]', note = NULL,
             stop = false, started_by = $2, updated_at = now()
         WHERE auto_setup_runs.state NOT IN ('running', 'waiting')
            OR auto_setup_runs.updated_at < now() - $3::interval
         RETURNING guild_id",
    )
    .bind(guild)
    .bind(s.user_id)
    .bind(STALE)
    .bind(run)
    .fetch_optional(&st.db)
    .await?;
    if claimed.is_none() {
        return Err(ApiError::Busy("Auto Setup is already running"));
    }
    // Its own task: a closed tab does not cut the run off half-way.
    tokio::spawn(async move {
        let mut r = Run {
            st: &st,
            s: &s,
            guild,
            run,
            step: 0,
            notes: vec![],
            held: None,
        };
        // Protection first also inside a step: a Discord write fails while the flag is set.
        let halt = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let beat = tokio::spawn(heartbeat(st.clone(), guild, run, halt.clone()));
        let (out, touched) =
            crate::discord::recording(crate::discord::halting(halt, r.go(b))).await;
        beat.abort();
        r.end(out, &touched).await;
    });
    Ok(Json(json!({"started": true})))
}

/// While a run goes on: keeps its row fresh (a long step is not taken for a cut-off run) and sets
/// `halt` while Brim protects the server, so the step's next Discord write fails and the run ends.
async fn heartbeat(
    st: AppState,
    guild: i64,
    run: i64,
    halt: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let mut tick = 0u32;
    loop {
        let why = brim_core::protect::why(&st.db, guild).await.ok().flatten();
        let was = halt.swap(why.is_some(), std::sync::atomic::Ordering::SeqCst);
        if tick.is_multiple_of(20) || was != why.is_some() {
            let note = why.map(brim_core::protect::refusal);
            let _ = sqlx::query(
                "UPDATE auto_setup_runs SET updated_at = now(),
                     state = CASE WHEN $3 THEN 'waiting' ELSE 'running' END,
                     note = CASE WHEN $3 THEN $4 ELSE NULL END
                 WHERE guild_id = $1 AND run = $2 AND state IN ('running', 'waiting')",
            )
            .bind(guild)
            .bind(run)
            .bind(note.is_some())
            .bind(note)
            .execute(&st.db)
            .await;
        }
        tick = tick.wrapping_add(1);
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

enum Next {
    Go,
    Stop,
}

struct Run<'a> {
    st: &'a AppState,
    s: &'a Sess,
    guild: i64,
    /// This run's id in its row.
    run: i64,
    /// The step now running.
    step: usize,
    /// (step, what needs the owner) of the steps done.
    notes: Vec<(usize, Option<String>)>,
    /// The golden channel's setup lock, held until the save.
    held: Option<sections::Held>,
}

impl Run<'_> {
    /// Goes to step `i`: saves the step done and the one now running; waits while Brim protects
    /// the server; `Stop` when the owner pressed Stop.
    async fn next(&mut self, i: usize) -> Result<Next, ApiError> {
        self.step = i;
        let since = std::time::Instant::now();
        loop {
            let stop: Option<bool> = sqlx::query_scalar(
                "SELECT stop FROM auto_setup_runs WHERE guild_id = $1 AND run = $2",
            )
            .bind(self.guild)
            .bind(self.run)
            .fetch_optional(&self.st.db)
            .await?;
            // No row of its own: a newer run took it, so this one ends here.
            if stop != Some(false) {
                return Ok(Next::Stop);
            }
            let why = brim_core::protect::why(&self.st.db, self.guild).await?;
            let (state, note) = match &why {
                Some(w) => ("waiting", Some(brim_core::protect::refusal(*w))),
                None => ("running", None),
            };
            sqlx::query(
                "UPDATE auto_setup_runs SET state = $2, step = $3, steps = $4, note = $5, updated_at = now()
                 WHERE guild_id = $1 AND run = $6",
            )
            .bind(self.guild)
            .bind(state)
            .bind(i as i32)
            .bind(self.results(None))
            .bind(&note)
            .bind(self.run)
            .execute(&self.st.db)
            .await?;
            if why.is_none() {
                return Ok(Next::Go);
            }
            // From step 2 on the run holds the draft lock: it does not wait with it.
            if i > 0 {
                return Err(ApiError::BadRequest(crate::discord::HALTED.into()));
            }
            if since.elapsed() > WAIT_MAX {
                return Err(ApiError::BadRequest(
                    "Brim was protecting the server for 30 minutes. Run Auto Setup again later"
                        .into(),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    }

    fn done(&mut self, note: Option<String>) {
        self.notes.push((self.step, note));
    }

    /// One entry per step: `{"step", "ok", "note"}`; `failed` marks the running step.
    fn results(&self, failed: Option<&str>) -> Value {
        let mut out: Vec<Value> = self
            .notes
            .iter()
            .map(|(i, n)| json!({"step": STEPS[*i], "ok": n.is_none(), "note": n}))
            .collect();
        if let Some(why) = failed {
            out.push(json!({"step": STEPS[self.step], "ok": false, "failed": true, "note": why}));
        }
        Value::Array(out)
    }

    async fn go(&mut self, b: Setup) -> Result<bool, ApiError> {
        let (st, guild) = (self.st, self.guild);
        let name = b
            .member_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty());
        // Roles.
        if let Next::Stop = self.next(0).await? {
            return Ok(true);
        }
        let (_, mut config) = store::current(&st.db, guild).await?;
        let start = config.clone();
        turn_on(&mut config, "protection");
        let role = sections::quarantine_role(st, guild, &config).await?;
        config["antinuke"]["quarantine_role"] = json!(role);
        let staff = sections::staff_setup(st, guild, self.s).await?;
        sections::member_role_named(st, guild, &mut config, name).await?;
        // Best effort: the setup goes on, and Overview offers the Fix again.
        let display = sections::show_bot(st, guild, &config)
            .await
            .inspect_err(|e| tracing::warn!(?e, guild, "showing Brim separately failed"))
            .ok();
        let mine = made(&st.db, guild).await?.roles;
        let roles_stay =
            sections::order_roles(st, guild, &staff, &config, display.as_deref(), &mine).await;
        self.done(roles_stay.map(|why| {
            format!("The staff roles were not put above the other roles: {why}. Run Auto Setup again later.")
        }));
        // Every step after this one saves what it set, also when Stop is pressed.
        let mut moves = vec![];
        let held = crate::channels::hold_shared(st, guild).await?;
        let staff_ids = match sections::staff_ids(st, guild, &staff).await {
            Ok(ids) => ids,
            Err(e) => {
                crate::channels::release_pushes(held).await;
                return Err(e);
            }
        };
        let stopped = self
            .channels(&b, &mut config, &staff, &staff_ids, &mut moves)
            .await;
        let stopped = match stopped {
            Ok(s) => s,
            Err(e) => {
                if let Some(h) = self.held.take() {
                    h.done().await;
                }
                crate::channels::release_pushes(held).await;
                return Err(e);
            }
        };
        let saved = self.save(&start, config).await;
        if let Some(h) = self.held.take() {
            h.done().await;
        }
        let config = match saved {
            Ok(c) => c,
            Err(e) => {
                crate::channels::release_pushes(held).await;
                return Err(e);
            }
        };
        let after = async {
            if stopped {
                return Ok(true);
            }
            // Quarantine.
            if let Next::Stop = self.next(5).await? {
                return Ok(true);
            }
            let quarantine = sections::quarantine_channels(st, guild, &role, &config).await;
            self.done(match quarantine {
                Some(0) => None,
                Some(n) => Some(format!("{n} channels did not get the quarantine role. {MANAGE}")),
                None => Some("Brim could not list the channels. Run Auto Setup again.".into()),
            });
            // After the commit that stores Information: the bot's keeper then leaves it there.
            let catch = match channel_access::move_catch(st, guild, &config, &mut moves).await {
                Ok(why) => why,
                Err(e) => {
                    tracing::warn!(?e, guild, "making the golden channel verified-only failed");
                    Some("Discord did not answer in time. Wait a minute, then run Auto Setup again".into())
                }
            };
            let moved = channel_access::send_moves(st, guild, std::mem::take(&mut moves)).await;
            let mut info = vec![];
            if !moved {
                info.push("Discord refused moving some channels into place. A category holds at most 50 channels: make room, then run Auto Setup again.".to_string());
            }
            if let Some(why) = catch {
                info.push(format!(
                    "The golden channel is still visible to members without a role: {why}."
                ));
            }
            if !info.is_empty() {
                self.note_on(3, info.join(" "));
            }
            // Member-only channels.
            if let Next::Stop = self.next(6).await? {
                return Ok(true);
            }
            let access = sections::open_channels(st, guild, &config, &staff_ids).await;
            self.done(match (access["failed"].as_u64(), access["skipped"].as_str()) {
                (Some(0), _) | (None, None) => None,
                (Some(n), _) => Some(format!(
                    "{n} channels did not get the Member-only permissions. {MANAGE}"
                )),
                (None, Some(why)) => Some(format!(
                    "Not changed: {why}. Fix that, then run Auto Setup again or use the fix in Overview."
                )),
            });
            Ok::<_, ApiError>(false)
        }
        .await;
        crate::channels::release_pushes(held).await;
        after
    }

    /// Adds `note` to step `i`'s result.
    fn note_on(&mut self, i: usize, note: String) {
        if let Some((_, n)) = self.notes.iter_mut().find(|(s, _)| *s == i) {
            *n = Some(match n.take() {
                Some(old) => format!("{old} {note}"),
                None => note,
            });
        }
    }

    /// The channel steps before the save; true when Stop was pressed.
    async fn channels(
        &mut self,
        b: &Setup,
        config: &mut Value,
        staff: &sections::StaffRoles,
        staff_ids: &[u64],
        moves: &mut Vec<Value>,
    ) -> Result<bool, ApiError> {
        let (st, guild) = (self.st, self.guild);
        // Logs.
        if let Next::Stop = self.next(1).await? {
            return Ok(true);
        }
        sections::setup_logs(st, guild, config, b.logs.clone()).await?;
        turn_on(config, "logging");
        self.done(None);
        // Staff channels.
        if let Next::Stop = self.next(2).await? {
            return Ok(true);
        }
        let custom = b.logs.is_some();
        let pick = |on: bool, keys: &[&str]| -> Vec<u64> {
            keys.iter()
                .filter(|_| on)
                .filter_map(|k| staff.of(k)?.parse().ok())
                .collect()
        };
        let chats = [
            (
                "admin-chat",
                pick(
                    custom && b.admin_chat,
                    &["owner", "trusted_admin", "Admins"],
                ),
            ),
            ("owner-chat", pick(custom && b.owner_chat, &["owner"])),
        ];
        channel_access::staff_chats(st, guild, config, chats).await?;
        let mut lounge = None;
        if !custom || b.staff_chat {
            // Best effort: a refused voice channel must not stop the setup half-way.
            if let Err(e) = channel_access::staff_lounge(st, guild, config).await {
                tracing::warn!(?e, guild, "making the staff chat and voice channels failed");
                lounge = Some("The staff chat and voice channels could not be made. Check that Brim may make channels, then run Auto Setup again.".to_string());
            }
        }
        // After the chats: they may make the Staff category.
        channel_access::staff_access(st, guild, config, staff_ids).await?;
        self.done(lounge);
        // Information, with the golden channel at its bottom.
        if let Next::Stop = self.next(3).await? {
            return Ok(true);
        }
        channel_access::information(st, guild, config, staff_ids, moves).await?;
        if b.move_loose == Some(true) {
            channel_access::sort_loose(st, guild, config, moves).await?;
        }
        if let Err(e) = sections::ticket_log_to_logs(st, guild, config, moves).await {
            tracing::warn!(?e, guild, "moving the ticket log into Logs failed");
        }
        // One that lives or is turned off stays as it is; a deleted one is made again.
        let golden = match sections::catch_missing(st, guild, config, b.golden).await? {
            false => None,
            true => {
                let held = sections::catch_lock(st, guild).await?;
                match sections::make_catch(st, guild, config).await {
                    Ok(()) => {
                        // Until the save: a second setup must not make a second channel.
                        self.held = Some(held);
                        None
                    }
                    Err(ApiError::BadRequest(why)) => {
                        held.done().await;
                        Some(format!("The golden channel was not made: {why}."))
                    }
                    Err(e) => {
                        held.done().await;
                        return Err(e);
                    }
                }
            }
        };
        self.done(golden);
        // Verification channel.
        if let Next::Stop = self.next(4).await? {
            return Ok(true);
        }
        channel_access::verification_first(config, moves);
        let failed = channel_access::verify_access(st, guild, config)
            .await
            .unwrap_or(1);
        self.done(
            (failed > 0)
                .then(|| format!("Verified members still see the verification channel. {MANAGE}")),
        );
        Ok(false)
    }

    /// Saves what the steps set onto the newest config (a save made meanwhile is kept), with its
    /// History line, and marks setup done.
    async fn save(&self, start: &Value, config: Value) -> Result<Value, ApiError> {
        let (st, guild) = (self.st, self.guild);
        // A permit taken away during the run saves nothing.
        api::require(st, self.s, guild, Level::Admin, false).await?;
        let mut tx = st.db.begin().await?;
        let (now, mut latest) = store::locked(&mut tx, guild).await?;
        sections::put_changes(&mut latest, start, &config);
        let version = store::commit(&mut tx, guild, now, &latest, self.s.user_id).await?;
        sections::mark_setup_done(&mut *tx, guild, self.s.user_id).await?;
        tx.commit().await?;
        api::log_by(st, self.s, guild, &latest, Some(version), "ran auto-setup").await;
        Ok(latest)
    }

    /// Saves how the run ended, and what it made, and takes Brim's changes into the layout.
    async fn end(&self, out: Result<bool, ApiError>, t: &crate::discord::Touched) {
        let (state, steps, note) = match out {
            Ok(false) => ("done", self.results(None), None),
            Ok(true) => (
                "stopped",
                self.results(None),
                Some("Stopped. What was made so far stays and is saved.".to_string()),
            ),
            Err(e) => {
                let why = match &e {
                    ApiError::Internal(x) if x.to_string() == crate::discord::HALTED => {
                        crate::discord::HALTED.to_string()
                    }
                    _ => e.said(),
                };
                let steps = self.results(Some(&why));
                ("failed", steps, Some(why))
            }
        };
        let ids = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>();
        let r = sqlx::query(
            "UPDATE auto_setup_runs SET state = $2, steps = $3, note = $4, stop = false, updated_at = now(),
                 made = jsonb_build_object(
                   'roles', (SELECT coalesce(jsonb_agg(DISTINCT x), '[]') FROM jsonb_array_elements(coalesce(made->'roles', '[]') || $5) x),
                   'channels', (SELECT coalesce(jsonb_agg(DISTINCT x), '[]') FROM jsonb_array_elements(coalesce(made->'channels', '[]') || $6) x))
             WHERE guild_id = $1 AND run = $7",
        )
        .bind(self.guild)
        .bind(state)
        .bind(steps)
        .bind(note)
        .bind(json!(ids(&t.made_roles)))
        .bind(json!(ids(&t.made_channels)))
        .bind(self.run)
        .execute(&self.st.db)
        .await;
        if let Err(e) = r {
            tracing::warn!(
                guild = self.guild,
                "saving the end of Auto Setup failed: {e}"
            );
        }
        crate::layout::record_own(self.st, self.guild, self.s.user_id, "Auto Setup", t).await;
    }
}

const MANAGE: &str =
    "Discord refused or was limiting requests. Wait a minute, then run Auto Setup again.";

/// The modules Auto Setup sets up go on, also where they were turned off: Protection, and Logging
/// once its channels are there. Its start asks the bar of the module switch (Trusted Admin with 2FA).
fn turn_on(config: &mut Value, module: &str) {
    if config["modules"][module] == false {
        config["modules"][module] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn auto_setup_turns_its_modules_on() {
        use serde_json::json;
        let mut off =
            json!({"modules": {"protection": false, "logging": false, "community": false}});
        super::turn_on(&mut off, "protection");
        super::turn_on(&mut off, "logging");
        assert_eq!(
            off["modules"],
            json!({"protection": true, "logging": true, "community": false})
        );
        // Missing is on already: nothing is written.
        let mut fresh = json!({});
        super::turn_on(&mut fresh, "logging");
        assert_eq!(fresh, json!({}));
    }

    use super::*;

    /// A channel outside a category makes the run ask first; a run going on blocks a second one; a
    /// run that stopped moving (a restart) shows as cut off.
    #[tokio::test]
    async fn one_run_at_a_time_and_loose_channels_are_asked_first() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_950_000_000).await else {
            return;
        };
        let app = axum::Router::new().fallback(|uri: axum::http::Uri| async move {
            match uri.path().rsplit('/').next() {
                Some("channels") => {
                    r#"[{"id": "5", "type": 0, "name": "chat", "position": 0, "permission_overwrites": []}]"#
                }
                _ => "[]",
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let wipe = |st: AppState| async move {
            for q in [
                "delete from guild_config where guild_id = $1",
                "delete from auto_setup_runs where guild_id = $1",
            ] {
                sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
            }
        };
        wipe(st.clone()).await;
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, '{}')")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let body = |loose: Option<bool>| {
            Json(
                serde_json::from_value::<Setup>(
                    json!({"expected_version": 1, "move_loose": loose}),
                )
                .unwrap(),
            )
        };
        let r = start(State(st.clone()), s.clone(), Path(g), body(None))
            .await
            .unwrap();
        assert_eq!(r.0, json!({"ask_loose": 1}));
        sqlx::query(
            "insert into auto_setup_runs (guild_id, state, started_by) values ($1, 'running', 7)",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = start(State(st.clone()), s.clone(), Path(g), body(Some(false))).await;
        assert!(matches!(r, Err(ApiError::Busy(_))));
        let _ = stop(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        let r = state(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        assert_eq!(
            (r.0["state"].clone(), r.0["stopping"].clone()),
            (json!("running"), json!(true))
        );
        assert_eq!(r.0["names"][0], "Roles");
        sqlx::query(
            "update auto_setup_runs set updated_at = now() - interval '1 hour' where guild_id = $1",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = state(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        assert_eq!(r.0["state"], "cut");
        wipe(st).await;
    }
}
