//! Whole setup runs against the strict mock Discord (`tests/e2e/strict/`).
use super::*;
use crate::strict_discord::{Call, Strict};
use brim_core::setup_run;
use std::sync::{atomic::AtomicU8, Mutex};

struct World {
    d: Strict,
    st: AppState,
    s: Sess,
    g: i64,
    /// What the bot does, one of `BOT_*`.
    bot: Arc<AtomicU8>,
}

const BOT_WORKS: u8 = 0;
const BOT_AWAY: u8 = 1;
const BOT_REFUSED: u8 = 2;
const BOT_NO_BUTTON: u8 = 3;
/// It posts the button and has no time for the members.
const BOT_BUSY: u8 = 4;
/// Discord refuses it one member.
const BOT_MISSES: u8 = 5;
const BOT_SAW_RAID: u8 = 9;

/// The bot's part of a run, as its jobs do it: gives the verification roles to everyone here and
/// notes how far it is, and posts the Verify button.
async fn bot(st: AppState, g: i64, how: std::sync::Weak<AtomicU8>) {
    use brim_core::verify_pass::{note, whole, KIND};
    let run = |q: &'static str| sqlx::query(q).bind(g);
    while how.strong_count() > 0 {
        *way_in::TURNS.lock().unwrap().entry(g).or_insert(0) += 1;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let q = "select kind from scheduled_jobs where guild_id = $1";
        let jobs: Vec<String> = sqlx::query_scalar(q)
            .bind(g)
            .fetch_all(&st.db)
            .await
            .unwrap();
        // Read after the jobs: a job asked for under a new order is never done by the old one.
        let Some(how) = how.upgrade().map(|h| h.load(SeqCst)) else {
            break;
        };
        for kind in [setup_run::FOLLOW, KIND] {
            if how == BOT_AWAY
                || (how == BOT_BUSY && kind == KIND)
                || !jobs.iter().any(|j| j == kind)
            {
                continue;
            }
            // Taken before the work: one that is asked for meanwhile is another job.
            run("delete from scheduled_jobs where guild_id = $1 and kind = $2")
                .bind(kind)
                .execute(&st.db)
                .await
                .unwrap();
            let (_, c) = store::current(&st.db, g).await.unwrap();
            let did = match (kind, how) {
                (KIND, BOT_REFUSED) => run("update verify_started set refused = 'no', refused_at = now() where guild_id = $1"),
                (KIND, _) => {
                    let roles = brim_automod::join::verify_roles_of(&c).iter();
                    let roles = roles.map(|r| r.as_str().unwrap().parse().unwrap());
                    let roles: Vec<i64> = roles.collect();
                    let missed = usize::from(how == BOT_MISSES);
                    note(&st.db, g, 1, missed, Some(2)).await.unwrap();
                    let raiders = 2 * usize::from(how == BOT_SAW_RAID);
                    brim_core::verify_pass::note_raiders(&st.db, g, raiders)
                        .await
                        .unwrap();
                    whole(&st.db, g, &roles).await.unwrap();
                    run("update verify_started set granted = true, roles = pass_roles where guild_id = $1")
                }
                (_, BOT_NO_BUTTON) => run("select $1"),
                _ => {
                    // With verification off only for a channel that a run or a Fix asked for.
                    let asked = "select verify_panel = 0 from config_handled where guild_id = $1";
                    let asked: Option<Option<bool>> = sqlx::query_scalar(asked)
                        .bind(g)
                        .fetch_optional(&st.db)
                        .await
                        .unwrap();
                    let may = asked.flatten() == Some(true) || c["verification"]["enabled"] == true;
                    let ch = c["verification"]["channel"].as_str().filter(|_| may);
                    // Nobody asks, or it answered already: it leaves its note alone, as the bot does.
                    let Some(ch) = ch.and_then(|c| c.parse::<i64>().ok()) else {
                        continue;
                    };
                    run("insert into config_handled (guild_id, verify_panel) values ($1, $2) on conflict (guild_id) do update set verify_panel = $2").bind(ch)
                }
            };
            did.execute(&st.db).await.unwrap();
        }
    }
}

/// What the page sends for 1-click on a server that saved nothing.
fn one_click() -> Value {
    json!({"move_loose": false, "discord": true, "skip_above": true, "chosen": {}, "set": [
        ["verification.enabled", true], ["verification.mode", "Button"], ["verification.on_fail", "Kick"],
        ["antinuke.enabled", true], ["joingate.enabled", true], ["tickets.enabled", true],
        ["voice.enabled", true], ["greetings.enabled", true], ["backups.enabled", true],
        ["panic.executors", 2],
    ]})
}

impl World {
    /// `world` as [`Strict::start_with`] takes it, without its guild and owner. `n` is of one test
    /// alone: a new world clears what the server of that number had. From 100 to 199 they are of
    /// [`a_run_cut_at_any_call_goes_on_and_makes_nothing_twice`].
    async fn new(n: i64, world: Value) -> Option<World> {
        World::on(n, world, None).await
    }

    /// [`World::new`] with the connections `db` of another world that has ended.
    async fn on(n: i64, mut world: Value, db: Option<sqlx::PgPool>) -> Option<World> {
        static USED: Mutex<Vec<i64>> = Mutex::new(vec![]);
        let again = {
            let mut used = USED.lock().unwrap();
            let again = used.contains(&n);
            used.push(n);
            again
        };
        assert!(!again, "two tests use world {n}");
        let g = 4_390_000_000 + n;
        world["guild"] = json!(g);
        world["owner"] = json!(7);
        let d = Strict::start_with(world).await;
        let (mut st, mut s) = crate::speed_tests::state_on(d.api.clone(), db).await?;
        st.discord.client_id = "1".into();
        s.stepped_up = true;
        s.step_up_guild = Some(g);
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        for t in [
            "auto_setup_runs",
            "guild_config",
            "scheduled_jobs",
            "guild_left",
            "verify_started",
            "config_handled",
        ] {
            let q = sqlx::AssertSqlSafe(format!("delete from {t} where guild_id = $1"));
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
        let how = Arc::new(AtomicU8::new(BOT_WORKS));
        way_in::TURNS.lock().unwrap().entry(g).or_insert(0);
        tokio::spawn(bot(st.clone(), g, Arc::downgrade(&how)));
        Some(World {
            d,
            st,
            s,
            g,
            bot: how,
        })
    }

    async fn version(&self) -> i32 {
        store::current(&self.st.db, self.g).await.unwrap().0
    }

    async fn config(&self) -> Value {
        store::current(&self.st.db, self.g).await.unwrap().1
    }

    async fn start(&self, mut body: Value) -> Result<Value, ApiError> {
        body["expected_version"] = json!(self.version().await);
        let b = serde_json::from_value(body).unwrap();
        let r = start(
            State(self.st.clone()),
            self.s.clone(),
            Path(self.g),
            Json(b),
        )
        .await;
        r.map(|j| j.0)
    }

    async fn check(&self, mut body: Value) -> Value {
        body["expected_version"] = json!(self.version().await);
        let b = serde_json::from_value(body).unwrap();
        let r = check(
            State(self.st.clone()),
            self.s.clone(),
            Path(self.g),
            Json(b),
        )
        .await;
        r.unwrap().0
    }

    /// The rows of the Overview.
    async fn overview(&self) -> Vec<Value> {
        crate::ops::forget_reads(&self.st, self.g);
        let r = crate::ops::score(State(self.st.clone()), self.s.clone(), Path(self.g)).await;
        r.unwrap().0["rows"].as_array().unwrap().clone()
    }

    /// The Overview rows with a fault, by id.
    async fn rows(&self) -> Vec<String> {
        let mut l = self.overview().await;
        l.retain(|r| r["severity"] != "ok" && r["severity"] != "info");
        // About the machine Brim runs on, not about the server.
        l.retain(|r| r["id"] != "db_backup_offsite");
        l.iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    }

    async fn state(&self) -> Value {
        let r = state(State(self.st.clone()), self.s.clone(), Path(self.g)).await;
        r.unwrap().0
    }

    async fn ended(&self) -> Value {
        for _ in 0..1200 {
            let v = self.state().await;
            if !["running", "waiting", "cut"].contains(&v["state"].as_str().unwrap()) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run did not end: {}", self.state().await);
    }

    /// Starts a run and waits for its end.
    async fn run(&self, body: Value) -> Value {
        // The start names its run as the state does, so the page knows whose result it shows.
        let started = self.start(body).await.unwrap();
        assert_eq!(started["started"], true);
        let end = self.ended().await;
        assert!(started["began"].is_string() && started["began"] == end["began"]);
        end
    }

    async fn writes(&self) -> Vec<Call> {
        let mut c = self.d.calls().await;
        c.retain(|c| c.method != "GET");
        c
    }

    /// The names of the roles, highest first, with their permissions.
    async fn ranked(&self) -> Vec<(String, String)> {
        let s = self.d.state().await;
        let mut l: Vec<(i64, u64, &Value)> = s["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let id = r["id"].as_str().unwrap().parse().unwrap();
                (-r["position"].as_i64().unwrap(), id, r)
            })
            .collect();
        l.sort_by_key(|x| (x.0, x.1));
        let text = |v: &Value| v.as_str().unwrap().to_string();
        l.iter()
            .map(|x| (text(&x.2["name"]), text(&x.2["permissions"])))
            .collect()
    }

    async fn names(&self, kind: &str) -> Vec<String> {
        let s = self.d.state().await;
        // Discord made Brim's managed role, which has the name of its colour role.
        let l = s[kind]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["managed"] != true);
        let mut l: Vec<String> = l.map(|x| x["name"].as_str().unwrap().to_string()).collect();
        l.sort();
        l
    }

    /// No role or channel is there twice.
    async fn nothing_twice(&self) {
        for kind in ["roles", "channels"] {
            let l = self.names(kind).await;
            let mut one = l.clone();
            one.dedup();
            assert_eq!(l, one, "{kind}");
        }
    }

    fn channel<'a>(&self, state: &'a Value, name: &str) -> &'a Value {
        let l = state["channels"].as_array().unwrap();
        l.iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no channel {name}"))
    }
}

/// The calls by kind, as `POST /guilds/*/roles`.
fn kinds(calls: &[Call]) -> BTreeMap<String, usize> {
    let mut n = BTreeMap::new();
    for c in calls {
        let id = |x: &str| {
            if x.parse::<u64>().is_ok() {
                "*".into()
            } else {
                x.to_string()
            }
        };
        let p: Vec<String> = c.path.split('/').map(id).collect();
        *n.entry(format!("{} {}", c.method, p.join("/")))
            .or_insert(0) += 1;
    }
    n
}

fn all_ok(v: &Value) {
    assert_eq!(v["state"], "done", "{v:#}");
    let steps = v["steps"].as_array().unwrap();
    assert_eq!(steps.len(), STEPS.len(), "{v:#}");
    assert!(steps.iter().all(|s| s["ok"] == true), "{v:#}");
    assert_eq!(v["left"], json!([]), "{v:#}");
}

/// A server nobody ever sorted: every step works, the roles stand in the right order with the right
/// permissions with no order call, and each thing is made in one call.
#[tokio::test]
async fn a_new_server_is_set_up_with_few_calls() {
    let Some(w) = World::new(1, json!({"world": "new"})).await else {
        return;
    };
    let v = w.run(one_click()).await;
    let calls = w.d.calls().await;
    all_ok(&v);
    let refused: Vec<_> = calls
        .iter()
        .filter(|c| c.status.is_none_or(|s| s >= 400))
        .collect();
    assert!(refused.is_empty(), "{refused:#?}");
    // What @everyone had, without Mention @everyone and what is for Admins (Create Expressions and
    // Create Events).
    let safe = "1799872721571393";
    let want = [
        ("Brim", "8"),
        ("Quarantine", "0"),
        ("Brim", "0"),
        ("Owner", "131072"),
        ("Trusted Admin", "131072"),
        ("Admins", "131072"),
        ("Moderators", "131072"),
        ("Member", safe),
        ("@everyone", "0"),
    ];
    let have = w.ranked().await;
    let have: Vec<(&str, &str)> = have.iter().map(|x| (&*x.0, &*x.1)).collect();
    assert_eq!(have[..want.len()], want, "{have:?}");
    let n = kinds(&calls);
    let of = |k: &str| n.get(k).copied().unwrap_or(0);
    assert_eq!(of("PATCH /guilds/*/roles"), 0, "no order call");
    assert_eq!(
        of("PUT /channels/*/permissions/*"),
        0,
        "each channel in one call"
    );
    assert_eq!(of("PATCH /guilds/*"), 1);
    // Brim greets in the System Messages channel, so Discord's own join line goes off there.
    let flags = &w.d.state().await["info"]["system_channel_flags"];
    assert_eq!(flags.as_u64().unwrap_or(0) & 1, 1, "{flags}");
    // Before the plan it was 129 calls for less (no verification channel): one read of all, then one
    // call for each thing made or changed.
    // Without the reads of the server itself, which come from this test: it asks the state all the time.
    // Discord answers ten reads of the channel list in a minute, for the bot and the dashboard.
    // One read at the start, and one that shows whether the channels followed their category.
    assert_eq!(of("GET /guilds/*/channels"), 2, "{n:#?}");
    let all = calls.len() - of("GET /guilds/*");
    assert!(all <= CEILING, "{all} calls: {n:#?}");
    let writes = calls.iter().filter(|c| c.method != "GET").count();
    assert!(writes <= 30, "{writes} writes: {n:#?}");
    // The verification channel has its final shape and place, and verification is on with it.
    let (s, c) = (w.d.state().await, w.config().await);
    let verify = w.channel(&s, "verification");
    assert_eq!(c["verification"]["channel"], verify["id"]);
    assert_eq!(c["verification"]["enabled"], true);
    let member = &c["lockdown"]["main_roles"][0];
    let hides = |c: &Value, who: &Value| {
        c["permission_overwrites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| {
                o["id"] == *who && o["deny"].as_str().unwrap().parse::<u64>().unwrap() & 1024 != 0
            })
    };
    let everyone = json!(w.g.to_string());
    assert!(hides(verify, member) && !hides(verify, &everyone));
    assert!(
        hides(w.channel(&s, "general"), &everyone),
        "only for members"
    );
    let on: Vec<&str> = v["on"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    for sec in [
        "verification",
        "antinuke",
        "tickets",
        "voice",
        "catch",
        "logging",
    ] {
        assert!(on.contains(&sec), "{sec} in {on:?}");
    }
    // One save with the ids of Discord, and one that turns verification on once its button is there.
    assert_eq!(w.version().await, 2);
    assert!(!c.to_string().contains("\"90000000000"), "{c}");
    // What a run made is known, and nothing it kept for a restart stays.
    let row: (Value, Option<Value>, Option<Value>, Option<Value>) = sqlx::query_as(
        "select made, choices, plan, progress from auto_setup_runs where guild_id = $1",
    )
    .bind(w.g)
    .fetch_one(&w.st.db)
    .await
    .unwrap();
    assert_eq!(row.0["roles"].as_array().unwrap().len(), 7);
    assert_eq!((row.1, row.2, row.3), (None, None, None));

    // Panic mode puts the newest backup back, so one with the setup in it is taken now.
    let backups =
        "select count(*) from scheduled_jobs where guild_id = $1 and kind = 'backup_create'";
    let backups: i64 = sqlx::query_scalar(backups)
        .bind(w.g)
        .fetch_one(&w.st.db)
        .await
        .unwrap();
    assert_eq!(backups, 1);
    let by: Value = sqlx::query_scalar(
        "select payload from scheduled_jobs where guild_id = $1 and kind = 'backup_create'",
    )
    .bind(w.g)
    .fetch_one(&w.st.db)
    .await
    .unwrap();
    assert_eq!(
        by,
        json!({"setup": true}),
        "nobody's own, so it is not refused to a Trusted Admin"
    );

    // Again: nothing to do, so nothing is written and there is no new version.
    w.d.clear_calls().await;
    let v = w.run(one_click()).await;
    all_ok(&v);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
    assert_eq!(w.version().await, 2);
    // Nor does it read the members: the saved roles are Brim's own.
    assert_eq!(kinds(&w.d.calls().await).get("GET /guilds/*/members"), None);
}

/// The Overview rows that may be left after 1-click setup on a new server: only the owner can ask
/// for 2FA and make a rescue key, and the bot itself moves the permits (this test has none).
const REMAINS: [&str; 3] = ["mfa", "rescue_none", "permits_not_moved"];

const CEILING: usize = 36;

/// Discord's limits only make a run slower: held for longer than a page load waits, and few calls
/// at a time.
#[tokio::test]
async fn a_run_waits_as_long_as_discord_says() {
    let Some(w) = World::new(2, json!({"world": "new"})).await else {
        return;
    };
    w.d.limit(json!([
        {"routes": ["POST /guilds/*/channels"], "limit": 0, "per": 17},
        {"routes": ["*"], "limit": 2, "per": 0.4},
    ]))
    .await;
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    let mut waited = 0;
    let v = loop {
        let v = w.state().await;
        waited = waited.max(v["wait_until"].as_i64().unwrap_or(0));
        if v["state"] != "running" {
            break v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    all_ok(&v);
    assert!(waited > 0, "the page is told until when");
    assert_eq!(v["wait_until"], Value::Null);
    w.nothing_twice().await;
}

/// Goes on with a run that was cut off (the test ages its row).
async fn resume(w: &World) {
    for _ in 0..50 {
        sqlx::query("update auto_setup_runs set updated_at = now() - interval '90 seconds' where guild_id = $1 and state = 'running'")
            .bind(w.g)
            .execute(&w.st.db)
            .await
            .unwrap();
        if go_on_once(&w.st, Some(w.g)).await.unwrap() > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no run to go on with");
}

/// Cut at each write in turn, just when Discord did it and before the run knows: gone on, it ends
/// well and nothing is there twice.
#[tokio::test]
async fn a_run_cut_at_any_call_goes_on_and_makes_nothing_twice() {
    let Some(w) = World::new(3, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let writes: Vec<String> = w.writes().await.iter().map(|c| c.method.clone()).collect();
    let want = (w.names("roles").await, w.names("channels").await);
    // Four at a time, and each world that ended gives its connections to the next: a pool for every
    // world takes all that the database has, and other tests then wait for one in vain.
    let mut free = vec![w.st.db.clone()];
    for _ in 0..3 {
        let st = crate::speed_tests::state(w.d.api.clone()).await;
        free.push(st.unwrap().0.db);
    }
    let mut all = tokio::task::JoinSet::new();
    for i in 0..writes.len() {
        let nth = writes[..=i].iter().filter(|m| **m == writes[i]).count();
        let fault = json!([{"routes": format!("{} *", writes[i]), "nth": nth, "delay": 1.5}]);
        if free.is_empty() {
            free.push(all.join_next().await.unwrap().unwrap());
        }
        all.spawn(cut_at(i, fault, want.clone(), free.pop().unwrap()));
    }
    while let Some(r) = all.join_next().await {
        r.unwrap();
    }
}

async fn cut_at(
    i: usize,
    fault: Value,
    want: (Vec<String>, Vec<String>),
    db: sqlx::PgPool,
) -> sqlx::PgPool {
    let world = json!({"world": "new"});
    let w = World::on(100 + i as i64, world, Some(db)).await.unwrap();
    w.d.fault(fault).await;
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    while w.writes().await.len() <= i {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The first run finds that the row has another owner, and writes nothing more.
    resume(&w).await;
    let v = w.ended().await;
    assert_eq!(v["state"], "done", "cut at write {i}: {v:#}");
    assert_eq!(v["left"], json!([]), "cut at write {i}");
    let have = (w.names("roles").await, w.names("channels").await);
    assert_eq!(have, want, "cut at write {i}");
    assert_eq!(
        w.version().await,
        2,
        "nothing saved twice, cut at write {i}"
    );
    let made: Value = sqlx::query_scalar("select made from auto_setup_runs where guild_id = $1")
        .bind(w.g)
        .fetch_one(&w.st.db)
        .await
        .unwrap();
    assert_eq!(
        made["roles"].as_array().unwrap().len(),
        7,
        "cut at write {i}"
    );
    w.st.db.clone()
}

/// The database refuses the write that says the settings are saved: nothing was saved then, so the
/// end of the run saves them.
#[tokio::test]
async fn a_refused_progress_write_does_not_count_as_saved() {
    let Some(w) = World::new(90, json!({"world": "new"})).await else {
        return;
    };
    let g = w.g;
    let ddl = |q: String| {
        let db = w.st.db.clone();
        async move {
            sqlx::raw_sql(sqlx::AssertSqlSafe(q))
                .execute(&db)
                .await
                .unwrap();
        }
    };
    let drop = format!(
        "drop trigger if exists refuse_{g} on auto_setup_runs;
         drop function if exists refuse_{g}; drop sequence if exists refuse_{g}_n"
    );
    ddl(drop.clone()).await;
    ddl(format!(
        "create sequence refuse_{g}_n;
         create function refuse_{g}() returns trigger language plpgsql as $$ begin
           if nextval('refuse_{g}_n') = 1 then raise exception 'refused'; end if;
           return new; end $$;
         create trigger refuse_{g} before update on auto_setup_runs for each row
           when (new.guild_id = {g} and new.progress->>'saved' = 'true')
           execute function refuse_{g}()"
    ))
    .await;
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    let v = w.ended().await;
    ddl(drop).await;
    // Verification goes on later in the run, so it stays off; the rest is saved.
    assert_eq!(v["state"], "failed", "{v:#}");
    assert_eq!(w.config().await["antinuke"]["enabled"], true, "{v:#}");
}

/// A server with roles and channels of its own: the roles above Brim's are said before the first
/// change, and the setup goes on when the person knows; what the owner made stays as it is.
#[tokio::test]
async fn a_used_server_keeps_its_own_things() {
    let Some(w) = World::new(4, json!({"world": "used"})).await else {
        return;
    };
    let mut b = one_click();
    b["skip_above"] = json!(false);
    b["move_loose"] = Value::Null;
    let r = w.start(b.clone()).await.unwrap();
    assert_eq!(r["blocks"][0]["kind"], "place", "{r:#}");
    assert_eq!(r["blocks"][0]["may_skip"], true);
    assert!(r["blocks"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Head Admin"));
    let c = w.check(b.clone()).await;
    assert_eq!(c["blocks"][0]["kind"], "place", "{c:#}");
    b["skip_above"] = json!(true);
    let r = w.start(b.clone()).await.unwrap();
    assert_eq!(r, json!({"ask_loose": 2}), "announcements and off-topic");
    assert!(w.writes().await.is_empty() && w.version().await == 0);
    let before = w.d.state().await;
    b["move_loose"] = json!(true);
    // Three numbers are free under Brim's role, for more roles than that.
    all_ok(&w.run(b.clone()).await);
    let calls = w.d.calls().await;
    let sorts = kinds(&calls).get("PATCH /guilds/*/roles").copied();
    assert_eq!(sorts, Some(1), "one order call");
    let refused: Vec<_> = calls
        .iter()
        .filter(|c| c.status.is_none_or(|s| s >= 400))
        .collect();
    assert!(refused.is_empty(), "{refused:#?}");
    let after = w.d.state().await;
    for name in ["Moderator", "VIP", "Admin", "Head Admin"] {
        let of = |s: &Value| {
            let r = s["roles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == name)
                .unwrap()
                .clone();
            (r["permissions"].clone(), r["color"].clone())
        };
        assert_eq!(of(&before), of(&after), "{name}");
    }
    let ranked = w.ranked().await;
    let at = |n: &str| {
        ranked
            .iter()
            .rposition(|x| x.0 == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    let order = [
        "Quarantine",
        "Owner",
        "Trusted Admin",
        "Admins",
        "Moderators",
    ];
    assert!(order.windows(2).all(|p| at(p[0]) < at(p[1])), "{ranked:?}");
    assert!(ranked[at("Quarantine") + 1].0 == "Brim", "{ranked:?}");
    let off = w.channel(&after, "off-topic");
    assert_eq!(off["parent_id"], w.channel(&after, "Text Channels")["id"]);
    w.d.clear_calls().await;
    all_ok(&w.run(b).await);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
}

/// The Member role of an older setup copied the permissions of @everyone. Brim made it, so it is
/// repaired; one with such permissions that the owner made is never taken or changed.
#[tokio::test]
async fn only_brims_own_member_role_is_repaired() {
    let Some(w) = World::new(5, json!({"world": "new"})).await else {
        return;
    };
    let g = w.g;
    let path = format!("/guilds/{g}/roles");
    let made = w.d.as_owner("POST", &path, json!({"name": "Member"})).await;
    all_ok(&w.run(one_click()).await);
    let own = w.config().await["lockdown"]["main_roles"][0].clone();
    assert_ne!(own, made["id"], "the owner's role is not taken");
    let edit = format!("{path}/{}", own.as_str().unwrap());
    w.d.as_owner("PATCH", &edit, json!({"permissions": made["permissions"]}))
        .await;
    all_ok(&w.run(one_click()).await);
    let roles = w.d.state().await["roles"].clone();
    let perms = |id: &Value| {
        let l = roles.as_array().unwrap();
        l.iter().find(|r| r["id"] == *id).unwrap()["permissions"].clone()
    };
    let num = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    // Only Mention @everyone goes, which every member had: without it the role is not dangerous now
    // that @everyone does not have it any more.
    let copied = num(&made["permissions"]);
    assert_eq!(
        num(&perms(&made["id"])),
        copied & !brim_antinuke::MENTION_EVERYONE
    );
    assert_eq!(num(&perms(&own)) & brim_antinuke::DANGEROUS_PERMS, 0);
}

/// Without the permissions it needs, near Discord's limits: said before the first change.
#[tokio::test]
async fn what_cannot_work_is_said_before_the_first_change() {
    let Some(w) = World::new(6, json!({"world": "no_admin"})).await else {
        return;
    };
    let r = w.start(one_click()).await.unwrap();
    let b = &r["blocks"][0];
    assert_eq!(
        (&b["kind"], &b["may_skip"]),
        (&json!("permissions"), &json!(false))
    );
    assert!(b["text"].as_str().unwrap().contains("Manage Roles"), "{r}");
    let url = b["url"].as_str().unwrap();
    assert!(url.contains(&format!("guild_id={}", w.g)), "{url}");
    assert!(w.writes().await.is_empty());
    let Some(w) = World::new(7, json!({"world": "full"})).await else {
        return;
    };
    let r = w.start(one_click()).await.unwrap();
    let kinds: Vec<&str> = r["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["may_skip"] == false)
        .map(|b| b["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["roles_full", "channels_full"], "{r:#}");
    // The question before the start names Discord's own settings as they are now.
    let weaker = [
        "default_message_notifications",
        "explicit_content_filter",
        "verification_level",
    ];
    assert_eq!(w.check(one_click()).await["weaker"], json!(weaker));
    assert!(w.writes().await.is_empty());
}

/// A Community server, whose rules channel Discord protects.
#[tokio::test]
async fn a_community_server_is_set_up() {
    let Some(w) = World::new(8, json!({"world": "community"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    w.d.clear_calls().await;
    all_ok(&w.run(one_click()).await);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
}

/// Roles sorted by a person, Brim's on top: its new roles have no number of their own, so one list
/// numbers all of them. What Discord refuses is said, with what to do.
#[tokio::test]
async fn a_sorted_server_is_set_up_with_one_order_call() {
    let world = json!({"world": "new", "other_bot": "Music"});
    let Some(w) = World::new(94, world).await else {
        return;
    };
    for name in ["VIP", "Gamer"] {
        owner_makes(&w, "roles", json!({"name": name, "permissions": "0"})).await;
    }
    drag_to_top(&w).await;
    all_ok(&w.run(one_click()).await);
    let sorts = |c: &[Call]| kinds(c).get("PATCH /guilds/*/roles").copied();
    assert_eq!(sorts(&w.d.calls().await), Some(1));
    let have: Vec<String> = w.ranked().await.into_iter().map(|x| x.0).collect();
    let want = [
        "Brim",
        "Quarantine",
        "Brim",
        "Owner",
        "Trusted Admin",
        "Admins",
        "Moderators",
    ];
    assert_eq!(have[..want.len()], want, "{have:?}");
    assert_eq!(have[have.len() - 2..], ["Member", "@everyone"]);
    w.d.clear_calls().await;
    all_ok(&w.run(one_click()).await);
    assert!(w.writes().await.is_empty());

    let w = World::new(95, json!({"world": "used"})).await.unwrap();
    let no = json!([{"routes": "PATCH /guilds/*/roles", "nth": 1, "status": 403, "code": 50013}]);
    w.d.fault(no).await;
    let v = w.run(one_click()).await;
    let left = v["left"].as_array().unwrap();
    assert_eq!((&v["state"], left.len()), (&json!("done"), 1), "{v:#}");
    let say = left[0]["text"].as_str().unwrap();
    assert!(say.contains(brim_core::roles::NO_ROOM), "{say}");
    all_ok(&w.run(one_click()).await);
}

/// The owner drags Brim's role to the top in Discord, which numbers all roles again.
async fn drag_to_top(w: &World) {
    let s = w.d.state().await;
    let mut l: Vec<(bool, i64, u64)> = s["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let id: u64 = r["id"].as_str().unwrap().parse().unwrap();
            (
                r["id"] == *w.d.bot_role,
                r["position"].as_i64().unwrap(),
                u64::MAX - id,
            )
        })
        .filter(|r| r.1 > 0)
        .collect();
    l.sort();
    let list: Vec<Value> = l
        .iter()
        .enumerate()
        .map(|(i, r)| json!({"id": (u64::MAX - r.2).to_string(), "position": i + 1}))
        .collect();
    w.d.as_owner("PATCH", &format!("/guilds/{}/roles", w.g), json!(list))
        .await;
}

/// One refused call hurts only its own step, in plain words, and the next run mends it.
#[tokio::test]
async fn a_refused_call_hurts_only_its_step() {
    let Some(w) = World::new(9, json!({"world": "new"})).await else {
        return;
    };
    // The verification channel: verification must then stay off, so no channel is shut.
    let v = {
        let probe = World::new(10, json!({"world": "new"})).await.unwrap();
        all_ok(&probe.run(one_click()).await);
        let l = probe.d.calls_to("POST", "/channels").await;
        l.iter()
            .position(|c| c.body["name"] == "verification")
            .unwrap()
            + 1
    };
    w.d.fault(json!([{"routes": "POST /guilds/*/channels", "nth": v, "status": 403, "code": 50013, "message": "Missing Permissions"}]))
        .await;
    let v = w.run(one_click()).await;
    assert_eq!(v["state"], "done");
    let bad: Vec<&Value> = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["ok"] == false)
        .collect();
    assert_eq!(bad.len(), 1, "{v:#}");
    assert_eq!(bad[0]["step"], "Verification channel");
    let note = bad[0]["note"].as_str().unwrap();
    assert!(
        !note.contains("50013") && !note.contains("Missing Permissions"),
        "{note}"
    );
    assert_eq!(v["left"][0]["action"]["kind"], "again");
    assert_ne!(w.config().await["verification"]["enabled"], true);
    assert!(!v["on"].as_array().unwrap().contains(&json!("verification")));
    let s = w.d.state().await;
    let everyone = json!(w.g.to_string());
    let shut = w.channel(&s, "general")["permission_overwrites"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["id"] == everyone);
    assert!(!shut, "nobody could get in");
    all_ok(&w.run(one_click()).await);
    w.nothing_twice().await;
}

/// Discord did a call but its answer was lost: the run looks before it sends it again.
#[tokio::test]
async fn a_lost_answer_makes_nothing_twice() {
    let Some(w) = World::new(11, json!({"world": "new"})).await else {
        return;
    };
    w.d.fault(json!([
        {"routes": "POST /guilds/*/roles", "nth": 3, "drop": true, "after": true},
        {"routes": "POST /guilds/*/channels", "nth": 4, "status": 500, "after": true},
        {"routes": "POST /guilds/*/channels", "nth": 7, "status": 502},
    ]))
    .await;
    all_ok(&w.run(one_click()).await);
    w.nothing_twice().await;
}

/// Server-wide 2FA while the bot's owner has none: one plain sentence, and no call after the first.
#[tokio::test]
async fn a_server_that_asks_for_2fa_says_so() {
    let Some(w) = World::new(12, json!({"world": "new", "twofa": true})).await else {
        return;
    };
    let v = w.run(one_click()).await;
    assert_eq!(v["state"], "failed", "{v:#}");
    assert!(v["note"].as_str().unwrap().contains("2FA"), "{v:#}");
    assert_eq!(w.writes().await.len(), 1);
    assert!(!v["left"].as_array().unwrap().is_empty());
}

/// Stop, and a protection that begins, end a run at once, also while Discord makes it wait; what
/// was chosen is saved, and the rest is in `left`.
#[tokio::test]
async fn stop_and_protection_end_a_run_at_once() {
    for (n, protect) in [(13, false), (14, true)] {
        let Some(w) = World::new(n, json!({"world": "new"})).await else {
            return;
        };
        w.d.limit(json!([{"routes": ["POST /guilds/*/channels"], "limit": 0, "per": 600}]))
            .await;
        assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
        while w.state().await["wait_until"].is_null() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if protect {
            sqlx::query("insert into scheduled_jobs (guild_id, kind, payload, run_at) values ($1, 'panic_end', '{}', now() + interval '1 hour')")
                .bind(w.g)
                .execute(&w.st.db)
                .await
                .unwrap();
        } else {
            let _ = stop(State(w.st.clone()), w.s.clone(), Path(w.g))
                .await
                .unwrap();
        }
        let since = Instant::now();
        let v = w.ended().await;
        assert!(since.elapsed() < Duration::from_secs(8));
        assert_eq!(
            v["state"],
            if protect { "failed" } else { "stopped" },
            "{v:#}"
        );
        assert_eq!(v["steps"][0]["ok"], true, "the roles were made: {v:#}");
        let left = v["left"].as_array().unwrap();
        assert!(left.iter().any(|l| l["step"] == "Logs"), "{v:#}");
        let c = w.config().await;
        assert_eq!(c["joingate"]["enabled"], true, "what was chosen is saved");
        assert_ne!(c["verification"]["enabled"], true, "it has no channel");
        assert!(!c.to_string().contains("\"90000000000"), "{c}");
        sqlx::query("delete from scheduled_jobs where guild_id = $1")
            .bind(w.g)
            .execute(&w.st.db)
            .await
            .unwrap();
        w.d.limit(json!([])).await;
        w.st.discord.memo.lock().unwrap().clear();
    }
}

/// The settings of the start call are checked as a save of their own section is.
#[tokio::test]
async fn picked_settings_get_the_checks_of_a_save() {
    let Some(w) = World::new(15, json!({"world": "new"})).await else {
        return;
    };
    // Website where Brim has no captcha keys: said before the first change, by the check too.
    let mut b = one_click();
    b["set"][1][1] = json!("Web");
    for v in [w.check(b.clone()).await, w.start(b.clone()).await.unwrap()] {
        assert_eq!(v["blocks"][0]["kind"], "website", "{v:#}");
        assert_eq!(v["blocks"][0]["may_skip"], false);
    }
    // Its Action is Nothing in what the plan saves: Kick is refused with Website.
    let (first, b2) = (Picture::read(&w.st, w.g).await.unwrap(), b.clone());
    let b2 = Setup {
        set: serde_json::from_value(b2["set"].clone()).unwrap(),
        ..Default::default()
    };
    let p = design(&w.st, &w.s, w.g, &b2, first, json!({}))
        .await
        .unwrap();
    let v = &p.config["verification"];
    assert_eq!(
        (&v["mode"], &v["on_fail"], &v["enabled"]),
        (&json!("Web"), &json!("Nothing"), &json!(true))
    );
    assert_eq!(p.left, Vec::<Value>::new());
    b["set"][1][1] = json!("Captcha");
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["joingate.enabled", "yes"]));
    set.push(json!(["permits.eo", ["9"]]));
    let v = w.run(b).await;
    assert_eq!(v["state"], "done", "{v:#}");
    let left: Vec<&str> = v["left"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["step"].as_str().unwrap())
        .collect();
    assert_eq!(left.len(), 2, "the wrong value has its default now: {v:#}");
    assert!(left.contains(&"permits"), "{v:#}");
    let c = w.config().await;
    assert_eq!(
        (&c["verification"]["mode"], &c["verification"]["on_fail"]),
        (&json!("Captcha"), &json!("Kick"))
    );
    assert_eq!(c["verification"]["enabled"], true);
    assert!(!c["permits"].to_string().contains("\"9\"") && c["joingate"]["enabled"] != "yes");
}

/// Two starts at the same time, and two dashboards that find the same cut run: one runs.
#[tokio::test]
async fn one_server_is_never_set_up_twice_at_once() {
    let Some(w) = World::new(16, json!({"world": "new"})).await else {
        return;
    };
    let (a, b) = tokio::join!(w.start(one_click()), w.start(one_click()));
    let ok = |r: &Result<Value, ApiError>| r.as_ref().is_ok_and(|v| v["started"] == true);
    assert_ne!(ok(&a), ok(&b), "{a:?} {b:?}");
    all_ok(&w.ended().await);
    w.nothing_twice().await;
    let cut = |began: &'static str| {
        let q = sqlx::AssertSqlSafe(format!(
            "update auto_setup_runs set state = 'running', choices = '{{\"expected_version\": 1}}',
                 began = now() - interval '{began}', updated_at = now() - interval '{began}' where guild_id = $1"
        ));
        sqlx::query(q).bind(w.g).execute(&w.st.db)
    };
    // Not while Brim is out of the server.
    cut("5 minutes").await.unwrap();
    let mark = |q: &'static str| sqlx::query(q).bind(w.g).execute(&w.st.db);
    mark("insert into guild_left (guild_id) values ($1)")
        .await
        .unwrap();
    assert_eq!(go_on_once(&w.st, Some(w.g)).await.unwrap(), 0);
    mark("delete from guild_left where guild_id = $1")
        .await
        .unwrap();
    // Discord is slow, so the first one still runs when the second one looks.
    w.d.clear_calls().await;
    w.d.fault(json!([{"routes": "GET /guilds/*/roles", "delay": 1}]))
        .await;
    let (a, b) = tokio::join!(go_on_once(&w.st, Some(w.g)), go_on_once(&w.st, Some(w.g)));
    assert_eq!(a.unwrap() + b.unwrap(), 1);
    assert_eq!(go_on_once(&w.st, Some(w.g)).await.unwrap(), 0);
    assert_eq!(w.ended().await["state"], "done");
    // A run cut too long ago is only ended.
    cut("2 days").await.unwrap();
    assert_eq!(go_on_once(&w.st, Some(w.g)).await.unwrap(), 1);
    assert_eq!(w.ended().await["state"], "failed");
    assert!(w.writes().await.is_empty());
}

/// What a member who holds `held` may do in a channel, by Discord's rule.
fn may(state: &Value, g: i64, channel: &str, held: &[u64]) -> u64 {
    let img = crate::recovery::live_image(g, &state["roles"], &state["channels"]);
    let c = img.channels.iter().find(|c| c.name == channel).unwrap();
    brim_antinuke::reach::perms_in(c, &img.roles, g as u64, held, None)
}

/// Right after a run a lock stops the members, and the check of the lockdown and the Overview find
/// nothing that the setup should have solved.
#[tokio::test]
async fn after_setup_a_lock_stops_members() {
    use brim_automod::lockdown::{
        lock_ops, plan, LockKind, Op, RoleInfo, Who, SEND_MESSAGES, VIEW_CHANNEL,
    };
    let Some(w) = World::new(17, json!({"world": "new"})).await else {
        return;
    };
    // All the values that the page sends.
    let mut b = one_click();
    let all = crate::security_setup::wanted().iter();
    b["set"] = all.map(|(k, v)| json!([k, v])).collect();
    let v = w.run(b).await;
    all_ok(&v);
    let (mut s, c) = (w.d.state().await, w.config().await);
    let member: u64 = c["lockdown"]["main_roles"][0]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let writes = |s: &Value, name: &str, held: &[u64]| {
        let has = VIEW_CHANNEL | SEND_MESSAGES;
        may(s, w.g, name, held) & has == has
    };
    assert!(
        writes(&s, "general", &[member]),
        "without a lock they write"
    );
    // Someone who is not verified yet sees only what they need.
    let sees = |name: &str| may(&s, w.g, name, &[]) & VIEW_CHANNEL != 0;
    assert!(sees("verification") && !sees("general"));
    let golden = c["catch"]["channel"].clone();
    let golden = s["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == golden)
        .unwrap()["name"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(writes(&s, &golden, &[member]) && !sees(&golden));
    let roles: Vec<RoleInfo> = s["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| RoleInfo {
            id: r["id"].as_str().unwrap().parse().unwrap(),
            perms: r["permissions"].as_str().unwrap().parse().unwrap(),
            position: r["position"].as_i64().unwrap() as i32,
            managed: r["managed"] == true,
        })
        .collect();
    let brim: Vec<u64> = roles.iter().filter(|r| r.managed).map(|r| r.id).collect();
    let who = Who {
        main: &[member],
        staff: &[],
        brim: &brim,
    };
    let lock = plan(&LockKind::Server, w.g as u64, who, &roles, false);
    let live: Vec<(u64, u64)> = roles.iter().map(|r| (r.id, r.perms)).collect();
    for o in lock_ops(&lock.snapshot, &live) {
        if let Op::SetRolePerms { role, perms } = o {
            let l = s["roles"].as_array_mut().unwrap().iter_mut();
            let r = l
                .into_iter()
                .find(|r| r["id"] == *role.to_string())
                .unwrap();
            r["permissions"] = json!(perms.to_string());
        }
    }
    assert!(!writes(&s, "general", &[member]), "a lock stops them");
    // All that the Overview may still say about a new server: the rest is the setup's to solve.
    assert_eq!(w.rows().await, REMAINS);
}

/// A server with one member who has no role.
fn with_member() -> Value {
    json!({"world": "new", "members": [{"id": 50}]})
}

impl World {
    async fn jobs(&self, kind: &str) -> i64 {
        let q = "select count(*) from scheduled_jobs where guild_id = $1 and kind = $2";
        let q = sqlx::query_scalar(q).bind(self.g).bind(kind);
        q.fetch_one(&self.st.db).await.unwrap()
    }

    async fn press(&self, setting: &str) -> Result<Value, ApiError> {
        let b = json!({ "setting": setting });
        let r = crate::ops::press(&self.st, &self.s, self.g, b).await;
        r.map(|j| j.0)
    }

    async fn sql(&self, q: &'static str) {
        sqlx::query(q)
            .bind(self.g)
            .execute(&self.st.db)
            .await
            .unwrap();
    }

    fn bot(&self, how: u8) {
        self.bot.store(how, SeqCst);
    }

    /// Starts a run and waits until it waits for the bot.
    async fn start_to_giving(&self) {
        assert_eq!(self.start(one_click()).await.unwrap()["started"], true);
        for _ in 0..400 {
            if !self.state().await["giving"].is_null() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the run did not wait: {}", self.state().await);
    }

    /// Nobody lost a thing: a member without a role sees and writes as before the run.
    async fn still_open(&self) -> bool {
        let s = self.d.state().await;
        let both = (1 << 10) | (1 << 11);
        may(&s, self.g, "general", &[]) & both == both
    }
}

/// No channel is hidden before the bot gave everyone here the role; the page sees how far it is, a
/// restart in between goes on with the same wait, and the settings are saved by then.
#[tokio::test]
async fn the_members_get_the_role_before_a_channel_is_hidden() {
    let Some(w) = World::new(18, with_member()).await else {
        return;
    };
    // An older verification gave its role to the members of then: that counts for nothing now.
    w.sql("insert into verify_started (guild_id, on_at, granted, roles, pass_roles) values ($1, now() - interval '9 days', true, '{5}', '{5}')").await;
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    assert_eq!(w.config().await["verification"]["enabled"], true, "saved");
    let row: (bool, bool) = sqlx::query_as(
        "select granted, on_at > now() - interval '1 minute' from verify_started where guild_id = $1",
    )
    .bind(w.g)
    .fetch_one(&w.st.db)
    .await
    .unwrap();
    assert_eq!(row, (false, true), "everyone here now gets it");
    brim_core::verify_pass::note(&w.st.db, w.g, 120, 0, Some(3000))
        .await
        .unwrap();
    let v = w.state().await;
    assert_eq!(v["giving"], json!({"done": 120, "total": 3000}), "{v:#}");
    assert!(w.still_open().await);
    let asked = "select (progress->>'asked')::bigint from auto_setup_runs where guild_id = $1";
    let asked = || async {
        let q = sqlx::query_scalar::<_, Option<i64>>(asked).bind(w.g);
        q.fetch_one(&w.st.db).await.unwrap()
    };
    let first = asked().await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    resume(&w).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(w.still_open().await);
    assert!(first.is_some() && asked().await == first, "the same wait");
    w.bot(BOT_WORKS);
    all_ok(&w.ended().await);
    assert!(!w.still_open().await);
    assert_eq!(w.version().await, 2);
}

/// The bot is away, or Discord refuses it the role: nothing is hidden, the result says why in plain
/// words and verification does not count as on. Without the button it is not turned on at all, so
/// nobody is timed. The next run does the rest.
#[tokio::test]
async fn without_the_role_no_channel_is_hidden() {
    for (n, how, says) in [
        (19, BOT_AWAY, "Verification is not on yet"),
        (20, BOT_REFUSED, "drag Brim's role to the top"),
        (26, BOT_NO_BUTTON, "Verification is not on yet"),
        (32, BOT_BUSY, "too much other work"),
    ] {
        let Some(w) = World::new(n, with_member()).await else {
            return;
        };
        w.bot(how);
        let v = w.run(one_click()).await;
        assert_eq!(v["state"], "done", "{v:#}");
        let left = v["left"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{v:#}");
        assert_eq!(left[0]["step"], "Member-only channels");
        let text = left[0]["text"].as_str().unwrap();
        assert!(text.contains(says) && text.contains("stay open"), "{text}");
        // Not the new ones: they were closed from the start.
        assert!(
            text.contains("closed to members") && text.contains("Information"),
            "{text}"
        );
        assert!(
            !text.contains("general") && !text.contains("Staff"),
            "{text}"
        );
        assert!(!v["on"].as_array().unwrap().contains(&json!("verification")));
        assert!(w.still_open().await);
        let button = how == BOT_REFUSED || how == BOT_BUSY;
        assert_eq!(w.config().await["verification"]["enabled"] == true, button);
        assert_eq!(w.jobs("verify_sweep").await, 0);
        assert_eq!(w.jobs("verify_grant_all").await > 0, how == BOT_BUSY);
        w.bot(BOT_WORKS);
        all_ok(&w.run(one_click()).await);
        assert!(!w.still_open().await);
        w.nothing_twice().await;
    }
}

/// The run and the bot never both make a verification channel: they take one lock, and a channel
/// saved while the run was cut off is the one that stays.
#[tokio::test]
async fn there_is_one_verification_channel() {
    let Some(w) = World::new(21, json!({"world": "new"})).await else {
        return;
    };
    let mut bot = w.st.db.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("verification_setup:{}", w.g))
        .execute(&mut *bot)
        .await
        .unwrap();
    let r = w.start(one_click()).await;
    assert!(matches!(r, Err(ApiError::Busy(_))), "{r:?}");
    assert!(w.writes().await.is_empty());
    bot.commit().await.unwrap();
    // Cut right after its own channel was made.
    w.d.limit(json!([{"routes": ["PATCH /guilds/*"], "limit": 0, "per": 3}]))
        .await;
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    while !w.names("channels").await.contains(&"verification".into()) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let path = format!("/guilds/{}/channels", w.g);
    let theirs =
        w.d.as_owner("POST", &path, json!({"name": "come-in"}))
            .await;
    let c = json!({"verification": {"channel": theirs["id"]}});
    sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
        .bind(w.g)
        .bind(c)
        .execute(&w.st.db)
        .await
        .unwrap();
    resume(&w).await;
    let v = w.ended().await;
    assert_eq!(v["state"], "done", "{v:#}");
    assert_eq!(w.config().await["verification"]["channel"], theirs["id"]);
    let l = w.names("channels").await;
    assert!(
        l.contains(&"come-in".into()) && !l.contains(&"verification".into()),
        "{l:?}"
    );
}

/// A Trusted Admin starts the setup: what only an owner may set is refused as on its own page.
#[tokio::test]
async fn a_trusted_admin_sets_nothing_of_the_owner() {
    let world = json!({"world": "new", "members": [{"id": 8}]});
    let Some(mut w) = World::new(22, world).await else {
        return;
    };
    w.sql("insert into trusted_admins (guild_id, user_id) values ($1, 8) on conflict do nothing")
        .await;
    w.s.user_id = 8;
    let level = api::require(&w.st, &w.s, w.g, Level::Admin, true)
        .await
        .unwrap();
    assert!(level == Level::Admin);
    let mut set = vec![];
    let mut may = vec![];
    for sec in access::SECTIONS {
        // A value of a wrong kind is refused too, as on the page.
        for value in [json!({"enabled": true}), json!(5)] {
            let mut c = json!({});
            let r = api::section_into(&w.st, &w.s, w.g, sec, value.clone(), &mut c).await;
            if value.is_object() && matches!(r, Err(ApiError::Forbidden(_))) {
                set.push(json!([format!("{sec}.enabled"), true]));
            }
            may.push((sec, r.is_ok()));
        }
    }
    assert!(set.len() >= 5, "the settings of the owner: {set:?}");
    assert!(may.iter().skip(1).step_by(2).all(|m| !m.1), "{may:?}");
    let names: Vec<String> = set
        .iter()
        .map(|x| {
            x[0].as_str()
                .unwrap()
                .split_once('.')
                .unwrap()
                .0
                .to_string()
        })
        .collect();
    let b = Setup {
        set: serde_json::from_value(json!(set)).unwrap(),
        ..Default::default()
    };
    let first = Picture::read(&w.st, w.g).await.unwrap();
    let p = design(&w.st, &w.s, w.g, &b, first, json!({}))
        .await
        .unwrap();
    assert_eq!(p.left.len(), names.len(), "{:#?}", p.left);
    let ok = p
        .left
        .iter()
        .all(|l| l["text"] == "Only the server owner or an Extra Owner can change this.");
    assert!(ok, "{:#?}", p.left);
    for sec in names {
        assert_ne!(p.config[&sec]["enabled"], true, "{sec}");
    }
    w.sql("delete from trusted_admins where guild_id = $1")
        .await;
}

/// A value picked in the setup is a choice, so the Overview row "Security setup differs" counts it
/// as kept; one that was not saved, or that nobody picked, is not.
#[tokio::test]
async fn a_value_picked_in_the_setup_is_kept_on_the_overview() {
    let Some(w) = World::new(23, json!({"world": "new"})).await else {
        return;
    };
    w.sql("delete from overview_kept where guild_id = $1").await;
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["joinraid.enabled", true]));
    set.push(json!(["joinraid.count", 40]));
    set.push(json!(["panic.executors", 5]));
    b["chosen"] = json!({"verification.on_fail": "Nothing", "panic.executors": 9, "not.real": 1});
    b["set"][2][1] = json!("Nothing");
    all_ok(&w.run(b).await);
    let kept = crate::rowmodel::kept(&w.st, w.g).await.unwrap();
    let ids: Vec<&str> = kept.iter().map(|(i, _)| i.as_str()).collect();
    assert_eq!(ids, ["security_profile:verification.on_fail"]);
    let left = crate::security_setup::changes_kept(&w.config().await, &kept);
    assert!(left.iter().all(|x| x.key != "verification.on_fail"));
    assert!(left.iter().any(|x| x.key == "joinraid.count"));
    w.sql("delete from overview_kept where guild_id = $1").await;
}

fn row_of(rows: &[Value], id: &str) -> Value {
    let r = rows.iter().find(|r| r["id"] == id);
    r.unwrap_or_else(|| panic!("no row {id}")).clone()
}

/// What the person turned off in the setup is no fault after it, also with verification off: no
/// main role is asked for, and the golden channel that lets everyone write is as setup made it.
#[tokio::test]
async fn a_part_turned_off_in_the_setup_is_no_fault() {
    let Some(w) = World::new(61, json!({"world": "new"})).await else {
        return;
    };
    w.sql("delete from overview_kept where guild_id = $1").await;
    let mut b = one_click();
    b["golden"] = json!(false);
    b["set"] = json!([
        ["verification.enabled", false],
        ["joingate.enabled", false],
        ["antinuke.enabled", true],
        ["backups.enabled", false],
        ["misc.enforce_permits", false],
        ["catch.enabled", false],
        ["automod.enabled", false],
        ["raider_list.enabled", false],
        ["panic.executors", 0],
        ["panic.heat_algorithm", false],
    ]);
    let v = w.run(b).await;
    assert_eq!(v["state"], "done", "{v:#}");
    let on: Vec<&str> = v["on"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    assert!(on.contains(&"antinuke") && !on.contains(&"panic"), "{on:?}");
    // The same answer for a person who saves without a run.
    let on = crate::ops::parts_on(State(w.st.clone()), w.s.clone(), Path(w.g)).await;
    assert_eq!(on.unwrap().0, v["on"]);
    let rows = w.overview().await;
    for id in [
        "module_verification",
        "module_join_gate",
        "module_auto_mod",
        "module_raider_list",
        "module_panic_mode",
        "catch_off",
        "backups_off",
        "enforce_permits_off",
    ] {
        let r = row_of(&rows, id);
        assert_eq!(r["severity"], "ok", "{r:#}");
        assert_eq!(r["keep"]["setting"], crate::rowmodel::UNKEEP);
    }
    let main = row_of(&rows, "main_roles");
    assert!(
        main["severity"] == "ok" && main["fix"].is_null(),
        "{main:#}"
    );
    let lock: Vec<&Value> = rows
        .iter()
        .filter(|r| r["id"].as_str().unwrap().starts_with("lockdown_"))
        .collect();
    assert!(
        lock.iter()
            .all(|r| !r["title"].as_str().unwrap().contains("golden")),
        "{lock:#?}"
    );
    // On again and off again is a new choice.
    for part in ["joingate", "automod", "raider_list", "panic"] {
        let on = json!({"setting": format!("enable_{part}")});
        let _ = crate::ops::press(&w.st, &w.s, w.g, on).await.unwrap();
        assert!(crate::overview::on(&w.config().await, part), "{part}");
    }
    let mut c = w.config().await;
    c["joingate"]["enabled"] = json!(false);
    let mut tx = w.st.db.begin().await.unwrap();
    let v = w.version().await;
    store::commit(&mut tx, w.g, v, &c, 7).await.unwrap();
    tx.commit().await.unwrap();
    let r = row_of(&w.overview().await, "module_join_gate");
    assert_eq!(r["severity"], "warn", "{r:#}");
    w.sql("delete from overview_kept where guild_id = $1").await;
}

/// No Fix runs beside a setup: it would make what the setup is about to make.
#[tokio::test]
async fn no_fix_runs_while_a_setup_goes_on() {
    let Some(w) = World::new(62, json!({"world": "new"})).await else {
        return;
    };
    for state in ["running", "waiting"] {
        sqlx::query("insert into auto_setup_runs (guild_id, state, started_by) values ($1, $2, 7) on conflict (guild_id) do update set state = $2, updated_at = now()")
            .bind(w.g).bind(state).execute(&w.st.db).await.unwrap();
        let r = crate::ops::press(&w.st, &w.s, w.g, json!({"setting": "mod_log_channel"})).await;
        assert!(
            matches!(&r, Err(ApiError::Busy(t)) if t.contains("still running")),
            "{r:?}"
        );
        let r = crate::ops::score(State(w.st.clone()), w.s.clone(), Path(w.g)).await;
        assert_eq!(r.unwrap().0["setup_running"], true);
    }
    assert!(w.writes().await.is_empty());
    // One the setup page calls cut off holds no Fix back.
    w.sql(
        "update auto_setup_runs set updated_at = now() - interval '3 minutes' where guild_id = $1",
    )
    .await;
    assert_eq!(w.state().await["state"], "cut");
    let r = crate::ops::score(State(w.st.clone()), w.s.clone(), Path(w.g)).await;
    assert_eq!(r.unwrap().0["setup_running"], false);
    let keep = json!({"setting": crate::rowmodel::KEEP, "role_id": "staff_hoist", "shown": "x"});
    let r = crate::ops::press(&w.st, &w.s, w.g, keep).await;
    assert!(r.is_ok(), "{:?}", r.err());
    w.sql("delete from overview_kept where guild_id = $1").await;
    w.sql("delete from auto_setup_runs where guild_id = $1")
        .await;
}

/// Verification with no role that Brim may give lets nobody in, so the Overview leads to the setup.
#[tokio::test]
async fn verification_is_not_turned_on_without_a_role_to_give() {
    let Some(w) = World::new(63, json!({"world": "new"})).await else {
        return;
    };
    let on = json!({"setting": "enable_verification"});
    let r = row_of(&w.overview().await, "module_verification");
    assert!(r["fix"].is_null() && r["page"] == "wizard", "{r:#}");
    assert!(r["keep"].is_object(), "{r:#}");
    let e = crate::ops::press(&w.st, &w.s, w.g, on.clone()).await;
    assert!(
        matches!(&e, Err(ApiError::BadRequest(t)) if t.contains("Setup wizard")),
        "{e:?}"
    );
    assert_eq!(w.version().await, 0);
    // With a role below Brim's the Fix is back.
    let path = format!("/guilds/{}/roles", w.g);
    let b = json!({"name": "Human", "permissions": "0"});
    let role = w.d.as_owner("POST", &path, b).await["id"].clone();
    drag_to_top(&w).await;
    let mut tx = w.st.db.begin().await.unwrap();
    let c = json!({"lockdown": {"main_roles": [role]}});
    store::commit(&mut tx, w.g, 0, &c, 7).await.unwrap();
    tx.commit().await.unwrap();
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let r = row_of(&w.overview().await, "module_verification");
    assert!(
        r["fix"]["setting"] == "enable_verification" && r["page"].is_null(),
        "{r:#}"
    );
    let _ = crate::ops::press(&w.st, &w.s, w.g, on).await.unwrap();
    assert_eq!(w.config().await["verification"]["enabled"], true);
}

/// The Fix that makes a log channel can make its category too, which only Brim can see: the staff
/// roles get in with the same press.
#[tokio::test]
async fn a_new_log_channel_lets_the_staff_in() {
    let Some(w) = World::new(64, json!({"world": "new"})).await else {
        return;
    };
    let path = format!("/guilds/{}/roles", w.g);
    let b = json!({"name": "Team", "permissions": "0"});
    let role = w.d.as_owner("POST", &path, b).await["id"].clone();
    let role = role.as_str().unwrap();
    w.sql("delete from permits where guild_id = $1").await;
    w.sql(
        "insert into permits (guild_id, name, rank, perms) values ($1, 'Moderators', 1, '{ban}')",
    )
    .await;
    sqlx::query("insert into permit_roles (permit_id, guild_id, role_id) select id, $1, $2 from permits where guild_id = $1")
        .bind(w.g).bind(role.parse::<i64>().unwrap()).execute(&w.st.db).await.unwrap();
    let r = crate::ops::press(&w.st, &w.s, w.g, json!({"setting": "mod_log_channel"})).await;
    assert!(r.is_ok(), "{r:?}");
    let s = w.d.state().await;
    let sees = |c: &Value| {
        let l = c["permission_overwrites"].as_array().unwrap();
        l.iter().any(|o| {
            o["id"] == role && o["allow"].as_str().unwrap().parse::<u64>().unwrap() & 1024 != 0
        })
    };
    assert!(sees(w.channel(&s, "mod-logs")), "{s:#}");
    let r = w.overview().await;
    assert!(r
        .iter()
        .all(|r| r["id"] != "staff_access" || r["severity"] == "ok"));
    w.sql("delete from permits where guild_id = $1").await;
}

/// A main or verification role that Brim may not give would keep every new member out: a page save
/// that adds it is refused with the one thing to do, the setup stops before its first change, and
/// no channel is hidden for it. One that is saved already does not stop another change.
#[tokio::test]
async fn a_role_brim_may_not_give_is_refused_before_it_shuts_anyone_out() {
    let Some(w) = World::new(24, json!({"world": "new"})).await else {
        return;
    };
    let path = format!("/guilds/{}/roles", w.g);
    let b = json!({"name": "Helper", "permissions": "2"});
    let role = w.d.as_owner("POST", &path, b).await["id"].clone();
    // Above it, so only its permission is wrong.
    drag_to_top(&w).await;
    let fix = "Reject Members off the role Helper";
    let said = |r: Result<Vec<String>, ApiError>| match r {
        Err(ApiError::BadRequest(why)) => why,
        r => panic!("{r:?}"),
    };
    let verify = json!({"enabled": true, "mode": "Button", "roles": [role]});
    let main = json!({"main_roles": [role]});
    for (sec, value) in [("verification", &verify), ("lockdown", &main)] {
        let mut c = json!({});
        let r = api::section_into(&w.st, &w.s, w.g, sec, value.clone(), &mut c).await;
        let why = said(r);
        assert!(why.contains(fix), "{sec}: {why}");
        assert!(c[sec].is_null());
        // Stored already: another change of the section goes through.
        let mut c = json!({ sec: value });
        let mut next = value.clone();
        next["dm"] = json!(true);
        let r = api::section_into(&w.st, &w.s, w.g, sec, next, &mut c).await;
        assert!(r.is_ok(), "{sec}: {r:?}");
    }
    let c = json!({"verification": verify, "lockdown": main});
    let why = channel_access::blocked(&w.st, w.g, &c).await.unwrap();
    assert!(why.as_ref().is_some_and(|w| w.contains(fix)), "{why:?}");
    // Picked while it was fine, dangerous since.
    sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
        .bind(w.g)
        .bind(&c)
        .execute(&w.st.db)
        .await
        .unwrap();
    w.d.clear_calls().await;
    let v = w.start(one_click()).await.unwrap();
    assert_eq!(v["blocks"][0]["kind"], "role", "{v:#}");
    assert!(v["blocks"][0]["fix"].as_str().unwrap().contains(fix));
    assert!(w.writes().await.is_empty());
}

/// A role that holds only what @everyone holds is not dangerous: "Remove dangerous roles" takes it
/// from nobody, and the list before it is turned on says the same as the bot does.
#[tokio::test]
async fn a_colour_role_is_not_on_the_list_of_dangerous_roles() {
    let world = json!({"world": "new", "members": [{"id": 9}]});
    let Some(w) = World::new(25, world).await else {
        return;
    };
    let path = format!("/guilds/{}/roles", w.g);
    let colour = json!({"name": "Red", "permissions": (1u64 << 17).to_string()});
    let mut give = vec![w.d.as_owner("POST", &path, colour).await["id"].clone()];
    let count = || async {
        w.st.discord.memo.lock().unwrap().clear();
        let r = crate::ops::enforce_permits_preview(State(w.st.clone()), w.s.clone(), Path(w.g));
        r.await.unwrap().0
    };
    let kick = json!({"name": "Kicker", "permissions": "2"});
    give.push(w.d.as_owner("POST", &path, kick).await["id"].clone());
    drag_to_top(&w).await;
    for (role, want) in give.iter().zip([0, 1]) {
        let at = format!("/guilds/{}/members/9/roles/{}", w.g, role.as_str().unwrap());
        w.d.as_owner("PUT", &at, Value::Null).await;
        let v = count().await;
        assert_eq!(v["count"], want, "{v}");
    }
}

/// Website is offered only where people can verify there; a server that has it set keeps seeing it.
#[test]
fn website_is_not_offered_without_captcha_keys() {
    let mut all = json!(crate::schema::schema());
    let has = |all: &Value| {
        let sec = all.as_array().unwrap().iter();
        let sec = sec
            .into_iter()
            .find(|s| s["name"] == "verification")
            .unwrap();
        let f = sec["fields"].as_array().unwrap().iter();
        let f = f.into_iter().find(|f| f["path"] == "mode").unwrap();
        f["options"].as_array().unwrap().contains(&json!("Web"))
    };
    assert!(has(&all));
    let before = all.clone();
    sections::no_website(&mut all);
    assert!(!has(&all));
    let n = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s["fields"].as_array().map_or(0, Vec::len))
            .sum::<usize>()
    };
    assert_eq!(n(&all), n(&before), "nothing else is gone");
}

fn perms(s: &Value, name: &str) -> u64 {
    let l = s["roles"].as_array().unwrap();
    let r = l.iter().find(|r| r["name"] == name).unwrap();
    r["permissions"].as_str().unwrap().parse().unwrap()
}

/// The wait for the bot can take hours. Verification turned off meanwhile, or a starter who lost
/// their access, ends it with nothing hidden; what the server gave @everyone meanwhile stays.
#[tokio::test]
async fn a_change_of_mind_during_the_wait_leaves_the_channels_open() {
    let world = json!({"world": "new", "members": [{"id": 8}]});
    let Some(mut w) = World::new(27, world.clone()).await else {
        return;
    };
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    w.sql("update guild_config set config = jsonb_set(config, '{verification,enabled}', 'false') where guild_id = $1").await;
    w.bot(BOT_WORKS);
    let v = w.ended().await;
    assert!(
        v["left"][0]["text"]
            .as_str()
            .unwrap()
            .contains("was changed"),
        "{v:#}"
    );
    assert!(w.still_open().await);

    w = World::new(28, world.clone()).await.unwrap();
    w.sql("insert into trusted_admins (guild_id, user_id) values ($1, 8) on conflict do nothing")
        .await;
    w.s.user_id = 8;
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    w.sql("delete from trusted_admins where guild_id = $1")
        .await;
    w.s.user_id = 7;
    w.bot(BOT_WORKS);
    let v = w.ended().await;
    assert_eq!(v["state"], "failed", "{v:#}");
    assert!(w.still_open().await);

    w = World::new(29, world).await.unwrap();
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    let had = perms(&w.d.state().await, "@everyone");
    let more = 1u64 << 19;
    assert_eq!(had & more, 0);
    let path = format!("/guilds/{0}/roles/{0}", w.g);
    w.d.as_owner(
        "PATCH",
        &path,
        json!({"permissions": (had | more).to_string()}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    resume(&w).await;
    w.bot(BOT_WORKS);
    all_ok(&w.ended().await);
    assert_eq!(perms(&w.d.state().await, "@everyone"), more);
}

/// Discord refuses the call that gives a role what @everyone loses: then @everyone keeps it.
#[tokio::test]
async fn everyone_keeps_its_permissions_when_a_role_did_not_get_them() {
    let Some(w) = World::new(30, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    // As a setup of before left it: @everyone may all, the Member role nothing.
    let s = w.d.state().await;
    let role = |n: &str| {
        s["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == n)
            .unwrap()["id"]
            .clone()
    };
    let set = async |r: Value, p: u64| {
        let path = format!("/guilds/{}/roles/{}", w.g, r.as_str().unwrap());
        w.d.as_owner("PATCH", &path, json!({"permissions": p.to_string()}))
            .await;
        w.st.discord.memo.lock().unwrap().clear();
    };
    set(role("@everyone"), 3072).await;
    set(role("Member"), 0).await;
    let to = "PATCH /guilds/*/roles/*";
    w.d.fault(json!([{"routes": to, "nth": 1, "status": 403, "code": 50013, "message": "Missing Permissions"}])).await;
    let v = w.run(one_click()).await;
    assert_ne!(v["left"], json!([]), "{v:#}");
    assert_eq!(perms(&w.d.state().await, "@everyone"), 3072);
    all_ok(&w.run(one_click()).await);
    let s = w.d.state().await;
    assert_eq!((perms(&s, "@everyone"), perms(&s, "Member")), (0, 3072));
    // Taken from the members on purpose: a later run does not give it back.
    set(role("Member"), 1024).await;
    all_ok(&w.run(one_click()).await);
    assert_eq!(perms(&w.d.state().await, "Member"), 1024);
}

/// A server's own channel or role, made in Discord.
async fn owner_makes(w: &World, kind: &str, body: Value) -> Value {
    let path = format!("/guilds/{}/{kind}", w.g);
    w.d.as_owner("POST", &path, body).await["id"].clone()
}

async fn everyone_may(w: &World, perms: u64) {
    let path = format!("/guilds/{0}/roles/{0}", w.g);
    let b = json!({"permissions": perms.to_string()});
    w.d.as_owner("PATCH", &path, b).await;
    w.st.discord.memo.lock().unwrap().clear();
}

fn shut_to(who: impl std::fmt::Display) -> Value {
    json!({"id": who.to_string(), "type": 0, "allow": "0", "deny": "1024"})
}

const VIEW: u64 = 1 << 10;
const SEND: u64 = 1 << 11;

fn main_role(c: &Value) -> u64 {
    let r = c["lockdown"]["main_roles"][0].as_str().unwrap();
    r.parse().unwrap()
}

/// A channel that members cannot see now is private on purpose: it stays closed, the page says so
/// before the start, and nothing calls it left over. What Brim opened itself opens again.
#[tokio::test]
async fn a_channel_closed_to_members_stays_closed() {
    let Some(w) = World::new(34, json!({"world": "new"})).await else {
        return;
    };
    let shut = json!([shut_to(w.g)]);
    let cat = json!({"name": "Old", "type": 4, "permission_overwrites": shut});
    let cat = owner_makes(&w, "channels", cat).await;
    owner_makes(
        &w,
        "channels",
        json!({"name": "memories", "parent_id": cat}),
    )
    .await;
    let vault = json!({"name": "vault", "permission_overwrites": shut, "parent_id": null});
    owner_makes(&w, "channels", vault).await;
    let says = w.check(one_click()).await["says"].to_string();
    assert!(says.contains("stay closed to members"), "{says}");
    assert!(says.contains("vault") && says.contains("Old") && !says.contains("general"));
    all_ok(&w.run(one_click()).await);
    let sees = async |name: &str| {
        let m = main_role(&w.config().await);
        may(&w.d.state().await, w.g, name, &[m]) & VIEW != 0
    };
    assert!(sees("general").await && !sees("vault").await && !sees("memories").await);
    assert!(!w.rows().await.contains(&"standard_access".to_string()));
    // The Member role deleted in Discord: nothing on the channels says any more that they were open.
    let gone = format!("/guilds/{}/roles/{}", w.g, main_role(&w.config().await));
    w.d.as_owner("DELETE", &gone, Value::Null).await;
    w.st.discord.memo.lock().unwrap().clear();
    all_ok(&w.run(one_click()).await);
    assert!(sees("general").await && !sees("vault").await && !sees("memories").await);
    let s = w.d.state().await;
    let writes = may(&s, w.g, "general", &[main_role(&w.config().await)]) & SEND;
    assert_ne!(writes, 0, "@everyone was emptied by the setup before");
    // The owner closes one that Brim opened, while its role is there: that stays so too.
    let general = w.channel(&s, "general")["id"].as_str().unwrap().to_string();
    let b = json!({"permission_overwrites": shut});
    w.d.as_owner("PATCH", &format!("/channels/{general}"), b)
        .await;
    w.st.discord.memo.lock().unwrap().clear();
    all_ok(&w.run(one_click()).await);
    assert!(!sees("general").await);
}

/// Members get in with a role of the server's own: Brim makes no Member role that sees nothing or
/// that opens a closed server, but asks for that role.
#[tokio::test]
async fn a_server_with_its_own_way_in_is_asked_for_its_role() {
    let Some(w) = World::new(35, json!({"world": "new"})).await else {
        return;
    };
    everyone_may(&w, SEND).await;
    let crew = json!({"name": "Crew", "permissions": (VIEW | SEND).to_string()});
    let crew = owner_makes(&w, "roles", crew).await;
    let v = w.start(one_click()).await.unwrap();
    let b = &v["blocks"][0];
    assert_eq!(
        (&b["kind"], &b["may_skip"]),
        (&json!("members"), &json!(false)),
        "{v:#}"
    );
    assert!(b["fix"].as_str().unwrap().contains("main role"));
    assert!(w.writes().await.is_empty());
    drag_to_top(&w).await;
    w.st.discord.memo.lock().unwrap().clear();
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["lockdown.main_roles", [crew]]));
    all_ok(&w.run(b).await);
    assert!(!w.names("roles").await.contains(&"Member".into()));
    let s = w.d.state().await;
    let crew = crew.as_str().unwrap().parse().unwrap();
    assert_ne!(may(&s, w.g, "general", &[crew]) & VIEW, 0);

    // Members who may only read stay so.
    let w = World::new(36, json!({"world": "new"})).await.unwrap();
    everyone_may(&w, VIEW | (1 << 16)).await;
    all_ok(&w.run(one_click()).await);
    let s = w.d.state().await;
    assert_eq!(perms(&s, "Member"), VIEW | (1 << 16));
}

/// The channels of the server open only to `role`; @everyone keeps View Channels on the server.
async fn opens_all(w: &World, role: &Value) {
    let lets = json!({"id": role, "type": 0, "allow": "1024", "deny": "0"});
    for name in ["Text Channels", "Voice Channels", "general", "General"] {
        let s = w.d.state().await;
        let c = w.channel(&s, name)["id"].as_str().unwrap().to_string();
        let b = json!({"permission_overwrites": [shut_to(w.g), lets]});
        w.d.as_owner("PATCH", &format!("/channels/{c}"), b).await;
    }
    w.st.discord.memo.lock().unwrap().clear();
}

/// @everyone sees channels on the server, but each channel is open only to the server's own role: a
/// Member role would see only what Brim makes, so the setup asks for that role before it starts.
#[tokio::test]
async fn a_role_that_opens_each_channel_is_asked_for() {
    let Some(w) = World::new(230, json!({"world": "new"})).await else {
        return;
    };
    // It may still mention @everyone, which @everyone itself may not.
    everyone_may(&w, VIEW | SEND | (1 << 16) | (1 << 20)).await;
    let ping = brim_antinuke::MENTION_EVERYONE;
    let role = json!({"name": "Verified", "permissions": ping.to_string()});
    let role = owner_makes(&w, "roles", role).await;
    drag_to_top(&w).await;
    opens_all(&w, &role).await;
    // Everyone may read this one: it is no way in.
    let read = json!([{"id": w.g.to_string(), "type": 0, "allow": "0", "deny": "2048"}]);
    let welcome = json!({"name": "welcome", "permission_overwrites": read});
    owner_makes(&w, "channels", welcome).await;
    let v = w.start(one_click()).await.unwrap();
    let l = v["blocks"].as_array().unwrap();
    assert!(l.len() == 1 && l[0]["kind"] == "members", "{v:#}");
    assert_eq!(l[0]["may_skip"], false);
    assert!(l[0].to_string().contains("mention @everyone"), "{v:#}");
    assert!(w.writes().await.is_empty());
    let at = format!("/guilds/{}/roles/{}", w.g, role.as_str().unwrap());
    w.d.as_owner("PATCH", &at, json!({"permissions": "0"}))
        .await;
    w.st.discord.memo.lock().unwrap().clear();
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["lockdown.main_roles", [role]]));
    all_ok(&w.run(b).await);
    let role: u64 = role.as_str().unwrap().parse().unwrap();
    let both = VIEW | SEND;
    let s = w.d.state().await;
    assert_eq!(may(&s, w.g, "general", &[role]) & both, both);

    // The Member role is the main role already: that can be on purpose, so it is said and no block.
    let w = World::new(231, json!({"world": "new"})).await.unwrap();
    all_ok(&w.run(one_click()).await);
    let role = json!({"name": "Verified", "permissions": "0"});
    let role = owner_makes(&w, "roles", role).await;
    opens_all(&w, &role).await;
    let v = w.check(one_click()).await;
    let says = v["says"].to_string();
    assert!(says.contains("opens no channel"), "{v:#}");
    let kind = |b: &Value| b["kind"] == "members";
    assert!(!v["blocks"].as_array().unwrap().iter().any(kind), "{v:#}");
    let row = row_of(&w.overview().await, "way_in");
    assert_eq!(row["severity"], "bad", "{row:#}");
    assert!(row["fix"].is_null(), "Brim has nothing to open: {row:#}");
    let at = Picture::read(&w.st, w.g).await.unwrap();
    assert!(opens_nothing(&w.st, &w.config().await, &at, w.g).await);
}

/// Members who may only read, and a closed room for the speakers: that is the server's own way, so
/// nothing is asked and nothing is a fault.
#[tokio::test]
async fn a_server_to_read_is_set_up() {
    for (n, every) in [(232, VIEW | (1 << 16) | (1 << 20)), (233, VIEW | (1 << 16))] {
        let Some(w) = World::new(n, json!({"world": "new"})).await else {
            return;
        };
        owner_deletes(&w, "channels", "General").await;
        everyone_may(&w, every).await;
        let role = json!({"name": "Speaker", "permissions": SEND.to_string()});
        let role = owner_makes(&w, "roles", role).await;
        drag_to_top(&w).await;
        let lets = json!({"id": role, "type": 0, "allow": "1024", "deny": "0"});
        let room = json!({"name": "speakers", "permission_overwrites": [shut_to(w.g), lets]});
        owner_makes(&w, "channels", room).await;
        all_ok(&w.run(one_click()).await);
        let left = w.rows().await;
        assert!(!left.contains(&"way_in".into()), "{left:?}");
        let v = w.check(one_click()).await;
        assert_eq!(v["blocks"], json!([]), "{v:#}");
        assert!(!v["says"].to_string().contains("opens no channel"), "{v:#}");
    }
}

/// A role that may not write in a channel (Muted) is no reason to leave the channel open to people
/// without the main role. What stays open to them is named before the start.
#[tokio::test]
async fn a_muted_role_leaves_no_channel_open() {
    let Some(w) = World::new(234, json!({"world": "new"})).await else {
        return;
    };
    let every = perms(&w.d.state().await, "@everyone") & !brim_antinuke::DANGEROUS_PERMS;
    let make = async |name: &str, p: u64| {
        let b = json!({"name": name, "permissions": p.to_string()});
        owner_makes(&w, "roles", b).await
    };
    let member = make("Member", every).await;
    let muted = make("Muted", 0).await;
    let jail = make("Jailed", 0).await;
    let vip = make("VIP", 0).await;
    drag_to_top(&w).await;
    let s = w.d.state().await;
    let entry = |id: &Value, allow: u64, deny: u64| json!({"id": id, "type": 0, "allow": allow.to_string(), "deny": deny.to_string()});
    let mute = entry(&muted, 0, SEND);
    for name in ["Text Channels", "general", "General"] {
        let at = format!("/channels/{}", w.channel(&s, name)["id"].as_str().unwrap());
        let b = json!({"permission_overwrites": [mute]});
        w.d.as_owner("PATCH", &at, b).await;
    }
    // The main role's View would beat the deny of a role: this one keeps its own access.
    for (name, e) in [
        ("lounge", entry(&jail, 0, VIEW)),
        ("club", entry(&vip, VIEW, 0)),
    ] {
        let b = json!({"name": name, "permission_overwrites": [e]});
        owner_makes(&w, "channels", b).await;
    }
    let v = w.check(one_click()).await;
    let says = v["says"].as_array().unwrap();
    let open = says
        .iter()
        .find(|t| t.as_str().unwrap().contains("stay open to everyone"));
    let open = open.unwrap_or_else(|| panic!("{v:#}")).as_str().unwrap();
    assert!(open.contains("lounge") && open.contains("club"), "{open}");
    assert!(
        !open.contains("general") && !open.contains("verification"),
        "{open}"
    );
    all_ok(&w.run(one_click()).await);
    let member: u64 = member.as_str().unwrap().parse().unwrap();
    assert_eq!(main_role(&w.config().await), member);
    let s = w.d.state().await;
    for name in ["general", "General"] {
        assert_eq!(may(&s, w.g, name, &[]) & VIEW, 0, "{name}");
        assert_ne!(may(&s, w.g, name, &[member]) & VIEW, 0, "{name}");
    }
    let muted: u64 = muted.as_str().unwrap().parse().unwrap();
    assert_eq!(
        may(&s, w.g, "general", &[member, muted]) & (VIEW | SEND),
        VIEW
    );
    let jail: u64 = jail.as_str().unwrap().parse().unwrap();
    assert_eq!(may(&s, w.g, "lounge", &[member, jail]) & VIEW, 0);
    let left = w.rows().await;
    assert!(!left.contains(&"channel_access".into()), "{left:?}");

    // On other servers nothing stays open, so nothing is said.
    let community = json!({"world": "community"});
    for (n, world) in [(235, json!({"world": "new"})), (236, community)] {
        let w = World::new(n, world).await.unwrap();
        let says = w.check(one_click()).await["says"].to_string();
        assert!(!says.contains("stay open to everyone"), "{says}");
        assert_eq!(w.run(one_click()).await["state"], "done");
        let s = w.d.state().await;
        assert_eq!(may(&s, w.g, "general", &[]) & VIEW, 0);
        assert_ne!(may(&s, w.g, "verification", &[]) & VIEW, 0);
    }
}

/// Verification gives a role of the server's own: that is the main role, and no Member role is made
/// that nobody gets.
#[tokio::test]
async fn the_role_that_verification_gives_is_the_main_role() {
    let Some(w) = World::new(37, json!({"world": "new"})).await else {
        return;
    };
    let crew = owner_makes(&w, "roles", json!({"name": "Crew", "permissions": "0"})).await;
    drag_to_top(&w).await;
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["verification.roles", [crew]]));
    all_ok(&w.run(b).await);
    let c = w.config().await;
    assert_eq!(c["lockdown"]["main_roles"], json!([crew]));
    assert!(!w.names("roles").await.contains(&"Member".into()));
}

/// Logs are private before a channel is made in them, also when the channels of the members stay
/// open; a category that Discord does not let Brim close gets no log channel.
#[tokio::test]
async fn staff_channels_never_wait_for_the_members() {
    let old = json!({"name": "Logs", "type": 4});
    let Some(w) = World::new(38, json!({"world": "new"})).await else {
        return;
    };
    owner_makes(&w, "channels", old.clone()).await;
    w.bot(BOT_AWAY);
    let v = w.run(one_click()).await;
    assert!(w.still_open().await, "{v:#}");
    let s = w.d.state().await;
    for c in ["Logs", "brim-logs", "mod-logs"] {
        assert_eq!(may(&s, w.g, c, &[]) & VIEW, 0, "{c}");
    }
    assert!(v["on"].as_array().unwrap().contains(&json!("logging")));
    let calls = w.writes().await;
    let at = |f: &dyn Fn(&Call) -> bool| calls.iter().position(f).unwrap();
    let shut = at(&|c| c.method == "PATCH" && c.path.starts_with("/channels/"));
    assert!(shut < at(&|c| c.body["name"] == "brim-logs"));

    let w = World::new(39, json!({"world": "new"})).await.unwrap();
    owner_makes(&w, "channels", old).await;
    w.d.fault(json!([{"routes": "PATCH /channels/*", "nth": 1, "status": 403, "code": 50013}]))
        .await;
    let v = w.run(one_click()).await;
    assert_eq!(v["state"], "done", "{v:#}");
    assert!(!v["on"].as_array().unwrap().contains(&json!("logging")));
    assert!(
        v["left"].to_string().contains("could not be made private"),
        "{v:#}"
    );
    assert!(!w.names("channels").await.contains(&"brim-logs".into()));
    all_ok(&w.run(one_click()).await);

    // A log channel that members read is not one that works.
    let w = World::new(40, json!({"world": "new"})).await.unwrap();
    all_ok(&w.run(one_click()).await);
    let c = w.config().await["logging"]["fallback"].clone();
    let b = json!({"permission_overwrites": [{"id": w.g.to_string(), "type": 0, "allow": "1024"}]});
    let path = format!("/channels/{}", c.as_str().unwrap());
    w.d.as_owner("PATCH", &path, b).await;
    w.st.discord.memo.lock().unwrap().clear();
    let at = Picture::read(&w.st, w.g).await.unwrap();
    assert!(!works(&w.config().await, &at, false, w.g).contains(&"logging"));
}

/// More channels outside a category than fit: as many as fit are moved, the others are named.
#[tokio::test]
async fn loose_channels_that_do_not_fit_are_named() {
    let Some(w) = World::new(41, json!({"world": "new"})).await else {
        return;
    };
    let s = w.d.state().await;
    let text = w.channel(&s, "Text Channels")["id"].clone();
    for n in 0..48 {
        owner_makes(
            &w,
            "channels",
            json!({"name": format!("c{n}"), "parent_id": text}),
        )
        .await;
    }
    for n in ["one", "two", "three"] {
        owner_makes(&w, "channels", json!({ "name": n })).await;
    }
    let mut b = one_click();
    b["move_loose"] = Value::Null;
    assert_eq!(w.start(b.clone()).await.unwrap(), json!({"ask_loose": 1}));
    b["move_loose"] = json!(true);
    let v = w.run(b).await;
    let left = v["left"].as_array().unwrap();
    assert_eq!(
        (v["state"].as_str(), left.len()),
        (Some("done"), 1),
        "{v:#}"
    );
    let say = left[0]["text"].as_str().unwrap();
    assert!(say.contains("two, three") && !say.contains("one,"), "{say}");
    let s = w.d.state().await;
    assert_eq!(w.channel(&s, "one")["parent_id"], text);
    assert!(!w.rows().await.contains(&"loose_channels".to_string()));
}

/// A server that has a rules or an announcements channel gets no second one.
#[tokio::test]
async fn no_second_rules_channel_is_made() {
    let Some(w) = World::new(42, json!({"world": "new"})).await else {
        return;
    };
    owner_makes(&w, "channels", json!({"name": "📜│Rules"})).await;
    all_ok(&w.run(one_click()).await);
    let l = w.names("channels").await;
    assert!(
        l.contains(&"announcements".into()) && !l.contains(&"rules".into()),
        "{l:?}"
    );
    // Community has picked its rules channel, whatever its name.
    let w = World::new(43, json!({"world": "community"})).await.unwrap();
    let id = w.d.state().await["info"]["rules_channel_id"].clone();
    let path = format!("/channels/{}", id.as_str().unwrap());
    w.d.as_owner("PATCH", &path, json!({"name": "how-we-play"}))
        .await;
    all_ok(&w.run(one_click()).await);
    let l = w.names("channels").await;
    assert!(!l.contains(&"rules".into()), "{l:?}");
    let news = l.iter().filter(|n| *n == "announcements").count();
    assert_eq!(news, 1);
}

/// Discord refuses to hide a channel that Onboarding shows to new members: it stays open, which the
/// page says before the start, and the rest is hidden.
#[tokio::test]
async fn a_channel_of_onboarding_stays_open() {
    let world = json!({"world": "new", "onboarding": ["general"]});
    let Some(w) = World::new(44, world.clone()).await else {
        return;
    };
    owner_makes(&w, "channels", json!({"name": "chat"})).await;
    let says = w.check(one_click()).await["says"].to_string();
    assert!(
        says.contains("Default Channels") && says.contains("general"),
        "{says}"
    );
    all_ok(&w.run(one_click()).await);
    let refused: Vec<Call> = w.writes().await;
    let refused: Vec<_> = refused.iter().filter(|c| c.status != Some(200)).collect();
    assert!(
        refused.iter().all(|c| c.status.is_some_and(|s| s < 300)),
        "{refused:#?}"
    );
    let quarantined = async |w: &World| {
        let q = w.config().await["antinuke"]["quarantine_role"].clone();
        let s = w.d.state().await;
        let l = w.channel(&s, "general")["permission_overwrites"].clone();
        l.as_array().unwrap().iter().any(|o| o["id"] == q)
    };
    let sees = |s: &Value, name: &str| may(s, w.g, name, &[]) & VIEW != 0;
    let s = w.d.state().await;
    assert!(sees(&s, "general") && !sees(&s, "chat") && quarantined(&w).await);
    assert!(!w.rows().await.contains(&"standard_access".to_string()));
    w.d.clear_calls().await;
    all_ok(&w.run(one_click()).await);
    assert!(w.writes().await.is_empty());

    // Onboarding could not be read: the refusal is met, and all but that part is sent.
    let w = World::new(45, world).await.unwrap();
    w.d.fault(json!([{"routes": "GET /guilds/*/onboarding", "times": null, "status": 403}]))
        .await;
    let v = w.run(one_click()).await;
    assert_eq!(v["state"], "done", "{v:#}");
    assert!(v["left"].to_string().contains("Default Channels"), "{v:#}");
    assert_ne!(may(&w.d.state().await, w.g, "general", &[]) & VIEW, 0);
    assert!(quarantined(&w).await);
}

/// Without Administrator every permission counts that the setup sets, also one that only @everyone
/// gives Brim and that is gone in the end; and Discord hides channels, which is said.
#[tokio::test]
async fn without_administrator_the_setup_says_what_it_needs() {
    let all = ((1u64 << 53) - 1) & !(1 << 3);
    let attach = 1u64 << 15;
    let world = |p: u64| json!({"world": "new", "permissions": p.to_string()});
    let Some(w) = World::new(46, world(all & !attach)).await else {
        return;
    };
    let v = w.check(one_click()).await;
    assert_eq!(v["blocks"][0]["kind"], "permissions", "{v:#}");
    let w = World::new(47, world(all)).await.unwrap();
    let v = w.check(one_click()).await;
    assert!(
        v["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["kind"] != "permissions"),
        "{v:#}"
    );
    assert!(
        v["says"]
            .to_string()
            .contains("does not have Administrator"),
        "{v:#}"
    );
}

/// Verification turned off in the setup is a choice: nothing about it is left to do.
#[tokio::test]
async fn a_part_turned_off_is_not_left_to_do() {
    let Some(w) = World::new(48, json!({"world": "new"})).await else {
        return;
    };
    let mut b = one_click();
    b["set"][0][1] = json!(false);
    b["golden"] = json!(true);
    all_ok(&w.run(b).await);
    assert!(w.still_open().await);
    assert_eq!(w.config().await["catch"]["enabled"], true);
    // The golden channel is open to all when it is on: no row says it is not closed.
    let rows = w.rows().await;
    assert!(!rows.iter().any(|r| r.starts_with("lockdown_")), "{rows:?}");
}

/// Panic Mode has no switch of its own: it is on when a trigger is set.
#[test]
fn panic_mode_counts_as_on_only_with_a_trigger() {
    let on = |c: Value| crate::overview::on(&c, "panic");
    assert!(!on(json!({})) && !on(json!({"panic": {"executors": 0}})));
    assert!(
        on(json!({"panic": {"executors": 3}})) && on(json!({"panic": {"heat_algorithm": true}}))
    );
    assert!(!on(
        json!({"panic": {"executors": 3}, "modules": {"protection": false}})
    ));
}

/// A module switch that only the owner may turn on stays off for a Trusted Admin, and the result
/// says who can.
#[tokio::test]
async fn a_module_switch_of_the_owner_stays_as_it_is() {
    let world = json!({"world": "new", "members": [{"id": 8}]});
    let Some(mut w) = World::new(49, world).await else {
        return;
    };
    w.sql("insert into trusted_admins (guild_id, user_id) values ($1, 8) on conflict do nothing")
        .await;
    w.s.user_id = 8;
    let start =
        json!({"modules": {"protection": false, "logging": false}, "panic": {"executors": 3}});
    let first = Picture::read(&w.st, w.g).await.unwrap();
    let p = design(&w.st, &w.s, w.g, &Setup::default(), first, start)
        .await
        .unwrap();
    let m = &p.config["modules"];
    assert_eq!(
        (&m["protection"], &m["logging"]),
        (&json!(false), &json!(true))
    );
    let text = p.left[0]["text"].as_str().unwrap();
    assert!(
        text.contains("owner") && text.contains("protection"),
        "{text}"
    );
    assert_eq!(p.left.len(), 1, "{:#?}", p.left);
    w.sql("delete from trusted_admins where guild_id = $1")
        .await;
}

/// A wait of hours is said with its time.
#[tokio::test]
async fn a_long_wait_names_its_end() {
    let Some(w) = World::new(50, json!({"world": "new"})).await else {
        return;
    };
    w.d.limit(json!([{"routes": ["POST /guilds/*/channels"], "limit": 0, "per": 20000}]))
        .await;
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    let mut v = w.state().await;
    for _ in 0..400 {
        if v["state"] == "waiting" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        v = w.state().await;
    }
    let until = chrono::Utc::now() + chrono::Duration::seconds(20000);
    let note = v["note"].as_str().unwrap_or_default();
    assert!(
        note.contains(&until.format("on %-d %B").to_string()),
        "{v:#}"
    );
    assert_eq!(v["wait_until"], Value::Null);
    let _ = stop(State(w.st.clone()), w.s.clone(), Path(w.g)).await;
    assert_eq!(w.ended().await["state"], "stopped");
}

/// The server picked its own verification channel, which new members see only by what @everyone may
/// do everywhere. Setup and the Overview's Fix that empty @everyone let them in there first, and
/// when Discord refuses that, @everyone keeps what it has.
#[tokio::test]
async fn a_picked_verification_channel_stays_open_to_new_members() {
    let Some(w) = World::new(71, json!({"world": "new"})).await else {
        return;
    };
    let entry = json!({"name": "entry", "type": 0, "permission_overwrites": []});
    let door = owner_makes(&w, "channels", entry).await;
    let sees = async || {
        let s = w.d.state().await;
        let all = s["channels"].as_array().unwrap();
        let c = all.iter().find(|c| c["id"] == door).unwrap();
        let ows = c["permission_overwrites"].as_array().unwrap();
        let g = w.g.to_string();
        let o = ows.iter().find(|o| o["id"] == g.as_str());
        let bits = |o: &Value| o["allow"].as_str().unwrap().parse::<u64>().unwrap();
        (o.map_or(0, bits) & ENTRY, perms(&s, "@everyone") != 0)
    };
    const ENTRY: u64 = VIEW | (1 << 16);
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["verification.channel", door]));
    all_ok(&w.run(b).await);
    assert_eq!(sees().await, (ENTRY, false), "after setup");
    // As before a setup, with the settings of one.
    let own = format!("/channels/{}/permissions/{}", door.as_str().unwrap(), w.g);
    w.d.as_owner("DELETE", &own, Value::Null).await;
    everyone_may(&w, VIEW | SEND).await;
    let fix = async || {
        let b = serde_json::from_value(json!({"setting": "everyone_to_main"})).unwrap();
        crate::ops::fix(State(w.st.clone()), w.s.clone(), Path(w.g), Json(b)).await
    };
    let to = "PUT /channels/*/permissions/*";
    w.d.fault(json!([{"routes": to, "nth": 1, "status": 403, "code": 50013, "message": "Missing Permissions"}])).await;
    assert!(fix().await.is_err());
    assert_eq!(sees().await, (0, true), "refused");
    let r = fix().await;
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(sees().await, (ENTRY, false), "after the Fix");
}

/// The Overview's Fix that empties @everyone gives the other bots what they lose, as a setup does,
/// and nobody gets what is for Admins.
#[tokio::test]
async fn the_fix_for_everyone_keeps_other_bots_working() {
    let Some(w) = World::new(51, json!({"world": "new", "other_bot": "Music"})).await else {
        return;
    };
    let had = VIEW | SEND | (1 << 20) | (1 << 43) | (1 << 44);
    everyone_may(&w, had).await;
    let crew = owner_makes(&w, "roles", json!({"name": "Crew", "permissions": "0"})).await;
    drag_to_top(&w).await;
    let c = json!({"lockdown": {"main_roles": [crew]}, "verification": {"enabled": true}});
    sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
        .bind(w.g)
        .bind(c)
        .execute(&w.st.db)
        .await
        .unwrap();
    let b = serde_json::from_value(json!({"setting": "everyone_to_main"})).unwrap();
    let r = crate::ops::fix(State(w.st.clone()), w.s.clone(), Path(w.g), Json(b)).await;
    assert!(r.is_ok(), "{:?}", r.err());
    let s = w.d.state().await;
    let have = ["@everyone", "Crew", "Music"].map(|r| perms(&s, r));
    assert_eq!(have, [0, VIEW | SEND | (1 << 20), had]);
}

/// Another bot gets no Member role, so its own role keeps what @everyone gave it.
#[tokio::test]
async fn other_bots_keep_what_everyone_gave_them() {
    let Some(w) = World::new(31, json!({"world": "new", "other_bot": "Music"})).await else {
        return;
    };
    let c = w.check(one_click()).await;
    let says = c["says"].to_string();
    assert!(
        says.contains("moves to the Member role") && says.contains("Mention @everyone"),
        "{says}"
    );
    let had = perms(&w.d.state().await, "@everyone");
    all_ok(&w.run(one_click()).await);
    let s = w.d.state().await;
    let safe = had & !brim_antinuke::DANGEROUS_PERMS;
    assert_eq!(perms(&s, "Music") & safe, safe);
    assert_eq!(perms(&s, "@everyone"), 0);
}

/// One member did not get the role: the channels are hidden, and the result says so.
#[tokio::test]
async fn a_member_without_the_role_is_said() {
    let Some(w) = World::new(33, with_member()).await else {
        return;
    };
    w.bot(BOT_MISSES);
    let v = w.run(one_click()).await;
    let left = v["left"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{v:#}");
    let text = left[0]["text"].as_str().unwrap();
    assert!(text.starts_with("1 of the members"), "{text}");
    assert!(!w.still_open().await);
}

/// Members who came in a raid get no role, and nothing is left to do: the result names how many.
#[tokio::test]
async fn members_of_a_raid_are_said() {
    let Some(w) = World::new(70, with_member()).await else {
        return;
    };
    w.bot(BOT_SAW_RAID);
    let v = w.run(one_click()).await;
    assert_eq!(v["left"], json!([]), "{v:#}");
    let note = v["note"].as_str().unwrap_or_default();
    assert!(note.starts_with("2 of the members"), "{v:#}");
}

/// The id of a channel, a role or a category by its name.
async fn id_of(w: &World, kind: &str, name: &str) -> String {
    let s = w.d.state().await;
    let l = s[kind].as_array().unwrap();
    let x = l.iter().find(|x| x["name"] == name && x["managed"] != true);
    let x = x.unwrap_or_else(|| panic!("no {name} in {kind}"));
    x["id"].as_str().unwrap().to_string()
}

/// Somebody deletes a role or a channel in Discord.
async fn owner_deletes(w: &World, kind: &str, name: &str) {
    let id = id_of(w, kind, name).await;
    let path = match kind {
        "roles" => format!("/guilds/{}/roles/{id}", w.g),
        _ => format!("/channels/{id}"),
    };
    w.d.as_owner("DELETE", &path, Value::Null).await;
    w.st.discord.memo.lock().unwrap().clear();
}

async fn owner_edits(w: &World, channel: &str, body: Value) {
    let path = format!("/channels/{}", id_of(w, "channels", channel).await);
    w.d.as_owner("PATCH", &path, body).await;
    w.st.discord.memo.lock().unwrap().clear();
}

/// The Member role was deleted, and with it all that said who #rules is for. The new one gets it
/// wherever it stands, still to read only. One that somebody closed stays closed and is named.
#[tokio::test]
async fn the_new_member_role_gets_every_channel_of_the_old_one() {
    let Some(w) = World::new(80, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let may_in = async |name: &str| {
        let m = main_role(&w.config().await);
        may(&w.d.state().await, w.g, name, &[m]) & (VIEW | SEND)
    };
    assert_eq!(may_in("rules").await, VIEW);
    owner_edits(&w, "rules", json!({"parent_id": null})).await;
    owner_deletes(&w, "roles", "Member").await;
    let mut b = one_click();
    b["move_loose"] = json!(true);
    all_ok(&w.run(b.clone()).await);
    for name in ["rules", "announcements"] {
        assert_eq!(may_in(name).await, VIEW, "{name}");
    }
    assert_eq!(may_in("general").await, VIEW | SEND);
    for name in ["mod-logs", "staff-chat"] {
        assert_eq!(may_in(name).await & VIEW, 0, "{name}");
    }
    let c = w.check(b.clone()).await;
    assert_eq!((&c["says"], &c["weaker"]), (&json!([]), &json!([])));

    // Closed on purpose while the role lives: it stays so, and setup says it.
    let s = w.d.state().await;
    let member = main_role(&w.config().await).to_string();
    let ows = w.channel(&s, "rules")["permission_overwrites"].as_array();
    let mut ows = ows.unwrap().clone();
    ows.retain(|o| o["id"] != member.as_str());
    owner_edits(&w, "rules", json!({"permission_overwrites": ows})).await;
    let says = w.check(b.clone()).await["says"].to_string();
    assert!(
        says.contains("stay closed") && says.contains(": rules."),
        "{says}"
    );
    all_ok(&w.run(b.clone()).await);
    assert_eq!(may_in("rules").await & VIEW, 0);
    // Also when that role goes later.
    owner_deletes(&w, "roles", "Member").await;
    all_ok(&w.run(b).await);
    assert_eq!(may_in("rules").await & VIEW, 0);
    assert_eq!(may_in("announcements").await, VIEW);
}

/// A lock on one channel is no lock of the server, but its unlock would undo a part of the setup:
/// said before the first change, with the one thing to do.
#[tokio::test]
async fn a_locked_channel_is_said_before_the_first_change() {
    let Some(w) = World::new(81, json!({"world": "new"})).await else {
        return;
    };
    let general: u64 = id_of(&w, "channels", "general").await.parse().unwrap();
    let lock = |state: &'static str| {
        let q =
            "insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'c1', $2, $3)
                 on conflict (guild_id, kind) do update set state = $3";
        let q = sqlx::query(q).bind(w.g);
        q.bind(json!({"kind": {"Channel": general}})).bind(state)
    };
    for (state, says) in [("locked", "#general"), ("unlocking", "ending a lock")] {
        lock(state).execute(&w.st.db).await.unwrap();
        let blocks = w.check(one_click()).await["blocks"].clone();
        let blocks = blocks.as_array().unwrap();
        let b = blocks.iter().find(|b| b["kind"] == "locked");
        let b = b.unwrap_or_else(|| panic!("{state}: {blocks:#?}"));
        assert!(b["text"].as_str().unwrap().contains(says), "{b:#}");
        let start = w.start(one_click()).await.unwrap();
        assert_eq!(start["blocks"], json!(blocks));
        assert!(w.writes().await.is_empty());
    }
    w.sql("delete from lock_snapshots where guild_id = $1")
        .await;
    all_ok(&w.run(one_click()).await);
}

/// Verification counts as on only when the channels were closed: not when Stop came during the wait
/// for the members, and not when Discord refused the last step.
#[tokio::test]
async fn verification_is_on_only_when_the_channels_are_closed() {
    let on = |v: &Value| v["on"].as_array().unwrap().contains(&json!("verification"));
    let Some(w) = World::new(82, with_member()).await else {
        return;
    };
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    let _ = stop(State(w.st.clone()), w.s.clone(), Path(w.g))
        .await
        .unwrap();
    let v = w.ended().await;
    assert_eq!(v["state"], "stopped");
    assert!(w.still_open().await && !on(&v), "{v:#}");

    let w = World::new(83, with_member()).await.unwrap();
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    let refuse = json!([{"routes": "PATCH /channels/*", "nth": 1, "status": 403, "code": 50013, "message": "Missing Permissions"}]);
    w.d.fault(refuse).await;
    w.bot(BOT_WORKS);
    let v = w.ended().await;
    assert_eq!(v["state"], "done", "{v:#}");
    assert!(v["left"].to_string().contains("Member-only"), "{v:#}");
    assert!(!on(&v), "{v:#}");
    // The next run does the rest, and one with nothing left to do says the same.
    for _ in 0..2 {
        let v = w.run(one_click()).await;
        all_ok(&v);
        assert!(on(&v), "{v:#}");
    }
    assert!(!w.still_open().await);
}

/// The Logs category was deleted in Discord: the run that makes it again puts every log channel back
/// into it, and lets the staff in. Not into Text Channels, and none of the server's own.
#[tokio::test]
async fn a_new_logs_category_gets_its_channels_back() {
    let Some(w) = World::new(85, json!({"world": "new"})).await else {
        return;
    };
    let mut b = one_click();
    b["logs"] = json!(["reports", "automod-logs", "discord-logs"]);
    b["move_loose"] = json!(true);
    all_ok(&w.run(b.clone()).await);
    let home = async |w: &World| {
        let s = w.d.state().await;
        let l = s["channels"].as_array().unwrap();
        let mut l: Vec<(String, String)> = l
            .iter()
            .map(|c| {
                let up = l.iter().find(|p| p["id"] == c["parent_id"]);
                let name = |v: &Value| v["name"].as_str().unwrap().to_string();
                (name(c), up.map_or(String::new(), name))
            })
            .collect();
        l.sort();
        l
    };
    let had = home(&w).await;
    let n = had.iter().filter(|c| c.1 == "Logs").count();
    assert!(n >= 5, "{had:?}");
    assert!(!had.iter().any(|c| c.0 == "config-logs"), "{had:?}");
    owner_makes(&w, "channels", json!({"name": "our-logs"})).await;
    owner_deletes(&w, "channels", "Logs").await;
    owner_deletes(&w, "channels", "Staff").await;
    let row = row_of(&w.overview().await, "ticket_log_place");
    let text = row["detail"].as_str().unwrap();
    assert!(
        text.contains("#mod-logs") && text.contains("#reports"),
        "{row:#}"
    );
    assert!(!text.contains("#our-logs"), "{row:#}");
    all_ok(&w.run(b.clone()).await);
    let mut now = home(&w).await;
    let own = ("our-logs".to_string(), "Text Channels".to_string());
    assert!(now.contains(&own), "{now:?}");
    now.retain(|c| *c != own);
    assert_eq!(now, had);
    let l = w.rows().await;
    for id in ["staff_access", "ticket_log_place", "loose_channels"] {
        assert!(!l.contains(&id.to_string()), "{l:?}");
    }
    w.nothing_twice().await;
    w.d.clear_calls().await;
    all_ok(&w.run(b).await);
    assert!(w.writes().await.is_empty());

    // The Fix on the Overview does the same.
    owner_deletes(&w, "channels", "Logs").await;
    let fix = json!({"setting": "ticket_log_place"});
    let _ = crate::ops::press(&w.st, &w.s, w.g, fix).await.unwrap();
    let mut now = home(&w).await;
    now.retain(|c| *c != own);
    assert_eq!(now, had);
}

/// The Staff category was deleted in Discord: the next run makes it again and puts the staff
/// channels back instead of making them twice.
#[tokio::test]
async fn the_staff_channels_come_back_into_a_new_category() {
    let Some(w) = World::new(84, json!({"world": "new"})).await else {
        return;
    };
    let mut b = one_click();
    b["logs"] = json!([]);
    b["admin_chat"] = json!(true);
    all_ok(&w.run(b.clone()).await);
    let had = w.names("channels").await;
    let first = id_of(&w, "channels", "staff-chat").await;
    owner_deletes(&w, "channels", "Staff").await;
    all_ok(&w.run(b.clone()).await);
    assert_eq!(w.names("channels").await, had);
    assert_eq!(id_of(&w, "channels", "staff-chat").await, first);
    let s = w.d.state().await;
    for name in ["staff-chat", "Staff Voice", "admin-chat"] {
        let parent = &w.channel(&s, name)["parent_id"];
        assert_eq!(parent, &w.channel(&s, "Staff")["id"], "{name}");
    }
    let l = w.rows().await;
    assert!(!l.contains(&"staff_access".to_string()), "{l:?}");

    // Put into a category of the server's own: it counts, and stays there.
    let team = json!({"name": "Team", "type": 4, "permission_overwrites": [shut_to(w.g)]});
    let team = owner_makes(&w, "channels", team).await;
    owner_edits(&w, "staff-chat", json!({"parent_id": team})).await;
    all_ok(&w.run(b).await);
    let s = w.d.state().await;
    assert_eq!(w.channel(&s, "staff-chat")["parent_id"], team);
    w.nothing_twice().await;
}

/// Verification goes off after a setup: nothing gives new members the role that opens the channels.
/// The setup says so before it starts, the Overview has a red row that the Keep of the part does not
/// hide, its own Keep is a person's choice and ends with verification on, its Fix turns that on, and nothing moves the permissions of @everyone meanwhile.
#[tokio::test]
async fn closed_channels_with_verification_off_are_a_fault() {
    let Some(w) = World::new(86, json!({"world": "new"})).await else {
        return;
    };
    let press = async |b: Value| crate::ops::press(&w.st, &w.s, w.g, b).await;
    let old_page = json!({"setting": "keep_row", "role_id": "module_verification", "shown": "x"});
    let old_shut = json!({"setting": "keep_row", "role_id": "members_shut", "shown": "x"});
    all_ok(&w.run(one_click()).await);
    let all = w.overview().await;
    assert!(all.iter().all(|r| r["id"] != "members_shut"));
    // The part is on, so a page from before has nothing to keep.
    assert!(press(old_page).await.is_err() && press(old_shut).await.is_err());

    let mut off = one_click();
    off["set"] = json!([["verification.enabled", false]]);
    let says = w.check(off.clone()).await["says"].to_string();
    assert!(says.contains("New members see no channels"), "{says}");
    assert_eq!(w.run(off).await["state"], "done");
    everyone_may(&w, VIEW | SEND).await;
    let rows = w.overview().await;
    let row = row_of(&rows, "members_shut");
    assert_eq!(row["severity"], "bad", "{row:#}");
    // Another bot may give the role at the join: Brim cannot see that, so a person can say it.
    assert!(
        row["keep"]["setting"] == "keep_row" && row["fix"]["all"] == false,
        "{row:#}"
    );
    let _ = press(row["keep"].clone()).await.unwrap();
    let kept = w.overview().await;
    assert_eq!(row_of(&kept, "members_shut")["severity"], "ok");
    assert!(kept.iter().all(|r| r["id"] != "module_verification"));
    // It is about this role: another main role is a new question.
    let role = format!("/guilds/{}/roles/{}", w.g, main_role(&w.config().await));
    w.d.as_owner("PATCH", &role, json!({"name": "Crew"})).await;
    let l = w.overview().await;
    assert_eq!(row_of(&l, "members_shut")["severity"], "bad");
    w.d.as_owner("PATCH", &role, json!({"name": "Member"}))
        .await;
    assert_eq!(
        row_of(&w.overview().await, "members_shut")["severity"],
        "ok"
    );
    assert!(rows.iter().all(|r| r["id"] != "module_verification"));
    let every = row_of(&rows, "everyone_perms");
    assert!(every["fix"].is_null(), "{every:#}");
    assert!(every["detail"]
        .as_str()
        .unwrap()
        .contains("verification is off"));
    assert!(press(json!({"setting": "everyone_to_main"})).await.is_err());
    assert_ne!(perms(&w.d.state().await, "@everyone"), 0);

    let r = press(json!({"setting": row["fix"]["setting"]})).await;
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(w.config().await["verification"]["enabled"], true);
    let all = w.overview().await;
    assert!(all.iter().all(|r| r["id"] != "members_shut"));
    // Off again: the Keep ended when verification went on.
    let mut c = w.config().await;
    c["verification"]["enabled"] = json!(false);
    save(&w, c).await;
    let l = w.overview().await;
    assert_eq!(row_of(&l, "members_shut")["severity"], "bad");
}

/// Verification with Website is turned on from the Overview: its Action goes to Nothing, which
/// Website needs, or the save is refused.
#[tokio::test]
async fn the_fix_turns_on_a_verification_with_website() {
    let Some(w) = World::new(89, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let mut c = w.config().await;
    c["verification"]["enabled"] = json!(false);
    c["verification"]["mode"] = json!("Web");
    c["verification"].as_object_mut().unwrap().remove("on_fail");
    save(&w, c).await;
    let on = json!({"setting": "enable_verification"});
    let r = crate::ops::press(&w.st, &w.s, w.g, on).await;
    assert!(r.is_ok(), "{:?}", r.err());
    let c = w.config().await;
    assert_eq!(c["verification"]["enabled"], true);
    assert_eq!(c["verification"]["on_fail"], "Nothing");
}

/// Somebody saves the settings on another page.
async fn save(w: &World, c: Value) {
    let mut tx = w.st.db.begin().await.unwrap();
    let v = w.version().await;
    store::commit(&mut tx, w.g, v, &c, 7).await.unwrap();
    tx.commit().await.unwrap();
}

/// Every row that offers a Keep takes it, and "Leave them" in the setup is the Keep of the
/// channels outside a category.
#[tokio::test]
async fn every_keep_that_is_offered_is_taken() {
    let Some(w) = World::new(87, json!({"world": "new"})).await else {
        return;
    };
    w.sql("delete from overview_kept where guild_id = $1").await;
    let press = async |b: Value| crate::ops::press(&w.st, &w.s, w.g, b).await;
    for name in ["one", "two"] {
        owner_makes(&w, "channels", json!({"name": name, "parent_id": null})).await;
    }
    let offers = async || -> Vec<Value> {
        let l = w.overview().await;
        l.into_iter()
            .filter(|r| r["keep"]["setting"] == "keep_row")
            .collect()
    };
    let all = offers().await;
    let ids: Vec<&str> = all.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert!(
        ids.contains(&"loose_channels") && ids.contains(&"backups_off"),
        "{ids:?}"
    );
    for r in &all {
        let k = &r["keep"];
        let b = json!({"setting": k["setting"], "role_id": k["role_id"], "shown": k["shown"]});
        let done = press(b).await;
        assert!(done.is_ok(), "{}: {:?}", r["id"], done.err());
    }
    assert!(offers().await.is_empty());

    w.sql("delete from overview_kept where guild_id = $1").await;
    all_ok(&w.run(one_click()).await);
    let r = row_of(&w.overview().await, "loose_channels");
    assert_eq!(r["severity"], "ok", "{r:#}");
    // One more is another question.
    let three = json!({"name": "three", "parent_id": null});
    owner_makes(&w, "channels", three).await;
    let r = row_of(&w.overview().await, "loose_channels");
    assert_eq!(r["severity"], "warn", "{r:#}");
    w.sql("delete from overview_kept where guild_id = $1").await;
}

/// The Fix made the log channel and Discord then refused a staff role: it says what is made and what
/// is left, and the channel is saved.
#[tokio::test]
async fn a_fix_says_what_it_made_when_a_later_part_is_refused() {
    let Some(w) = World::new(88, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let mut c = w.config().await;
    c["logging"]["routes"]["report"] = Value::Null;
    c["logging"]["fallback"] = Value::Null;
    save(&w, c).await;
    // New staff role: it is let into the categories by this press too.
    let team = json!({"name": "Team", "permissions": "0"});
    let team = owner_makes(&w, "roles", team).await;
    w.sql("insert into permits (guild_id, name, rank, perms) values ($1, 'Team', 9, '{ban}')")
        .await;
    sqlx::query("insert into permit_roles (permit_id, guild_id, role_id) select id, $1, $2 from permits where guild_id = $1 and name = 'Team'")
        .bind(w.g).bind(team.as_str().unwrap().parse::<i64>().unwrap()).execute(&w.st.db).await.unwrap();
    let refuse = json!([{"routes": "PUT /channels/*/permissions/*", "nth": 1, "status": 403, "code": 50013, "message": "Missing Permissions"}]);
    w.d.fault(refuse).await;
    let r = crate::ops::press(&w.st, &w.s, w.g, json!({"setting": "report_log_channel"})).await;
    let Err(ApiError::BadRequest(why)) = r else {
        panic!("{r:?}");
    };
    assert!(why.starts_with("Brim made #reports, but"), "{why}");
    assert!(w.config().await["logging"]["routes"]["report"].is_string());
    w.sql("delete from permits where guild_id = $1").await;
}

/// A run that panics takes its heartbeat with it, so its row gets old and another run may go on.
#[tokio::test]
async fn the_heartbeat_ends_with_a_run_that_panics() {
    let beats = Arc::new(AtomicU8::new(0));
    let count = beats.clone();
    let run = tokio::spawn(async move {
        let _beat = Beat(tokio::spawn(async move {
            loop {
                count.fetch_add(1, SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }));
        tokio::time::sleep(Duration::from_millis(30)).await;
        panic!("on purpose");
    });
    assert!(run.await.is_err());
    tokio::time::sleep(Duration::from_millis(20)).await;
    let then = beats.load(SeqCst);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(then > 0 && beats.load(SeqCst) == then);
}

/// Verification goes on only once its button is there and seen. Without it the setup leaves it off,
/// nobody is timed and no channel closes, also after Stop and over a restart; one that worked before
/// stays on.
#[tokio::test]
async fn verification_waits_for_its_button() {
    let Some(w) = World::new(200, json!({"world": "new"})).await else {
        return;
    };
    let on = async |w: &World| w.config().await["verification"]["enabled"] == true;
    let saved = async |w: &World| {
        while !w.config().await["verification"]["channel"].is_string() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    // Stop while the bot has not posted it.
    w.bot(BOT_AWAY);
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    saved(&w).await;
    assert!(!on(&w).await, "no button yet");
    let _ = stop(State(w.st.clone()), w.s.clone(), Path(w.g))
        .await
        .unwrap();
    assert_eq!(w.ended().await["state"], "stopped");
    assert!(!on(&w).await && w.still_open().await);
    // The bot comes back later: nobody waits for that button now.
    let asked = async || -> Option<i64> {
        let q = "select verify_panel from config_handled where guild_id = $1";
        let q = sqlx::query_scalar(q).bind(w.g);
        q.fetch_one(&w.st.db).await.unwrap()
    };
    assert_eq!(asked().await, None);

    // A restart in that wait.
    assert_eq!(w.start(one_click()).await.unwrap()["started"], true);
    while asked().await != Some(setup_run::PANEL_ASKED) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    resume(&w).await;
    // The run of before sees after a second that it lost its row: it must not take back the question
    // that the new one asked.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!on(&w).await);
    w.bot(BOT_WORKS);
    all_ok(&w.ended().await);
    assert!(on(&w).await && !w.still_open().await);
    w.nothing_twice().await;

    // It worked before, and the bot is away for this run.
    w.bot(BOT_NO_BUTTON);
    let v = w.run(one_click()).await;
    assert!(on(&w).await, "{v:#}");
    let left = v["left"].to_string();
    assert!(
        left.contains("Verify button") && !left.contains("is not on yet"),
        "{left}"
    );
}

/// A server with nobody in it but its owner: no role is given, no job waits for it, and the setup
/// does not wait for one. Bots and people with Administrator see every channel anyway.
#[tokio::test]
async fn on_a_blank_server_nobody_is_given_a_role() {
    let others = || json!({"world": "new", "members": [{"id": 60, "bot": true}]});
    for (n, world) in [(201, json!({"world": "new"})), (202, others())] {
        let Some(w) = World::new(n, world).await else {
            return;
        };
        // It never has time for the pass, so a run that asked for one would not end well.
        w.bot(BOT_BUSY);
        let says = w.check(one_click()).await["says"].to_string();
        assert!(
            !says.contains("who are here") && !says.contains("who is here"),
            "{says}"
        );
        all_ok(&w.run(one_click()).await);
        assert!(!w.still_open().await);
        for kind in [brim_core::verify_pass::KIND, "verify_sweep"] {
            assert_eq!(w.jobs(kind).await, 0, "{kind}");
        }
        let done: bool =
            sqlx::query_scalar("select granted from verify_started where guild_id = $1")
                .bind(w.g)
                .fetch_one(&w.st.db)
                .await
                .unwrap();
        assert!(done, "no later sweep asks for it");
        // Only Brim itself gets one: its own colour.
        let me = format!("/members/{}/", w.st.discord.bot_id().await.unwrap());
        let mut gives = w.writes().await;
        gives.retain(|c| c.path.contains("/members/") && !c.path.contains(&me));
        assert!(gives.is_empty(), "{gives:#?}");
    }
    // With people here it stays, and the question before the start says why and for how many.
    let w = World::new(203, with_member()).await.unwrap();
    let says = w.check(one_click()).await["says"].to_string();
    assert!(
        says.contains("1 person who is here now gets the role Member"),
        "{says}"
    );
    all_ok(&w.run(one_click()).await);
    let says = w.check(one_click()).await["says"].to_string();
    assert!(!says.contains("here now"), "they have it: {says}");
}

/// The state that version 2.0.14 left: the Member role holds Mention @everyone, so Brim gives it to
/// nobody, the channels are closed, and there is no verification channel. The Overview says what is
/// wrong, and one Fix repairs it.
#[tokio::test]
async fn a_server_with_a_dangerous_member_role_gets_a_way_out() {
    let Some(w) = World::new(204, json!({"world": "new"})).await else {
        return;
    };
    let had = perms(&w.d.state().await, "@everyone");
    all_ok(&w.run(one_click()).await);
    let safe = perms(&w.d.state().await, "Member");
    let role = format!("/guilds/{}/roles/{}", w.g, main_role(&w.config().await));
    let old = json!({"permissions": had.to_string()});
    w.d.as_owner("PATCH", &role, old).await;
    owner_deletes(&w, "channels", "verification").await;
    let mut c = w.config().await;
    c["verification"]["channel"] = Value::Null;
    save(&w, c).await;
    w.sql("update verify_started set granted = false, roles = null, pass_roles = null, refused = 'x', refused_at = now() where guild_id = $1").await;
    w.sql("delete from config_handled where guild_id = $1")
        .await;

    let rows = w.overview().await;
    let row = row_of(&rows, "way_in");
    assert_eq!(row["severity"], "bad", "{row:#}");
    let text = row["detail"].as_str().unwrap();
    assert!(
        text.contains("The role Member has Mention @everyone"),
        "{text}"
    );
    assert!(rows.iter().all(|r| r["id"] != "given_role_verification"));
    // Without the bot it says that the button is missing, and what it did stays.
    w.bot(BOT_AWAY);
    let Err(ApiError::BadRequest(why)) = w.press("way_in").await else {
        panic!("no button, so it is not done");
    };
    assert!(why.contains("Verify button"), "{why}");
    w.bot(BOT_WORKS);
    // Discord refuses the role once.
    w.d.as_owner("PATCH", &role, json!({"permissions": had.to_string()}))
        .await;
    w.st.discord.memo.lock().unwrap().clear();
    let no = json!([{"routes": "PATCH /guilds/*/roles/*", "nth": 1, "status": 403, "code": 50013}]);
    w.d.fault(no).await;
    let r = w.press("way_in").await;
    assert!(
        matches!(&r, Err(ApiError::BadRequest(y)) if y.contains("role Member")),
        "{r:?}"
    );
    let r = w.press("way_in").await;
    assert!(r.is_ok(), "{r:?}");
    let s = w.d.state().await;
    assert_eq!(perms(&s, "Member"), safe);
    let c = w.config().await;
    assert_eq!(
        c["verification"]["channel"],
        w.channel(&s, "verification")["id"]
    );
    assert_eq!(c["verification"]["enabled"], true);
    assert_ne!(may(&s, w.g, "verification", &[]) & VIEW, 0);
    w.nothing_twice().await;
    let left = w.rows().await;
    assert!(!left.contains(&"way_in".into()), "{left:?}");
    all_ok(&w.run(one_click()).await);
}

/// Fix issues on the Lockdown page is Brim's own change: the saved layout takes it.
#[tokio::test]
async fn fix_issues_is_taken_into_the_saved_layout() {
    let Some(w) = World::new(252, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let main = main_role(&w.config().await);
    let lets = json!({"id": main.to_string(), "type": 0, "allow": SEND.to_string(), "deny": "0"});
    let body = json!({"name": "leak", "permission_overwrites": [lets]});
    owner_makes(&w, "channels", body).await;
    w.st.discord.memo.lock().unwrap().clear();
    w.sql("delete from server_layouts where guild_id = $1")
        .await;
    let s = w.d.state().await;
    let img = crate::recovery::live_image(w.g, &s["roles"], &s["channels"]);
    sqlx::query("insert into server_layouts (guild_id, version, image, source, created_by) values ($1, 1, $2, 'capture', 7)")
        .bind(w.g).bind(sqlx::types::Json(img)).execute(&w.st.db).await.unwrap();
    let rows = w.overview().await;
    let fix = rows
        .iter()
        .map(|r| &r["fix"])
        .find(|f| f["setting"] == crate::lockdown::FIX)
        .unwrap_or_else(|| panic!("no lockdown row: {rows:#?}"));
    let pick = serde_json::from_value(json!({"shown": [fix["shown"]]})).unwrap();
    let _ = crate::lockdown::fix(
        State(w.st.clone()),
        w.s.clone(),
        Path(w.g),
        Some(Json(pick)),
    )
    .await
    .unwrap();
    let saved: sqlx::types::Json<Value> = sqlx::query_scalar(
        "select image from server_layouts where guild_id = $1 order by version desc limit 1",
    )
    .bind(w.g)
    .fetch_one(&w.st.db)
    .await
    .unwrap();
    let s = w.d.state().await;
    let live = serde_json::to_value(crate::recovery::live_image(
        w.g,
        &s["roles"],
        &s["channels"],
    ));
    let leak = |img: &Value| {
        let list = img["channels"].as_array().unwrap();
        list.iter().find(|c| c["name"] == "leak").unwrap()["overwrites"].clone()
    };
    assert_eq!(
        leak(&saved.0),
        leak(&live.unwrap()),
        "the layout holds the fix"
    );
    w.sql("delete from server_layouts where guild_id = $1")
        .await;
}

/// A Repair that only changes the role in Discord saves no settings, and still says what it did.
#[tokio::test]
async fn a_repair_of_the_role_alone_goes_to_history() {
    let Some(w) = World::new(251, with_member()).await else {
        return;
    };
    let had = perms(&w.d.state().await, "@everyone");
    all_ok(&w.run(one_click()).await);
    let role = format!("/guilds/{}/roles/{}", w.g, main_role(&w.config().await));
    let old = json!({"permissions": had.to_string()});
    w.d.as_owner("PATCH", &role, old).await;
    w.st.discord.memo.lock().unwrap().clear();
    let lines = async || -> Vec<String> {
        sqlx::query_scalar("select text from dashboard_audit where guild_id = $1 order by id")
            .bind(w.g)
            .fetch_all(&w.st.db)
            .await
            .unwrap()
    };
    let (before, version) = (lines().await.len(), w.config().await);
    assert!(w.press("way_in").await.is_ok());
    assert_eq!(w.config().await, version, "no setting changed");
    let new = lines().await.split_off(before);
    assert!(new.iter().any(|l| l.contains("repaired")), "{new:?}");
}

/// Brim could give the role to nobody, and people joined since: once it can, a setup and the Repair
/// count everyone who is here now, or those people lose the channels. A pass that ended well stays.
#[tokio::test]
async fn members_who_joined_while_no_role_could_be_given_get_it() {
    for (n, by_setup, refused) in [(237, true, true), (238, false, true), (239, true, false)] {
        let Some(w) = World::new(n, with_member()).await else {
            return;
        };
        let had = perms(&w.d.state().await, "@everyone");
        all_ok(&w.run(one_click()).await);
        w.sql("update verify_started set on_at = now() - interval '9 days' where guild_id = $1")
            .await;
        if refused {
            let role = format!("/guilds/{}/roles/{}", w.g, main_role(&w.config().await));
            let old = json!({"permissions": had.to_string()});
            w.d.as_owner("PATCH", &role, old).await;
            w.st.discord.memo.lock().unwrap().clear();
            w.sql("update verify_started set granted = false, roles = null, pass_roles = null, refused = 'x', refused_at = now() where guild_id = $1").await;
        }
        match by_setup {
            true => all_ok(&w.run(one_click()).await),
            false => assert!(w.press("way_in").await.is_ok()),
        }
        let row = async || -> (bool, bool) {
            sqlx::query_as("select granted, on_at > now() - interval '1 day' from verify_started where guild_id = $1")
                .bind(w.g)
                .fetch_one(&w.st.db)
                .await
                .unwrap()
        };
        for _ in 0..100 {
            if row().await.0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(row().await, (true, refused), "{n}");
    }
}

/// Verification has its switch on and only its module off: the Fix leaves it off until the button is
/// there, as for one with its switch off.
#[tokio::test]
async fn a_verification_with_only_its_module_off_waits_for_its_button() {
    let Some(w) = World::new(240, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let mut c = w.config().await;
    c["modules"]["server_joins"] = json!(false);
    save(&w, c).await;
    w.sql("update verify_started set on_at = now() - interval '9 days' where guild_id = $1")
        .await;
    w.bot(BOT_AWAY);
    let r = w.press("enable_verification").await;
    assert!(
        matches!(&r, Err(ApiError::BadRequest(y)) if y.contains("still off")),
        "{r:?}"
    );
    let on = |c: Value| crate::overview::on(&c, "verification");
    assert!(!on(w.config().await));
    w.bot(BOT_WORKS);
    let r = w.press("enable_verification").await;
    assert!(r.is_ok(), "{r:?}");
    assert!(on(w.config().await));
    let begun: bool = sqlx::query_scalar(
        "select on_at > now() - interval '1 day' from verify_started where guild_id = $1",
    )
    .bind(w.g)
    .fetch_one(&w.st.db)
    .await
    .unwrap();
    assert!(begun, "who is here now was here before it");
}

/// The Fix that turns verification on goes the way of a setup: the channel, the button, and only then
/// verification. When a part fails it stays off, and the next press makes nothing twice.
#[tokio::test]
async fn the_fix_turns_verification_on_after_its_button() {
    let Some(w) = World::new(205, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    owner_deletes(&w, "channels", "verification").await;
    let mut c = w.config().await;
    c["verification"]["enabled"] = json!(false);
    c["verification"]["channel"] = Value::Null;
    save(&w, c).await;
    let on = async || w.config().await["verification"]["enabled"] == true;
    let no = json!([{"routes": "POST /guilds/*/channels", "nth": 1, "status": 403, "code": 50013}]);
    w.d.fault(no).await;
    assert!(w.press("enable_verification").await.is_err());
    assert!(!on().await);
    for how in [BOT_AWAY, BOT_NO_BUTTON] {
        w.bot(how);
        let r = w.press("enable_verification").await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(y)) if y.contains("still off")),
            "{r:?}"
        );
        assert!(!on().await);
    }
    w.d.limit(json!([{"routes": ["GET /guilds/*/channels"], "limit": 1, "per": 1.5}]))
        .await;
    w.bot(BOT_WORKS);
    let r = w.press("enable_verification").await;
    assert!(r.is_ok(), "{r:?}");
    assert!(on().await);
    w.nothing_twice().await;
}

/// The Member role is gone and its Fix makes a new one: @everyone was emptied by the setup, so the
/// role holds what a member needs. One that an older Fix made with nothing is repaired, by the row's
/// Fix and by a setup.
#[tokio::test]
async fn a_new_member_role_lets_members_talk() {
    let Some(w) = World::new(206, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    owner_deletes(&w, "roles", "Member").await;
    let r = w.press("member_role").await;
    assert!(r.is_ok(), "{r:?}");
    let set = brim_antinuke::security::MEMBER_SET;
    assert_eq!(perms(&w.d.state().await, "Member"), set);
    for by_setup in [false, true] {
        // As the older Fix made it: nobody noted that it is Brim's.
        let id = id_of(&w, "roles", "Member").await;
        let role = format!("/guilds/{}/roles/{id}", w.g);
        w.d.as_owner("PATCH", &role, json!({"permissions": "0"}))
            .await;
        w.st.discord.memo.lock().unwrap().clear();
        sqlx::query("update auto_setup_runs set made = jsonb_set(made, '{roles}', (made->'roles') - $2) where guild_id = $1")
            .bind(w.g).bind(&id).execute(&w.st.db).await.unwrap();
        let rows = w.overview().await;
        let row = row_of(&rows, "way_in");
        assert!(
            row["detail"]
                .as_str()
                .unwrap()
                .contains("has no permissions"),
            "{row:#}"
        );
        match by_setup {
            true => assert_eq!(w.run(one_click()).await["state"], "done"),
            false => assert!(w.press("way_in").await.is_ok()),
        }
        assert_eq!(perms(&w.d.state().await, "Member"), set, "{by_setup}");
    }
    // @everyone was closed by the server itself: a new role would be a way to nowhere.
    let w = World::new(207, json!({"world": "new"})).await.unwrap();
    everyone_may(&w, SEND).await;
    save(&w, json!({"verification": {"enabled": true}})).await;
    let r = w.press("member_role").await;
    assert!(
        matches!(&r, Err(ApiError::BadRequest(y)) if y.contains("role of yours")),
        "{r:?}"
    );
    assert!(w.writes().await.is_empty());
}

/// An Information category that members cannot see is the server's own: it stays closed with its
/// channels and is named, and Brim puts its channels for members in one of its own.
#[tokio::test]
async fn an_information_category_closed_to_members_stays_closed() {
    let Some(w) = World::new(208, json!({"world": "new"})).await else {
        return;
    };
    let crew = owner_makes(&w, "roles", json!({"name": "Crew", "permissions": "0"})).await;
    let lets = json!({"id": crew, "type": 0, "allow": "1024", "deny": "0"});
    let ows = json!([shut_to(w.g), lets]);
    let cat = json!({"name": "Information", "type": 4, "permission_overwrites": ows});
    let cat = owner_makes(&w, "channels", cat).await;
    let plans = json!({"name": "staff-plans", "parent_id": cat, "permission_overwrites": ows});
    owner_makes(&w, "channels", plans).await;
    // Also when an older setup took it over.
    save(&w, json!({"catch": {"category": cat}})).await;
    for n in 0..2 {
        let says = w.check(one_click()).await["says"].to_string();
        assert!(
            says.contains("stay closed") && says.contains("Information"),
            "{says}"
        );
        w.d.clear_calls().await;
        all_ok(&w.run(one_click()).await);
        assert!(
            n == 0 || w.writes().await.is_empty(),
            "nothing is left to do"
        );
        let (s, c) = (w.d.state().await, w.config().await);
        let member = main_role(&c);
        assert_eq!(may(&s, w.g, "staff-plans", &[member]) & VIEW, 0);
        assert_ne!(c["catch"]["category"], cat);
        for name in ["announcements", "rules"] {
            assert_eq!(w.channel(&s, name)["parent_id"], c["catch"]["category"]);
            assert_ne!(may(&s, w.g, name, &[member]) & VIEW, 0, "{name}");
        }
        let l = s["channels"].as_array().unwrap();
        let old = l.iter().find(|c| c["id"] == cat).unwrap();
        let sees = |o: &Value| o["id"] == *member.to_string() && plan::sees(o);
        let ows = old["permission_overwrites"].as_array().unwrap();
        assert!(!ows.iter().any(sees));
    }
}

/// Two main roles, and a channel for one of them. When that role is deleted, the other does not get
/// the channel: it never was one for all members, by the notes and by the saved layout.
#[tokio::test]
async fn a_channel_of_one_main_role_is_not_handed_to_the_other() {
    for (n, layout) in [(209, false), (210, true)] {
        let Some(w) = World::new(n, json!({"world": "new"})).await else {
            return;
        };
        w.sql("delete from server_layouts where guild_id = $1")
            .await;
        let may_all = (VIEW | SEND).to_string();
        let role = |name: &str| json!({"name": name, "permissions": may_all});
        let crew = owner_makes(&w, "roles", role("Crew")).await;
        let vip = owner_makes(&w, "roles", role("VIP")).await;
        drag_to_top(&w).await;
        w.st.discord.memo.lock().unwrap().clear();
        let lets = json!({"id": vip, "type": 0, "allow": "1024", "deny": "0"});
        let lounge = json!({"name": "vip-lounge", "permission_overwrites": [shut_to(w.g), lets]});
        owner_makes(&w, "channels", lounge).await;
        let mut b = one_click();
        let set = b["set"].as_array_mut().unwrap();
        set.push(json!(["lockdown.main_roles", [crew, vip]]));
        set.push(json!(["verification.roles", [crew]]));
        let v = w.run(b).await;
        assert_eq!(v["state"], "done");
        if layout {
            let s = w.d.state().await;
            let img = crate::recovery::live_image(w.g, &s["roles"], &s["channels"]);
            sqlx::query("insert into server_layouts (guild_id, version, image, source, created_by) values ($1, 1, $2, 'capture', 7)")
                .bind(w.g).bind(sqlx::types::Json(img)).execute(&w.st.db).await.unwrap();
        }
        let crew: u64 = crew.as_str().unwrap().parse().unwrap();
        let sees = async |name: &str| may(&w.d.state().await, w.g, name, &[crew]) & VIEW != 0;
        assert!(sees("general").await && !sees("vip-lounge").await, "{v:#}");
        owner_deletes(&w, "roles", "VIP").await;
        assert_eq!(w.run(one_click()).await["state"], "done");
        assert!(sees("general").await);
        assert!(!sees("vip-lounge").await, "saved layout: {layout}");
        w.sql("delete from server_layouts where guild_id = $1")
            .await;
    }
}

/// Another role is picked as main role and for verification: Brim opened every channel for the one
/// before. The Overview says that new members see nothing, and its Fix, or a setup, gives the new role
/// what Brim opened, and nothing that somebody else opened for the old one.
#[tokio::test]
async fn another_member_role_gets_what_brim_opened() {
    for (n, by_setup) in [(211, false), (212, true)] {
        let Some(w) = World::new(n, json!({"world": "new"})).await else {
            return;
        };
        all_ok(&w.run(one_click()).await);
        let old = main_role(&w.config().await);
        let lets = json!({"id": old.to_string(), "type": 0, "allow": "1024", "deny": "0"});
        let own = json!({"name": "old-crowd", "permission_overwrites": [shut_to(w.g), lets]});
        owner_makes(&w, "channels", own).await;
        let crew = owner_makes(&w, "roles", json!({"name": "Crew", "permissions": "0"})).await;
        drag_to_top(&w).await;
        w.st.discord.memo.lock().unwrap().clear();
        let mut c = w.config().await;
        c["verification"]["roles"] = json!([crew]);
        // Only verification has it: which role is right is a person's choice.
        save(&w, c.clone()).await;
        let row = row_of(&w.overview().await, "way_in");
        assert!(row["fix"].is_null() && row["severity"] == "bad", "{row:#}");
        assert!(row["steps"].to_string().contains("main role"), "{row:#}");
        c["lockdown"]["main_roles"] = json!([crew]);
        save(&w, c.clone()).await;
        let row = row_of(&w.overview().await, "way_in");
        let text = row["detail"].as_str().unwrap();
        assert!(
            row["severity"] == "bad" && text.contains("opens no channel"),
            "{row:#}"
        );
        let at = Picture::read(&w.st, w.g).await.unwrap();
        assert!(opens_nothing(&w.st, &c, &at, w.g).await);
        match by_setup {
            true => all_ok(&w.run(one_click()).await),
            false => assert!(w.press("way_in").await.is_ok()),
        }
        let s = w.d.state().await;
        let crew: u64 = crew.as_str().unwrap().parse().unwrap();
        let sees = |name: &str| may(&s, w.g, name, &[crew]) & (VIEW | SEND);
        assert_eq!(sees("general"), VIEW | SEND);
        assert_eq!(sees("rules"), VIEW);
        assert_eq!(sees("golden-channel"), VIEW | SEND);
        for name in ["old-crowd", "mod-logs", "staff-chat", "verification"] {
            assert_eq!(sees(name) & VIEW, 0, "{name}");
        }
        let left = w.rows().await;
        assert!(!left.contains(&"way_in".into()), "{left:?}");
    }
}

/// Every permission but Administrator and Manage Roles.
const ALL_BUT_ROLES: u64 = ((1 << 53) - 1) & !(1 << 3) & !(1 << 28);

/// The owner gives Brim's own role these permissions.
async fn brim_may(w: &World, perms: u64) {
    let path = format!("/guilds/{}/roles/{}", w.g, w.d.bot_role);
    let b = json!({"permissions": perms.to_string()});
    w.d.as_owner("PATCH", &path, b).await;
    w.st.discord.memo.lock().unwrap().clear();
}

/// The names of the roles that count for a place, highest first.
async fn order_of(w: &World, of: &[&str]) -> Vec<String> {
    let l = w.ranked().await.into_iter().map(|x| x.0);
    l.filter(|n| of.contains(&n.as_str())).collect()
}

/// A quarantine role that the server made keeps its place. Right under Brim, Brim's own roles go
/// below it; lower, it is a row whose Fix the next setup leaves as it is.
#[tokio::test]
async fn a_picked_quarantine_role_keeps_its_place() {
    for (n, first) in [(96, true), (97, false)] {
        let world = json!({"world": "new", "other_bot": "Music"});
        let Some(w) = World::new(n, world).await else {
            return;
        };
        // The older role stands higher.
        let made = match first {
            true => ["Jail", "VIP"],
            false => ["VIP", "Jail"],
        };
        let mut ids = BTreeMap::new();
        for name in made {
            let b = json!({"name": name, "permissions": "0"});
            ids.insert(name, owner_makes(&w, "roles", b).await);
        }
        drag_to_top(&w).await;
        save(&w, json!({"antinuke": {"quarantine_role": ids["Jail"]}})).await;
        all_ok(&w.run(one_click()).await);
        let row = async || {
            let l = w.rows().await;
            l.contains(&"quarantine_not_right_under".to_string())
        };
        let names = ["Music", "Jail", "Owner", "Moderators", "VIP", "Member"];
        if !first {
            let low = ["Owner", "Moderators", "Music", "VIP", "Jail", "Member"];
            assert_eq!(order_of(&w, &names).await, low);
            assert!(row().await);
            let fix = json!({"role_id": ids["Jail"], "move_under_bot": true});
            brim_may(&w, ALL_BUT_ROLES).await;
            let r = crate::ops::press(&w.st, &w.s, w.g, fix.clone()).await;
            let say = format!("{:?}", r.err());
            assert!(say.contains(brim_core::roles::NO_MANAGE), "{say}");
            brim_may(&w, 8).await;
            let r = crate::ops::press(&w.st, &w.s, w.g, fix).await;
            assert!(r.is_ok(), "{:?}", r.err());
            assert_eq!(order_of(&w, &names).await[0], "Jail");
        } else {
            assert_eq!(order_of(&w, &names).await, names);
        }
        assert!(!row().await);
        w.d.clear_calls().await;
        all_ok(&w.run(one_click()).await);
        let again = w.writes().await;
        assert!(again.is_empty(), "{again:#?}");
        assert!(!row().await);
    }
}

/// A staff role that a setup makes goes right below the lowest role of a higher level that the
/// server made.
#[tokio::test]
async fn a_new_staff_role_goes_below_the_servers_own_higher_ones() {
    let Some(w) = World::new(98, json!({"world": "new"})).await else {
        return;
    };
    let mut ids = BTreeMap::new();
    for name in ["VIP", "Boss", "Helper boss", "Gamer"] {
        let b = json!({"name": name, "permissions": "0"});
        ids.insert(name, owner_makes(&w, "roles", b).await);
    }
    drag_to_top(&w).await;
    let permits = json!({"eo": [], "ta": [], "custom": [
        {"name": "Admins", "rank": 2, "perms": ["ban"], "roles": [ids["Boss"], ids["Helper boss"]]},
        {"name": "Moderators", "rank": 1, "perms": ["warn"], "roles": []},
    ]});
    let mut tx = w.st.db.begin().await.unwrap();
    store::write_permits(&mut tx, w.g, &permits, 7)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    all_ok(&w.run(one_click()).await);
    let have: Vec<String> = w.ranked().await.into_iter().map(|x| x.0).collect();
    let want = [
        "Brim",
        "Quarantine",
        "Brim",
        "Owner",
        "Trusted Admin",
        "VIP",
        "Boss",
        "Helper boss",
        "Moderators",
        "Gamer",
        "Member",
        "@everyone",
    ];
    assert_eq!(have, want);
    w.d.clear_calls().await;
    all_ok(&w.run(one_click()).await);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
}

/// Brim loses Manage Roles after its roles are made: the refused order names that permission.
#[tokio::test]
async fn an_order_refused_without_manage_roles_names_it() {
    let Some(w) = World::new(99, json!({"world": "new"})).await else {
        return;
    };
    owner_makes(&w, "roles", json!({"name": "VIP", "permissions": "0"})).await;
    drag_to_top(&w).await;
    // Quarantine, Brim, four for staff and Member: the last answer comes late.
    w.d.fault(json!([{"routes": "POST /guilds/*/roles", "nth": 7, "delay": 4}]))
        .await;
    w.start(one_click()).await.unwrap();
    while w.d.calls_to("POST", "/roles").await.len() < 7 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    brim_may(&w, ALL_BUT_ROLES).await;
    let v = w.ended().await;
    let left = v["left"].to_string();
    let say = format!(
        "The roles were not put in order: {}",
        brim_core::roles::NO_MANAGE
    );
    assert!(left.contains(&say) && !left.contains(".."), "{v:#}");
}

/// A lock on one channel, made while the setup waits for the members: the setup leaves that channel
/// alone and names it, so the unlock opens it to nobody. The next run after the unlock does the rest.
#[tokio::test]
async fn a_channel_locked_during_the_wait_is_left_alone() {
    let Some(w) = World::new(310, with_member()).await else {
        return;
    };
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    let c = id_of(&w, "channels", "general").await;
    let had = w.channel(&w.d.state().await, "general")["permission_overwrites"].clone();
    let deny = json!([{"id": w.g.to_string(), "type": 0, "allow": "0", "deny": SEND.to_string()}]);
    owner_edits(&w, "general", json!({"permission_overwrites": deny})).await;
    sqlx::query("insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'c1', $2, 'locked')")
        .bind(w.g)
        .bind(json!({"kind": {"Channel": c.parse::<u64>().unwrap()}}))
        .execute(&w.st.db)
        .await
        .unwrap();
    w.bot(BOT_WORKS);
    let v = w.ended().await;
    assert_eq!(v["state"], "done", "{v:#}");
    let left = v["left"].to_string();
    assert!(
        left.contains("general") && left.contains("locked"),
        "{left}"
    );
    let s = w.d.state().await;
    let now = &w.channel(&s, "general")["permission_overwrites"];
    assert_eq!(now, &deny, "the lock is as it was");
    // The unlock puts back what was there.
    owner_edits(&w, "general", json!({"permission_overwrites": had})).await;
    w.sql("delete from lock_snapshots where guild_id = $1")
        .await;
    let s = w.d.state().await;
    let member = main_role(&w.config().await);
    assert_eq!(may(&s, w.g, "general", &[]) & VIEW, 0);
    assert_ne!(may(&s, w.g, "general", &[member]) & VIEW, 0);
    all_ok(&w.run(one_click()).await);
    assert!(!w.still_open().await);
}

/// The unlock of the server still writes the old access back: the setup waits until it has ended.
#[tokio::test]
async fn a_setup_waits_until_an_unlock_has_ended() {
    let Some(w) = World::new(311, with_member()).await else {
        return;
    };
    w.bot(BOT_BUSY);
    w.start_to_giving().await;
    w.sql("insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'Some(Server)', '{\"kind\": \"Server\"}', 'unlocking')").await;
    w.bot(BOT_WORKS);
    let v = loop {
        let v = w.state().await;
        if v["state"] != "running" {
            break v;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(v["state"], "waiting", "{v:#}");
    assert!(w.still_open().await);
    w.sql("delete from lock_snapshots where guild_id = $1")
        .await;
    all_ok(&w.ended().await);
    assert!(!w.still_open().await);
}

/// A Fix of one channel is refused while that channel is locked, and goes through after the unlock.
#[tokio::test]
async fn no_fix_writes_to_a_locked_channel() {
    let Some(w) = World::new(312, json!({"world": "new"})).await else {
        return;
    };
    let mut b = one_click();
    b["logs"] = json!(["automod-logs"]);
    all_ok(&w.run(b).await);
    let c = id_of(&w, "channels", "automod-logs").await;
    let open = json!([{"id": w.g.to_string(), "type": 0, "allow": (VIEW | (1 << 13)).to_string(), "deny": "0"}]);
    let fixes = [
        json!({"setting": crate::overview::LOG_READERS, "channel_id": c}),
        json!({"setting": brim_antinuke::security::PRIVATE, "channel_id": c}),
        json!({"role_id": w.g.to_string(), "channel_id": c}),
    ];
    for b in fixes {
        owner_edits(&w, "automod-logs", json!({"permission_overwrites": open})).await;
        sqlx::query("insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'c1', $2, 'locked')")
            .bind(w.g)
            .bind(json!({"kind": {"Channel": c.parse::<u64>().unwrap()}, "role_perms": [],
                "channel_denies": [], "join_lock": false, "invites_paused": false}))
            .execute(&w.st.db)
            .await
            .unwrap();
        let press = async || crate::ops::press(&w.st, &w.s, w.g, b.clone()).await;
        let Err(e) = press().await else {
            panic!("{b} went through");
        };
        let e = e.said();
        assert!(e.contains("locked"), "{b}: {e}");
        let s = w.d.state().await;
        assert_eq!(
            w.channel(&s, "automod-logs")["permission_overwrites"],
            open,
            "{b}"
        );
        w.sql("delete from lock_snapshots where guild_id = $1")
            .await;
        assert!(press().await.is_ok(), "{b}");
    }
}

/// One channel that only a role of the server opens is the real channel of a small server or a private
/// room. Setup asks which: the role is picked, or the setup goes on without it and the Overview goes on
/// saying that the members see none of the channels, until somebody keeps it.
#[tokio::test]
async fn one_closed_channel_is_asked_about() {
    for (n, name, pick) in [(241, "chat", true), (245, "hideout", false)] {
        let Some((w, role)) = with_one_room(n, name).await else {
            return;
        };
        w.sql("delete from overview_kept where guild_id = $1").await;
        let mut b = one_click();
        b["skip_above"] = json!(false);
        let v = w.start(b.clone()).await.unwrap();
        let l = v["blocks"].as_array().unwrap();
        assert!(l.len() == 1 && l[0]["kind"] == "members", "{v:#}");
        assert_eq!(l[0]["may_skip"], true);
        let text = l[0]["text"].as_str().unwrap();
        assert!(
            text.contains(name) && text.contains("private room"),
            "{text}"
        );
        assert!(w.writes().await.is_empty());
        if pick {
            let set = b["set"].as_array_mut().unwrap();
            set.push(json!(["lockdown.main_roles", [role]]));
        } else {
            b["skip_above"] = json!(true);
        }
        all_ok(&w.run(b).await);
        let row = "way_in_one_room";
        let left = async || w.rows().await.iter().any(|r| r.starts_with("way_in"));
        assert_eq!(left().await, !pick);
        if !pick {
            // The owner says once that it is private.
            let keep = row_of(&w.overview().await, row)["keep"].clone();
            assert_eq!(keep["label"], "Keep", "{keep:#}");
            let kept = crate::ops::press(&w.st, &w.s, w.g, keep).await;
            assert!(kept.is_ok());
            assert!(!left().await, "kept");
            // Another name: it asks again.
            owner_edits(&w, name, json!({"name": "den"})).await;
            assert!(left().await);
            owner_edits(&w, "den", json!({"name": name})).await;
            assert!(!left().await);
        }
        let s = w.d.state().await;
        let gets = |r: u64| may(&s, w.g, name, &[r]) & VIEW != 0;
        assert_eq!(gets(main_role(&w.config().await)), pick);
        assert!(gets(role.as_str().unwrap().parse().unwrap()));
    }
}

/// On a server with no channel of its own, the Member role opens Information and nothing is wrong.
#[tokio::test]
async fn a_server_with_no_channels_has_no_row() {
    let Some(w) = World::new(242, json!({"world": "new"})).await else {
        return;
    };
    without_channels(&w).await;
    for _ in 0..2 {
        let v = w.check(one_click()).await;
        assert_eq!(v["blocks"], json!([]), "{v:#}");
        let says = v["says"].to_string();
        assert!(!says.contains("opens no channel"), "{says}");
        all_ok(&w.run(one_click()).await);
        let left = w.rows().await;
        assert!(!left.contains(&"way_in".into()), "{left:?}");
    }
}

async fn without_channels(w: &World) {
    for name in ["general", "General", "Text Channels", "Voice Channels"] {
        owner_deletes(w, "channels", name).await;
    }
    everyone_may(w, VIEW | SEND | (1 << 16) | (1 << 20)).await;
}

/// A server whose only channel is open to one role, and that role.
async fn with_one_room(n: i64, name: &str) -> Option<(World, Value)> {
    let w = World::new(n, json!({"world": "new"})).await?;
    without_channels(&w).await;
    let role = json!({"name": "Friends", "permissions": "0"});
    let role = owner_makes(&w, "roles", role).await;
    drag_to_top(&w).await;
    let lets = json!({"id": role, "type": 0, "allow": "1024", "deny": "0"});
    let room = json!({"name": name, "permission_overwrites": [shut_to(w.g), lets]});
    owner_makes(&w, "channels", room).await;
    Some((w, role))
}

/// The quarantine role that a Fix makes is Brim's own: it goes right under Brim at once, and a later
/// setup moves it there again.
#[tokio::test]
async fn a_quarantine_role_of_a_fix_goes_under_brim() {
    let Some(w) = World::new(243, json!({"world": "new"})).await else {
        return;
    };
    let staff = json!({"name": "Boss", "permissions": "0"});
    owner_makes(&w, "roles", staff).await;
    drag_to_top(&w).await;
    let under = async || {
        let s = w.d.state().await;
        let l = s["roles"].as_array().unwrap();
        let at = |r: &Value| r["position"].as_i64().unwrap();
        let brim = l.iter().find(|r| r["id"] == *w.d.bot_role).unwrap();
        let mut l: Vec<_> = l.iter().filter(|r| at(r) < at(brim)).collect();
        l.sort_by_key(|r| -at(r));
        l[0]["name"].as_str().unwrap().to_string()
    };
    assert_eq!(under().await, "Boss");
    w.press(brim_antinuke::security::QUARANTINE_ROLE)
        .await
        .unwrap();
    assert_eq!(under().await, "Quarantine");
    let id = id_of(&w, "roles", "Quarantine").await;
    let ours = made(&w.st.db, w.g).await.unwrap().roles;
    assert!(ours.contains(&id));
}

/// The Fix for the standard access names each channel that it could not change.
#[tokio::test]
async fn the_access_fix_names_what_it_could_not_change() {
    let Some(w) = World::new(244, json!({"world": "new"})).await else {
        return;
    };
    all_ok(&w.run(one_click()).await);
    let r = w
        .press(brim_antinuke::security::STANDARD_ACCESS)
        .await
        .unwrap();
    assert_eq!((&r["failed"], &r["where"]), (&json!(0), &json!("")));
    owner_edits(&w, "general", json!({"permission_overwrites": []})).await;
    let no = json!([{"routes": "PUT /channels/*/permissions/*", "nth": 1, "times": 9, "status": 403, "code": 50013}]);
    w.d.fault(no).await;
    let r = w
        .press(brim_antinuke::security::STANDARD_ACCESS)
        .await
        .unwrap();
    assert!(r["failed"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(r["where"], "general", "{r}");
}
