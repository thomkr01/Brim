//! Speed measurements against a mock Discord that answers after a delay (one round trip) and
//! counts what it is asked. They print what they measure; they run only on request:
//! `cargo test -p brim-dashboard speed_tests -- --ignored --nocapture --test-threads=1`
//! Needs a Postgres with `pg_stat_statements` for the statement counts.
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    Json, Router,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) struct Mock {
    pub(crate) delay: Duration,
    pub(crate) slow: Vec<(&'static str, u64)>,
    pub(crate) hits: Mutex<BTreeMap<&'static str, usize>>,
    pub(crate) user_guilds: Vec<i64>,
    pub(crate) bot_guilds: Vec<i64>,
    pub(crate) channel_guild: i64,
}

async fn answer(State(m): State<Arc<Mock>>, uri: Uri, h: HeaderMap) -> (StatusCode, Json<Value>) {
    tokio::time::sleep(m.delay).await;
    for (p, ms) in &m.slow {
        if uri.path().contains(p) {
            tokio::time::sleep(Duration::from_millis(*ms)).await;
        }
    }
    let parts: Vec<&str> = uri.path().split('/').filter(|p| !p.is_empty()).collect();
    let query = uri.query().unwrap_or("");
    let q = |k: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(&format!("{k}=")))
            .map(String::from)
    };
    let hit = |k| *m.hits.lock().unwrap().entry(k).or_default() += 1;
    match parts.as_slice() {
        ["users", "@me", "guilds"] => {
            let bearer = h
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("Bearer"));
            if bearer {
                hit("user guild list");
                let list = m.user_guilds.iter().map(|g| {
                    json!({"id": g.to_string(), "name": format!("S{g}"), "icon": null, "owner": false, "permissions": "0"})
                });
                (StatusCode::OK, Json(json!(list.collect::<Vec<_>>())))
            } else {
                hit("bot guild list page");
                let after: i64 = q("after").and_then(|a| a.parse().ok()).unwrap_or(0);
                let page: Vec<Value> = m
                    .bot_guilds
                    .iter()
                    .filter(|g| **g > after)
                    .take(200)
                    .map(|g| json!({"id": g.to_string(), "name": format!("S{g}"), "icon": null}))
                    .collect();
                (StatusCode::OK, Json(json!(page)))
            }
        }
        ["channels", id] => {
            hit("channel");
            let g = m.channel_guild.to_string();
            (
                StatusCode::OK,
                Json(json!({"id": id, "guild_id": g, "type": 0})),
            )
        }
        ["channels", _, "messages"] => {
            hit("post");
            (
                StatusCode::OK,
                Json(json!({"id": "777", "channel_id": parts[1]})),
            )
        }
        ["channels", _, "messages", _] => {
            hit("log message");
            (
                StatusCode::OK,
                Json(json!({"embeds": [{"description": "x", "fields": []}]})),
            )
        }
        ["guilds", id] => {
            hit("guild");
            (
                StatusCode::OK,
                Json(
                    json!({"id": id, "name": format!("S{id}"), "owner_id": "999", "approximate_member_count": 5000}),
                ),
            )
        }
        ["guilds", _, "members"] => {
            hit("member page");
            // 5,000 members, ids 1 to 5000, in pages of 1000.
            let after: u64 = q("after").and_then(|a| a.parse().ok()).unwrap_or(0);
            let page: Vec<Value> = (after + 1..=5000)
                .take(1000)
                .map(|i| json!({"user": {"id": i.to_string(), "username": "u"}, "roles": []}))
                .collect();
            (StatusCode::OK, Json(json!(page)))
        }
        ["guilds", _, "auto-moderation", "rules"] => {
            hit("automod rules");
            (StatusCode::OK, Json(json!([])))
        }
        ["guilds", _, "members", _] => {
            hit("member");
            (
                StatusCode::NOT_FOUND,
                Json(json!({"code": 10007, "message": "x"})),
            )
        }
        ["users", _] => {
            hit("user");
            (
                StatusCode::OK,
                Json(json!({"id": parts[1], "username": "u", "avatar": null, "bot": false})),
            )
        }
        _ => {
            hit("other");
            (
                StatusCode::NOT_FOUND,
                Json(json!({"code": 0, "message": "x"})),
            )
        }
    }
}

pub(crate) async fn serve(mock: Arc<Mock>) -> String {
    let app = Router::new().fallback(answer).with_state(mock);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

pub(crate) fn discord(api: String) -> crate::discord::Discord {
    crate::discord::Discord {
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        client_id: String::new(),
        client_secret: String::new(),
        bot_token: "x".into(),
        redirect_uri: String::new(),
        api,
        memo: Default::default(),
        limits: Default::default(),
    }
}

pub(crate) async fn statements(db: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar(
        "select coalesce(sum(calls),0)::bigint from pg_stat_statements where query not ilike '%pg_stat_statements%'",
    )
    .fetch_one(db)
    .await
    .unwrap()
}

pub(crate) async fn reset(db: &sqlx::PgPool) {
    sqlx::query("select pg_stat_statements_reset()")
        .execute(db)
        .await
        .unwrap();
}

pub(crate) async fn state(api: String) -> Option<(crate::AppState, crate::auth::Sess)> {
    state_on(api, None).await
}

/// [`state`] with the connections of another one.
pub(crate) async fn state_on(
    api: String,
    db: Option<sqlx::PgPool>,
) -> Option<(crate::AppState, crate::auth::Sess)> {
    let url = brim_core::db::test_url().ok()?;
    let db = match db {
        Some(db) => db,
        None => brim_core::db::connect(&url).await.unwrap(),
    };
    let st = crate::AppState {
        db,
        discord: discord(api),
        secure: false,
        rate: Default::default(),
        ips: Default::default(),
        vpn_logged: Default::default(),
    };
    let s = crate::auth::Sess {
        id: String::new(),
        user_id: 7,
        username: "u".into(),
        access_token: "t".into(),
        stepped_up: false,
        step_up_guild: None,
        csrf: String::new(),
    };
    Some((st, s))
}

/// K1 and K2: the server list of the front page for an account in 60 servers, the bot in 40 of them
/// and in 1,000 in all.
#[tokio::test]
#[ignore]
async fn home_server_list() {
    let base = 9_700_000_000_000i64 + std::process::id() as i64 * 1000;
    let user_guilds: Vec<i64> = (0..60).map(|i| base + i).collect();
    let mut bot_guilds: Vec<i64> = user_guilds[..40].to_vec();
    bot_guilds.extend((0..960).map(|i| base + 100_000 + i));
    let mock = Arc::new(Mock {
        delay: Duration::from_millis(30),
        slow: vec![],
        hits: Default::default(),
        user_guilds,
        bot_guilds,
        channel_guild: 0,
    });
    let api = serve(mock.clone()).await;
    let Some((st, s)) = state(api).await else {
        return;
    };
    let ids = |r: std::ops::Range<i64>| r.map(|i| base + i).collect::<Vec<_>>();
    sqlx::query("delete from guild_owners where guild_id between $1 and $1 + 100000")
        .bind(base)
        .execute(&st.db)
        .await
        .unwrap();
    for g in ids(0..40).into_iter().chain(ids(100_000..100_960)) {
        sqlx::query(
            "insert into guild_owners (guild_id, owner_id) values ($1, 999) on conflict do nothing",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
    }
    for run in 0..3 {
        st.discord.memo.lock().unwrap().clear();
        mock.hits.lock().unwrap().clear();
        reset(&st.db).await;
        let started = Instant::now();
        let _ = crate::api::guilds(axum::extract::State(st.clone()), s.clone())
            .await
            .unwrap();
        let took = started.elapsed();
        let db = statements(&st.db).await;
        eprintln!(
            "HOME run {run}: {took:?}; DB statements {db}; Discord {:?}",
            mock.hits.lock().unwrap()
        );
    }
    sqlx::query("delete from guild_owners where guild_id between $1 and $1 + 100000")
        .bind(base)
        .execute(&st.db)
        .await
        .unwrap();
}

/// W9: what one Overview load asked Discord before and after package 9, with Discord 30 ms away
/// and its AutoMod rule list slow (a held rate limit). Before: two member walks (members without
/// a main role, holders of exemption roles), 10 user look-ups for deleted webhooks, the AutoMod
/// rule list on every load with no time cap. After: none of the walks or look-ups, and the rule
/// list from the 30 s memo with a 2 s cap.
#[tokio::test]
#[ignore]
async fn overview_load_discord_waits() {
    let mock = Arc::new(Mock {
        delay: Duration::from_millis(30),
        slow: vec![("auto-moderation", 5_000)],
        hits: Default::default(),
        user_guilds: vec![],
        bot_guilds: vec![],
        channel_guild: 0,
    });
    let api = serve(mock.clone()).await;
    let Some((st, _)) = state(api).await else {
        return;
    };
    let g = 9_710_000_000_000i64 + std::process::id() as i64;
    let took = |t: Instant| t.elapsed().as_millis();
    for load in 0..3 {
        if load > 0 {
            // A later load, after the slow read of the first one ended.
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
        // After first, on its own server, so neither side warms the other.
        mock.hits.lock().unwrap().clear();
        let t = Instant::now();
        crate::lockdown::paused_rule_checks(&st, g).await.unwrap();
        let after = took(t);
        let after_hits = mock.hits.lock().unwrap().clone();
        // Before: the walks, the look-ups and the uncached rule read, one after the other.
        mock.hits.lock().unwrap().clear();
        let b = g + 1;
        let t = Instant::now();
        for _ in 0..2 {
            crate::ops::member_pages(&st, b, |_| {}).await.unwrap();
        }
        let walks = took(t);
        let t = Instant::now();
        for u in 0..10 {
            let _ = st
                .discord
                .call(
                    reqwest::Method::GET,
                    &format!("/users/{}", 100 + u + load * 10),
                    None,
                )
                .await;
        }
        let looks = took(t);
        let t = Instant::now();
        let _ = st
            .discord
            .call(
                reqwest::Method::GET,
                &format!("/guilds/{b}/auto-moderation/rules"),
                None,
            )
            .await;
        let rules = took(t);
        eprintln!(
            "OVERVIEW load {load}: before walks {walks} ms, look-ups {looks} ms, rules {rules} ms, total {} ms, Discord {:?}; after {after} ms, Discord {after_hits:?}",
            walks + looks + rules,
            mock.hits.lock().unwrap()
        );
    }
}
