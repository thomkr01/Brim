use super::*;
use crate::cases::{self, ModAction};

async fn pool() -> Option<PgPool> {
    let url = crate::db::test_url().ok()?;
    Some(crate::db::connect(&url).await.unwrap())
}

async fn daily(pool: &PgPool, g: i64, kind: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(n), 0)::bigint FROM stat_daily WHERE guild_id = $1 AND kind = $2",
    )
    .bind(g)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn events(pool: &PgPool, g: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM stat_events WHERE guild_id = $1")
        .bind(g)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The owner rule: pruning old detail rows never changes a count.
#[tokio::test]
async fn pruning_old_events_keeps_the_counts() {
    let Some(pool) = pool().await else { return };
    let g = 5_400_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    record(&mut c, g, "raid_caught", "raid", 40, None)
        .await
        .unwrap();
    record(&mut c, g, "raid_caught", "raid", 2, None)
        .await
        .unwrap();
    record(&mut c, g, "lockdown", "staff", 1, Some(7))
        .await
        .unwrap();
    // The first two are old now: past the 90 days.
    sqlx::query(
        "UPDATE stat_events SET at = now() - interval '91 days' WHERE guild_id = $1 AND kind = 'raid_caught'",
    )
    .bind(g)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(daily(&pool, g, "raid_caught").await, 42);
    prune(&pool).await.unwrap();
    assert_eq!(events(&pool, g).await, 1, "only the new event stays");
    assert_eq!(daily(&pool, g, "raid_caught").await, 42, "the count stays");
    assert_eq!(daily(&pool, g, "lockdown").await, 1);
    let all = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT coalesce(sum(n), 0)::bigint FROM stat_daily_all
             WHERE day = (now() AT TIME ZONE 'UTC')::date AND kind = 'raid_caught'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let before = all().await;
    crate::db::purge_guild(&pool, g).await.unwrap();
    assert_eq!(
        daily(&pool, g, "raid_caught").await,
        0,
        "the server purge deletes its rows"
    );
    assert_eq!(
        all().await,
        before + 42,
        "today's counts go to the owner totals first"
    );
}

/// Every staff and Brim action counts once, also a replayed audit entry; the dashboard's rows
/// (no feature) count under their source.
#[tokio::test]
async fn staff_actions_count_once_under_their_feature() {
    let Some(pool) = pool().await else { return };
    let g = 5_401_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    let act = |feature, audit_id| ModAction {
        guild_id: g,
        mod_id: 8,
        kind: "ban",
        source: "discord",
        target_id: Some(7),
        case_no: None,
        audit_id,
        ai_client: None,
        feature,
    };
    let mut c = pool.acquire().await.unwrap();
    cases::record(&mut c, act(Some("discord_app"), Some(55)))
        .await
        .unwrap();
    cases::record(&mut c, act(Some("discord_app"), Some(55)))
        .await
        .unwrap();
    cases::record(&mut c, act(None, None)).await.unwrap();
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT feature, n FROM stat_daily WHERE guild_id = $1 AND kind = 'ban' ORDER BY feature",
    )
    .bind(g)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows, vec![("discord".into(), 1), ("discord_app".into(), 1)]);
    // A bad name is not counted, but the action itself is still recorded.
    let bad = ModAction {
        kind: "Bad-Kind",
        ..act(Some("staff"), None)
    };
    cases::record(&mut c, bad).await.unwrap();
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mod_actions WHERE guild_id = $1 AND kind = 'Bad-Kind'",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((kept, events(&pool, g).await), (1, 2));
    // A case counts under the feature that made it.
    let case = cases::NewCase {
        guild_id: g,
        kind: "timeout",
        user_id: 7,
        mod_id: 9,
        reason: None,
        points: 0,
        duration_s: Some(60),
        proof: None,
        inverse: None,
        feature: "automod",
    };
    let no = cases::create(&pool, case).await.unwrap();
    let (f, case_no): (String, Option<i32>) = sqlx::query_as(
        "SELECT feature, case_no FROM stat_events WHERE guild_id = $1 AND kind = 'timeout'",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((f.as_str(), case_no), ("automod", Some(no)));
    // Deleting the case (a retention limit) leaves the count.
    sqlx::query("DELETE FROM cases WHERE guild_id = $1")
        .bind(g)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(daily(&pool, g, "timeout").await, 1);
    crate::db::purge_guild(&pool, g).await.unwrap();
}

/// A bad name is refused by the table, so a typo can not start a new kind by accident.
#[tokio::test]
async fn names_are_checked() {
    let Some(pool) = pool().await else { return };
    let g = 5_402_000_000 + std::process::id() as i64;
    let mut c = pool.acquire().await.unwrap();
    assert!(record(&mut c, g, "Raid Caught", "raid", 1, None)
        .await
        .is_err());
    assert!(record(&mut c, g, "raid", "", 1, None).await.is_err());
    assert_eq!(events(&pool, g).await, 0);
}

/// A leave counts once per mark, a join once per GuildCreate burst.
#[tokio::test]
async fn server_joins_and_leaves_count_once() {
    let Some(pool) = pool().await else { return };
    let g = 5_403_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    for _ in 0..2 {
        sqlx::query("INSERT INTO guild_left (guild_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(g)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert_eq!(daily(&pool, g, "server_leave").await, 1);
    let mut c = pool.acquire().await.unwrap();
    server_joined(&mut c, g).await.unwrap();
    server_joined(&mut c, g).await.unwrap();
    assert_eq!(daily(&pool, g, "server_join").await, 1);
    crate::db::purge_guild(&pool, g).await.unwrap();
}

/// Load: many writes to one count at the same time (a raid of 1,000) and to many servers at the
/// same time all land; no count is lost to a race.
#[tokio::test]
async fn parallel_writes_lose_no_count() {
    let Some(pool) = pool().await else { return };
    // Far above the ids of other tests (5 to 9 billion plus the pid): a range of 2,001 servers
    // next to them would purge their rows while they run.
    let base = 20_000_000_000 + (std::process::id() as i64 % 100_000) * 10_000;
    let one = base;
    let servers = 2_000;
    for g in [one].into_iter().chain(base + 1..=base + servers) {
        crate::db::purge_guild(&pool, g).await.unwrap();
    }
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..1_000 {
        let pool = pool.clone();
        tasks.spawn(async move {
            let mut c = pool.acquire().await.unwrap();
            record(&mut c, one, "raid_caught", "raid", 1, None)
                .await
                .unwrap();
            let g = base + 1 + (i % servers);
            record(&mut c, g, "ban", "staff", 1, None).await.unwrap();
            record(
                &mut c,
                base + 1 + ((i + 1_000) % servers),
                "ban",
                "staff",
                1,
                None,
            )
            .await
            .unwrap();
        });
    }
    while let Some(r) = tasks.join_next().await {
        r.unwrap();
    }
    assert_eq!(daily(&pool, one, "raid_caught").await, 1_000);
    let (bans, with): (i64, i64) = sqlx::query_as(
        "SELECT sum(n)::bigint, count(DISTINCT guild_id) FROM stat_daily
         WHERE guild_id BETWEEN $1 AND $2 AND kind = 'ban'",
    )
    .bind(base + 1)
    .bind(base + servers)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((bans, with), (2_000, servers));
    for g in [one].into_iter().chain(base + 1..=base + servers) {
        crate::db::purge_guild(&pool, g).await.unwrap();
    }
}

/// The owner totals: each finished day is added once, the totals outlive the server's own rows
/// (a server that left stays in them), and today waits.
#[tokio::test]
async fn fold_adds_each_finished_day_once() {
    let Some(pool) = pool().await else { return };
    let g = 5_405_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    // A day no other test writes: in the year 2000, one per process.
    let day: chrono::NaiveDate = sqlx::query_scalar("SELECT date '2000-01-01' + ($1 % 300)::int")
        .bind(std::process::id() as i64)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM stat_daily_all WHERE day = $1")
        .bind(day)
        .execute(&pool)
        .await
        .unwrap();
    for (guild, n) in [(g, 3_i64), (g + 1, 4)] {
        sqlx::query("INSERT INTO stat_daily (guild_id, day, kind, feature, n) VALUES ($1, $2, 'kick', 'staff', $3)")
            .bind(guild)
            .bind(day)
            .bind(n)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE stat_folded SET day = $1 - 1")
        .bind(day)
        .execute(&pool)
        .await
        .unwrap();
    let mut c = pool.acquire().await.unwrap();
    record(&mut c, g, "kick", "staff", 1, None).await.unwrap();
    fold(&pool).await.unwrap();
    fold(&pool).await.unwrap();
    let all = || async {
        sqlx::query_as::<_, (i64, i32)>(
            "SELECT n, servers FROM stat_daily_all WHERE day = $1 AND kind = 'kick' AND feature = 'staff'",
        )
        .bind(day)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(all().await, (7, 2), "added once, by two servers");
    let today: Option<i64> = sqlx::query_scalar(
        "SELECT n FROM stat_daily_all WHERE day = (now() AT TIME ZONE 'UTC')::date AND kind = 'servers_total'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert!(today.is_some(), "today's server count is set");
    // Servers ever: a known server is counted, and stays counted after its purge.
    sqlx::query(
        "INSERT INTO guild_owners (guild_id, owner_id) VALUES ($1, 1) ON CONFLICT DO NOTHING",
    )
    .bind(g)
    .execute(&pool)
    .await
    .unwrap();
    let ever = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT n FROM stat_daily_all WHERE day = (now() AT TIME ZONE 'UTC')::date AND kind = 'servers_ever'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    fold(&pool).await.unwrap();
    let counted = ever().await;
    let known: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stat_servers_ever WHERE key = sha256($1::text::bytea)",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(known, 1);
    for guild in [g, g + 1] {
        crate::db::purge_guild(&pool, guild).await.unwrap();
    }
    assert_eq!(all().await, (7, 2), "the totals keep a purged server");
    fold(&pool).await.unwrap();
    assert!(ever().await >= counted, "servers ever never goes down");
    let still: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stat_servers_ever WHERE key = sha256($1::text::bytea)",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(still, 1, "the purge keeps the server in servers ever");
    let active: Option<i64> = sqlx::query_scalar(
        "SELECT n FROM stat_daily_all WHERE day = (now() AT TIME ZONE 'UTC')::date AND kind = 'servers_active_30d'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert!(active.is_some());
}

/// The golden channel's caught counter counts in the stats too.
#[tokio::test]
async fn a_golden_channel_catch_counts() {
    let Some(pool) = pool().await else { return };
    let g = 5_406_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    sqlx::query(
        "INSERT INTO catch_hits (guild_id, action) VALUES ($1, 'Softban'), ($1, 'Softban')",
    )
    .bind(g)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(daily(&pool, g, "catch").await, 2);
    crate::db::purge_guild(&pool, g).await.unwrap();
}

/// Members: the count follows joins and leaves, and the fold writes today's total.
#[tokio::test]
async fn members_are_counted() {
    let Some(pool) = pool().await else { return };
    let g = 5_407_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    members_set(&pool, g, 100).await.unwrap();
    member_moved(&pool, g, true).await.unwrap();
    member_moved(&pool, g, true).await.unwrap();
    member_moved(&pool, g, false).await.unwrap();
    assert_eq!(daily(&pool, g, "member_join").await, 2);
    assert_eq!(daily(&pool, g, "member_leave").await, 1);
    fold(&pool).await.unwrap();
    fold(&pool).await.unwrap();
    assert_eq!(
        daily(&pool, g, "members_total").await,
        101,
        "set, not added twice"
    );
    // A server that Brim left keeps its count until the purge: the fold leaves it out.
    sqlx::query("INSERT INTO guild_left (guild_id) VALUES ($1)")
        .bind(g)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM stat_daily WHERE guild_id = $1 AND kind = 'members_total'")
        .bind(g)
        .execute(&pool)
        .await
        .unwrap();
    fold(&pool).await.unwrap();
    assert_eq!(daily(&pool, g, "members_total").await, 0);
    crate::db::purge_guild(&pool, g).await.unwrap();
}

#[test]
fn slugs_are_valid_feature_names() {
    assert_eq!(slug("ChannelDelete"), "channel_delete");
    assert_eq!(slug("AutoModRuleDelete"), "auto_mod_rule_delete");
    assert_eq!(slug("SimpleCaptcha"), "simple_captcha");
    assert_eq!(slug("VPN or proxy"), "vpn_or_proxy");
    assert_eq!(slug("Hosting network"), "hosting_network");
    assert_eq!((slug(""), slug("4 you")), ("other".into(), "other".into()));
    let long = slug(&"Long".repeat(30));
    assert!(long.len() <= 40 && !long.ends_with('_'), "{long}");
}

#[test]
fn giveaway_options_name_each_option_used() {
    use crate::giveaways::{Extras, Giveaway, Req};
    let req = Req {
        min_age_days: 7,
        block_raid_joiners: true,
        ..Default::default()
    };
    let g = Giveaway {
        id: 1,
        guild_id: 1,
        channel_id: 1,
        message_id: None,
        prize: String::new(),
        host_id: None,
        sponsor_id: Some(3),
        created_by: 2,
        winners: 2,
        status: "running".into(),
        ends_at: chrono::Utc::now(),
        ended_at: None,
        paused_at: None,
        req: sqlx::types::Json(req),
        button_label: String::new(),
        button_emoji: String::new(),
        winner_ids: vec![],
        past_winners: vec![],
        claim_hours: 24,
        needs_repost: false,
        issue: None,
        shown_entries: 0,
        draws: 0,
        created_at: chrono::Utc::now(),
        extras: sqlx::types::Json(Extras {
            reaction: true,
            ..Default::default()
        }),
        thread_id: None,
        has_code: false,
    };
    assert_eq!(
        giveaway_options(&g),
        [
            "min_account_age",
            "block_raid_joiners",
            "reaction_entry",
            "sponsor",
            "several_winners"
        ]
    );
}

/// The background count writes once, and nothing for `n` 0.
#[tokio::test]
async fn spawned_counts_land_once() {
    let Some(pool) = pool().await else { return };
    let g = 5_402_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    spawn(&pool, g, "lockdown", "staff", 1, None);
    spawn(&pool, g, "unlock", "staff", 0, None);
    for _ in 0..50 {
        if daily(&pool, g, "lockdown").await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(daily(&pool, g, "lockdown").await, 1);
    assert_eq!(events(&pool, g).await, 1, "n 0 writes nothing");
    crate::db::purge_guild(&pool, g).await.unwrap();
}

/// Forms count through their trigger: made, sent, edited, decided, each once and by its way.
#[tokio::test]
async fn forms_count_at_each_step() {
    let Some(pool) = pool().await else { return };
    let g = 5_403_000_000 + std::process::id() as i64;
    crate::db::purge_guild(&pool, g).await.unwrap();
    let form: i64 = sqlx::query_scalar(
        "INSERT INTO forms (guild_id, kind, name, body, created_by) VALUES ($1, 'application', 'Staff', '{}', 1)
         RETURNING id",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    let sent = |n: i32, via: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO form_responses (form_id, guild_id, number, user_id, status, answers, via)
                 VALUES ($1, $2, $3, $3, 'open', '{}', $4) RETURNING id",
            )
            .bind(form)
            .bind(g)
            .bind(n)
            .bind(via)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (a, b) = (sent(1, "popup").await, sent(2, "web").await);
    let set = |sql: &'static str, id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
        }
    };
    set(
        "UPDATE form_responses SET submitted_at = now() + interval '1 second' WHERE id = $1",
        a,
    )
    .await;
    set(
        "UPDATE form_responses SET status = 'accepted', decided_at = now() WHERE id = $1",
        a,
    )
    .await;
    // A second write of the same status is no new decision.
    set(
        "UPDATE form_responses SET status = 'accepted' WHERE id = $1",
        a,
    )
    .await;
    set(
        "UPDATE form_responses SET status = 'denied', decided_at = now() WHERE id = $1",
        b,
    )
    .await;
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT kind, feature, n FROM stat_daily WHERE guild_id = $1 ORDER BY kind, feature",
    )
    .bind(g)
    .fetch_all(&pool)
    .await
    .unwrap();
    let want = [
        ("form_accepted", "popup", 1),
        ("form_created", "application", 1),
        ("form_denied", "web", 1),
        ("form_edited", "popup", 1),
        ("form_response", "popup", 1),
        ("form_response", "web", 1),
    ];
    let want: Vec<(String, String, i64)> = want
        .iter()
        .map(|(k, f, n)| (k.to_string(), f.to_string(), *n))
        .collect();
    assert_eq!(rows, want);
    crate::db::purge_guild(&pool, g).await.unwrap();
}

/// The old rows from before each count started become counts once, with the same kinds and
/// features as the live counts; rows after the start are left to the live counts; the owner
/// totals get the folded days; a second run adds nothing.
#[tokio::test]
async fn the_backfill_counts_old_rows_once() {
    let Some(pool) = pool().await else { return };
    // Far from the other tests, and from the load test's 20 billion range.
    let lo = 30_000_000_000 + (std::process::id() as i64 % 100_000) * 10;
    let (g1, g2, hi) = (lo + 1, lo + 2, lo + 9);
    for g in [g1, g2] {
        crate::db::purge_guild(&pool, g).await.unwrap();
    }
    let q = |sql: &'static str| sqlx::query(sql).bind(g1).bind(g2);
    for sql in [
        // Step 1 starts 2001-06-01, step 2 2001-07-01.
        "INSERT INTO guild_config (guild_id, version) VALUES ($1, 1), ($2, 1) ON CONFLICT DO NOTHING",
        "INSERT INTO mod_actions (guild_id, mod_id, kind, source, created_at, feature) VALUES
           ($1, 1, 'ban', 'bot', '2001-05-10 12:00Z', NULL), ($1, 1, 'ban', 'bot', '2001-05-10 13:00Z', NULL),
           ($1, 1, 'ban', 'bot', '2001-06-15 12:00Z', NULL), ($2, 1, 'kick', 'bot', '2001-05-10 12:00Z', 'automod')",
        // The insert trigger deletes old rows, so the time is set after.
        "INSERT INTO joingate_actions (guild_id, user_id, reason, action, ok) VALUES
           ($1, 7, 'join raid', 'Ban', true), ($1, 7, 'new account', 'Timeout(600)', true),
           ($1, 7, 'new account', 'Warn', true), ($1, 7, 'new account', 'Kick', false),
           ($2, 7, 'new account', 'Kick', true)",
        "UPDATE joingate_actions SET created_at = CASE WHEN guild_id = $1 THEN timestamptz '2001-05-10 12:00Z'
           ELSE '2001-06-15 12:00Z' END WHERE guild_id IN ($1, $2)",
        "INSERT INTO welcomed_guilds (guild_id, sent_at) VALUES ($1, '2001-05-01 12:00Z')",
        "INSERT INTO guild_left (guild_id, left_at) VALUES ($2, '2001-05-20 12:00Z')",
        "INSERT INTO raid_log (guild_id, raid_ms, user_id, name, code, created_at) VALUES
           ($1, 1, 1, 'a', 'x', '2001-06-20 12:00Z'), ($1, 1, 2, 'b', 'x', '2001-06-20 12:00Z'),
           ($1, 1, 3, 'c', 'x', '2001-06-20 12:01Z'),
           ($2, 2, 1, 'a', 'voice-x', '2001-07-05 12:00Z'), ($2, 2, 2, 'b', 'voice-x', '2001-07-05 12:00Z')",
        r#"INSERT INTO nuke_incidents (guild_id, case_id, data, created_at) VALUES
           ($1, 'n1', '{"quarantined": [1, 2], "reverted": [{}, {}, {}]}', '2001-06-20 12:00Z')"#,
        "INSERT INTO giveaways (guild_id, channel_id, prize, host_id, created_by, winners, status, ends_at,
                                ended_at, winner_ids, draws, created_at) VALUES
           ($1, 1, 'p', 5, 5, 2, 'ended', '2001-06-03 12:00Z', '2001-06-03 12:00Z', '{1}', 1, '2001-06-02 12:00Z'),
           ($2, 1, 'p', NULL, 5, 1, 'cancelled', '2001-06-06 12:00Z', '2001-06-06 12:00Z', '{}', 0, '2001-06-05 12:00Z'),
           ($2, 1, 'p', NULL, 5, 1, 'ended', '2001-07-03 12:00Z', '2001-07-03 12:00Z', '{}', 1, '2001-07-02 12:00Z')",
        "INSERT INTO giveaway_entries (giveaway_id, guild_id, user_id)
           SELECT id, guild_id, u FROM giveaways, generate_series(1, 2) u WHERE guild_id = $1 OR (guild_id = $2 AND false)",
        "INSERT INTO giveaway_claims (giveaway_id, guild_id, place, user_id, deadline, claimed_at)
           SELECT id, guild_id, 1, 1, '2001-06-05 12:00Z', '2001-06-04 12:00Z' FROM giveaways WHERE guild_id IN ($1, $2) AND winners = 2",
        // Edited after step 2: it counts by its id, on the day of its last change.
        "INSERT INTO forms (guild_id, kind, name, body, created_by, updated_at)
           SELECT $1, 'application', 'f', '{}', 5, '2001-07-10 12:00Z' WHERE $2 > 0",
        "INSERT INTO form_responses (form_id, guild_id, number, user_id, status, answers, via, submitted_at, decided_at)
           SELECT id, guild_id, 1, 7, 'accepted', '{}', 'web', '2001-06-11 12:00Z', '2001-06-12 12:00Z'
           FROM forms WHERE guild_id IN ($1, $2)",
    ] {
        q(sql).execute(&pool).await.unwrap();
    }
    let rows = || async {
        sqlx::query_as::<_, (i64, String, String, String, i64)>(
            "SELECT guild_id, day::text, kind, feature, n FROM stat_daily
             WHERE guild_id IN ($1, $2) AND day < '2002-01-01' ORDER BY 1, 2, 3, 4",
        )
        .bind(g1)
        .bind(g2)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let all = || async {
        sqlx::query_as::<_, (String, String, String, i64, i32)>(
            "SELECT day::text, kind, feature, n, servers FROM stat_daily_all
             WHERE day < '2002-01-01' ORDER BY 1, 2, 3",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    // Another run of this test left its owner totals for these days: only the change counts.
    let before = all().await;
    sqlx::query(
        "INSERT INTO stat_backfill (step1, step2, after_guild, forms_upto, responses_upto)
         SELECT '2001-06-01Z', '2001-07-01Z', $1, max(f.id), max(r.id)
         FROM forms f JOIN form_responses r ON r.form_id = f.id WHERE f.guild_id = $2
         ON CONFLICT (one) DO UPDATE SET step1 = EXCLUDED.step1, step2 = EXCLUDED.step2, after_guild = $1,
           forms_upto = EXCLUDED.forms_upto, responses_upto = EXCLUDED.responses_upto",
    )
    .bind(lo)
    .bind(g1)
    .execute(&pool)
    .await
    .unwrap();
    // Sent after the forms count started: the live count has it.
    sqlx::query(
        "INSERT INTO form_responses (form_id, guild_id, number, user_id, status, answers, via, submitted_at)
         SELECT id, guild_id, 2, 8, 'open', '{}', 'dm', '2001-06-11 12:00Z' FROM forms WHERE guild_id = $1",
    )
    .bind(g1)
    .execute(&pool)
    .await
    .unwrap();
    // One server per batch: the first batch ends at g1, the next runs to the end.
    backfill::backfill_to(&pool, hi, 1).await.unwrap();
    let got = rows().await;
    let want: Vec<(i64, &str, &str, &str, i64)> = vec![
        (g1, "2001-05-01", "server_join", "bot", 1),
        (g1, "2001-05-10", "ban", "bot", 2),
        (g1, "2001-05-10", "ban", "join_raid", 1),
        (g1, "2001-05-10", "timeout", "joingate", 1),
        (g1, "2001-06-02", "giveaway_option", "host", 1),
        (g1, "2001-06-02", "giveaway_option", "several_winners", 1),
        (g1, "2001-06-02", "giveaway_started", "giveaway", 1),
        (g1, "2001-06-03", "giveaway_ended", "giveaway", 1),
        (g1, "2001-06-03", "giveaway_entrants", "giveaway", 2),
        (g1, "2001-06-03", "giveaway_winners", "giveaway", 1),
        (g1, "2001-06-04", "giveaway_claimed", "giveaway", 1),
        (g1, "2001-06-11", "form_response", "web", 1),
        (g1, "2001-06-12", "form_accepted", "web", 1),
        (g1, "2001-06-20", "containment", "unknown", 1),
        (g1, "2001-06-20", "nuke", "unknown", 1),
        (g1, "2001-06-20", "raid", "join_raid", 1),
        (g1, "2001-06-20", "raid_caught", "join_raid", 3),
        (g1, "2001-06-20", "revert", "unknown", 3),
        (g1, "2001-07-10", "form_created", "application", 1),
        (g2, "2001-05-10", "kick", "automod", 1),
        (g2, "2001-05-20", "server_leave", "bot", 1),
        (g2, "2001-06-05", "giveaway_started", "giveaway", 1),
        (g2, "2001-06-06", "giveaway_cancelled", "giveaway", 1),
    ];
    let want: Vec<_> = want
        .into_iter()
        .map(|(g, d, k, f, n)| (g, d.into(), k.into(), f.into(), n))
        .collect();
    assert_eq!(got, want, "hand count of the old rows before each start");
    // The days are folded already, so the owner totals got the same counts, one server each.
    let added: i64 =
        all().await.iter().map(|r| r.3).sum::<i64>() - before.iter().map(|r| r.3).sum::<i64>();
    assert_eq!(added, want.iter().map(|r| r.4).sum::<i64>());
    let servers = |v: &[(String, String, String, i64, i32)]| {
        v.iter()
            .find(|r| r.0 == "2001-05-10" && r.1 == "ban" && r.2 == "bot")
            .map_or(0, |r| r.4)
    };
    assert_eq!(servers(&all().await) - servers(&before), 1);
    let done: i64 = sqlx::query_scalar("SELECT count(*) FROM stat_backfill")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(done, 0, "the last batch ends the backfill");
    // A second run adds nothing.
    let after = all().await;
    backfill::backfill_to(&pool, hi, 1).await.unwrap();
    assert_eq!(rows().await, got);
    assert_eq!(all().await, after);
    for g in [g1, g2] {
        crate::db::purge_guild(&pool, g).await.unwrap();
    }
}
