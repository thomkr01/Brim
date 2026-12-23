//! Whole setup runs against the strict mock Discord (`tests/e2e/strict/`).
use super::*;
use crate::strict_discord::{Call, Strict};

struct World {
    d: Strict,
    st: AppState,
    s: Sess,
    g: i64,
}

/// What the page sends for 1-click on a server that saved nothing.
fn one_click() -> Value {
    json!({"move_loose": false, "discord": true, "skip_above": true, "chosen": {}, "set": [
        ["verification.enabled", true], ["verification.mode", "Button"], ["verification.on_fail", "Kick"],
        ["antinuke.enabled", true], ["joingate.enabled", true], ["tickets.enabled", true],
        ["voice.enabled", true], ["greetings.enabled", true], ["backups.enabled", true],
    ]})
}

impl World {
    /// `world` as [`Strict::start_with`] takes it, without its guild and owner.
    async fn new(n: i64, mut world: Value) -> Option<World> {
        let g = 4_390_000_000 + n;
        world["guild"] = json!(g);
        world["owner"] = json!(7);
        let d = Strict::start_with(world).await;
        let (mut st, mut s) = crate::speed_tests::state(d.api.clone()).await?;
        st.discord.client_id = "1".into();
        s.stepped_up = true;
        s.step_up_guild = Some(g);
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        for t in [
            "auto_setup_runs",
            "guild_config",
            "scheduled_jobs",
            "guild_left",
        ] {
            let q = sqlx::AssertSqlSafe(format!("delete from {t} where guild_id = $1"));
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
        Some(World { d, st, s, g })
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
        assert_eq!(self.start(body).await.unwrap(), json!({"started": true}));
        self.ended().await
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
    let want = [
        ("Brim", "8"),
        ("Quarantine", "0"),
        ("Brim", "0"),
        ("Owner", "131072"),
        ("Trusted Admin", "131072"),
        ("Admins", "131072"),
        ("Moderators", "131072"),
        ("Member", "0"),
    ];
    let have = w.ranked().await;
    let have: Vec<(&str, &str)> = have.iter().map(|x| (&*x.0, &*x.1)).collect();
    assert_eq!(have[..want.len()], want, "{have:?}");
    assert_eq!(have[want.len()].0, "@everyone");
    let n = kinds(&calls);
    let of = |k: &str| n.get(k).copied().unwrap_or(0);
    assert_eq!(of("PATCH /guilds/*/roles"), 0, "no order call");
    assert_eq!(
        of("PUT /channels/*/permissions/*"),
        0,
        "each channel in one call"
    );
    assert_eq!(of("PATCH /guilds/*"), 1);
    // Before the plan it was 129 calls for less (no verification channel): one read of all, then one
    // call for each thing made or changed.
    assert!(calls.len() <= CEILING, "{} calls: {n:#?}", calls.len());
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
    // One save, with the ids of Discord.
    assert_eq!(w.version().await, 1);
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

    // Again: nothing to do, so nothing is written and there is no new version.
    w.d.clear_calls().await;
    let v = w.run(one_click()).await;
    all_ok(&v);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
    assert_eq!(w.version().await, 1);
}

const CEILING: usize = 45;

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
    let mut all = tokio::task::JoinSet::new();
    for i in 0..writes.len() {
        let nth = writes[..=i].iter().filter(|m| **m == writes[i]).count();
        let fault = json!([{"routes": format!("{} *", writes[i]), "nth": nth, "delay": 1.5}]);
        all.spawn(cut_at(i, fault, want.clone()));
        if all.len() == 6 {
            all.join_next().await.unwrap().unwrap();
        }
    }
    while let Some(r) = all.join_next().await {
        r.unwrap();
    }
}

async fn cut_at(i: usize, fault: Value, want: (Vec<String>, Vec<String>)) {
    let w = World::new(100 + i as i64, json!({"world": "new"}))
        .await
        .unwrap();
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
    assert_eq!(w.version().await, 1, "one save, cut at write {i}");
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
    let c = check(State(w.st.clone()), w.s.clone(), Path(w.g))
        .await
        .unwrap()
        .0;
    assert_eq!(c["blocks"][0]["kind"], "place", "{c:#}");
    b["skip_above"] = json!(true);
    let r = w.start(b.clone()).await.unwrap();
    assert_eq!(r, json!({"ask_loose": 2}), "announcements and off-topic");
    assert!(w.writes().await.is_empty() && w.version().await == 0);
    let before = w.d.state().await;
    b["move_loose"] = json!(true);
    // Under Brim's role are three places, which its new roles share with the server's own: one is
    // missing, and only the Roles step says so.
    no_room(&w.run(b.clone()).await);
    let made = w.d.calls().await;
    drag_to_top(&w).await;
    all_ok(&w.run(b.clone()).await);
    let calls = [made, w.d.calls().await].concat();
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
    no_room(&w.run(one_click()).await);
    // The owner's older role stands above Brim's, and a new server has no place to change that.
    let own = w.config().await["lockdown"]["main_roles"][0].clone();
    assert_ne!(own, made["id"], "the owner's role is not taken");
    let edit = format!("{path}/{}", own.as_str().unwrap());
    w.d.as_owner("PATCH", &edit, json!({"permissions": made["permissions"]}))
        .await;
    no_room(&w.run(one_click()).await);
    let roles = w.d.state().await["roles"].clone();
    let perms = |id: &Value| {
        let l = roles.as_array().unwrap();
        l.iter().find(|r| r["id"] == *id).unwrap()["permissions"].clone()
    };
    assert_eq!(perms(&made["id"]), made["permissions"]);
    let left: u64 = perms(&own).as_str().unwrap().parse().unwrap();
    assert_eq!(left & brim_antinuke::DANGEROUS_PERMS, 0);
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
    assert!(w.writes().await.is_empty());
}

/// A Community server, whose rules channel Discord protects.
#[tokio::test]
async fn a_community_server_is_set_up() {
    let Some(w) = World::new(8, json!({"world": "community"})).await else {
        return;
    };
    no_room(&w.run(one_click()).await);
    drag_to_top(&w).await;
    all_ok(&w.run(one_click()).await);
    w.d.clear_calls().await;
    all_ok(&w.run(one_click()).await);
    let again = w.writes().await;
    assert!(again.is_empty(), "{again:#?}");
}

/// Every step works but the role order, and that one says what to do.
fn no_room(v: &Value) {
    assert_eq!(v["state"], "done", "{v:#}");
    let left = v["left"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{v:#}");
    assert!(
        left[0]["text"].as_str().unwrap().contains(plan::NO_ROOM),
        "{v:#}"
    );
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
    let mut b = one_click();
    let set = b["set"].as_array_mut().unwrap();
    set.push(json!(["verification.mode", "Web"]));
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
        (&json!("Web"), &json!("Nothing"))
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
    // Discord is slow, so the first one still runs when the second one looks.
    cut("5 minutes").await.unwrap();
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
