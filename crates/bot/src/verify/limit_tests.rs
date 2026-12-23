//! Who the time limit may remove: the rule at the top of `limit.rs`, case by case. The limits run as
//! a worker runs them (`scheduler::run_claimed`), what happens in Discord comes in as its event, and
//! both sides are checked: nobody goes too early, and who had their whole time goes in the end.
use super::{limit, panel};
use crate::{
    app::now_secs,
    scheduler::run_claimed,
    test_support::{ME, T},
};
use brim_automod::lockdown::LockKind;
use brim_core::jobs::Job;
use serde_json::{json, Value};
use twilight_gateway::{Event, ShardId};
use twilight_model::id::Id;

/// The time limit in these servers, in seconds.
const LIMIT: i64 = 120;
/// Time goes on in steps of this, as a worker looks again and again.
const STEP: i64 = 20;
/// When the last limit after a break is over: Brim looks at a blocked one every 10 minutes at most.
const AT_LAST: i64 = 2 * 600 + LIMIT;
const U: u64 = 851;
const SEE: u64 = 66560;
/// A role that another bot gives.
const GIVEN: u64 = 504;

/// What can stand in the way of a member.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
    /// @everyone does not see the channel: by the role, or by the channel.
    Role,
    Channel,
    /// Only a role shows the channel, and the member does not have it.
    OwnRole,
    /// The same with an entry of the member's own.
    OwnEntry,
    /// The button is gone, and Discord refuses a new one.
    Button,
    /// Brim may not give the role: it is above Brim's, or Brim lost its own.
    RoleAbove,
    BrimRole,
    Quarantine,
    /// A timeout that staff lift, and one that ends by itself.
    Timeout,
    TimeoutEnds,
    /// A lock that hides every channel.
    Lock,
    Setup,
    /// No connection to Discord, and Brim down.
    Gap,
    Down,
    /// Discord says that this one server is not available.
    Unavailable,
    /// Not in the server.
    Away,
    /// The website's check was passed, and the role cannot be given yet.
    Passed,
    /// Verification is off. Turned on again it gives the members who are here the role, so nobody
    /// is removed after it.
    Off,
    /// Discord does not answer one of the reads.
    Fails(&'static str),
}

const BLOCKS: [Block; 24] = [
    Block::Role,
    Block::Channel,
    Block::OwnRole,
    Block::OwnEntry,
    Block::Button,
    Block::RoleAbove,
    Block::BrimRole,
    Block::Quarantine,
    Block::Timeout,
    Block::TimeoutEnds,
    Block::Lock,
    Block::Setup,
    Block::Gap,
    Block::Down,
    Block::Unavailable,
    Block::Away,
    Block::Passed,
    Block::Off,
    Block::Fails("GET /guilds/{g}/members/851"),
    Block::Fails("GET /guilds/{g}/members/1"),
    Block::Fails("GET /guilds/{g}/roles"),
    Block::Fails("GET /channels/700"),
    Block::Fails("GET /channels/700/messages/5"),
    Block::Fails("DELETE /guilds/{g}/members/851"),
];

struct World<'a> {
    t: &'a T,
    i: u64,
    g: u64,
    shard: ShardId,
}

fn iso(secs: i64) -> String {
    let at = twilight_model::util::Timestamp::from_secs(secs).unwrap();
    at.iso_8601().to_string()
}

impl<'a> World<'a> {
    /// A server with verification on and its button in channel 700, a moment before a member joins.
    async fn new(t: &'a T, i: u64) -> World<'a> {
        let g = t.g(i).get();
        let w = World {
            t,
            i,
            g,
            shard: ShardId::new((g >> 22) as u32, u32::MAX),
        };
        t.server_config(i, t.owner(), json!({"antinuke": {"quarantine_role": "600"},
            "verification": {"enabled": true, "mode": "Captcha", "target": "Everyone",
                "on_fail": "Kick", "roles": ["503"], "channel": "700", "time_limit_ms": LIMIT * 1000}}))
            .await;
        t.set(|m| {
            m.roles.insert(
                g,
                vec![
                    (g, false, SEE, 0),
                    (503, false, 0, 3),
                    (GIVEN, false, 0, 2),
                    (600, false, 0, 1),
                    (520, true, 8, 10),
                ],
            );
            m.bot_roles.insert(520, ME);
            m.members.insert((g, ME), vec![520]);
            m.bots.push(ME);
            m.channel_guild.insert(700, g);
            m.overwrites.insert(700, vec![]);
        });
        t.app.invalidate_guild(t.g(i));
        panel::forget(t.g(i));
        for sql in [
            "DELETE FROM verify_started WHERE guild_id = $1",
            "DELETE FROM auto_setup_runs WHERE guild_id = $1",
            "DELETE FROM lock_snapshots WHERE guild_id = $1",
            // The members of before have their role.
            "INSERT INTO verify_started (guild_id, on_at, granted, roles)
             VALUES ($1, now() - interval '1 day', true, '{503}')",
            "INSERT INTO config_handled (guild_id, verify_panel, verify_panel_message)
             VALUES ($1, 700, 5) ON CONFLICT (guild_id) DO UPDATE
             SET verify_panel = 700, verify_panel_message = 5, verify_closed = NULL",
        ] {
            w.sql(sql).await;
        }
        Box::pin(panel::at_start(&t.app, t.g(i))).await.unwrap();
        w
    }

    async fn sql(&self, sql: &'static str) {
        let q = sqlx::query(sql).bind(self.g as i64);
        q.execute(&self.t.app.pool).await.unwrap();
    }

    async fn join(&self, user: u64) {
        let until = self
            .t
            .mock
            .lock()
            .unwrap()
            .timeouts
            .get(&(self.g, user))
            .cloned();
        let until = until.map(|t| {
            t.parse::<twilight_model::util::Timestamp>()
                .unwrap()
                .as_secs()
        });
        self.t.set(|m| {
            m.members.insert((self.g, user), vec![]);
            m.joined.insert((self.g, user), now_secs());
        });
        super::on_join(
            &self.t.app,
            self.t.g(self.i),
            Id::new(user),
            false,
            false,
            until,
            Some(false),
        )
        .await;
    }

    fn here(&self, user: u64) -> bool {
        self.t
            .mock
            .lock()
            .unwrap()
            .members
            .contains_key(&(self.g, user))
    }

    async fn event(&self, name: &str, data: Value) {
        let text = json!({"op": 0, "s": 1, "t": name, "d": data}).to_string();
        let d = twilight_model::gateway::event::GatewayEventDeserializer::from_json(&text).unwrap();
        let mut json = serde_json::Deserializer::from_str(&text);
        let e: twilight_model::gateway::event::GatewayEvent =
            serde::de::DeserializeSeed::deserialize(d, &mut json).unwrap();
        Box::pin(crate::events::handle(
            self.t.app.clone(),
            Event::from(e),
            Default::default(),
        ))
        .await;
    }

    /// Discord tells of a role that has these permissions and this place now.
    async fn role(&self, id: u64, perms: Option<u64>, place: Option<i64>) {
        let mut now = (0, 0);
        self.t.set(|m| {
            let r = m.roles.get_mut(&self.g).unwrap();
            let r = r.iter_mut().find(|r| r.0 == id).unwrap();
            (r.2, r.3) = (perms.unwrap_or(r.2), place.unwrap_or(r.3));
            now = (r.2, r.3);
        });
        let role = json!({"id": id.to_string(), "name": "r", "color": 0,
            "colors": {"primary_color": 0}, "hoist": false, "managed": false, "mentionable": false,
            "permissions": now.0.to_string(), "position": now.1, "flags": 0});
        self.event(
            "GUILD_ROLE_UPDATE",
            json!({"guild_id": self.g.to_string(), "role": role}),
        )
        .await;
    }

    async fn channel(&self, ows: Value) {
        let all = ows.as_array().unwrap().clone();
        self.t.set(|m| {
            m.overwrites.insert(700, all);
        });
        self.event(
            "CHANNEL_UPDATE",
            json!({"id": "700", "type": 0, "name": "verify",
            "guild_id": self.g.to_string(), "position": 0, "permission_overwrites": ows}),
        )
        .await;
    }

    /// Discord tells of the member as they are now.
    async fn member(&self, user: u64) {
        let (roles, until) = {
            let m = self.t.mock.lock().unwrap();
            let Some(r) = m.members.get(&(self.g, user)) else {
                return;
            };
            let r: Vec<String> = r.iter().map(|r| r.to_string()).collect();
            (r, m.timeouts.get(&(self.g, user)).cloned())
        };
        let u = json!({"id": user.to_string(), "username": "u", "discriminator": "0",
            "avatar": null, "bot": false});
        self.event(
            "GUILD_MEMBER_UPDATE",
            json!({"guild_id": self.g.to_string(), "user": u,
            "roles": roles, "joined_at": iso(now_secs() - 5), "deaf": false, "mute": false,
            "flags": 0, "pending": false, "communication_disabled_until": until}),
        )
        .await;
    }

    async fn setup_run(&self, state: &'static str) {
        sqlx::query(
            "INSERT INTO auto_setup_runs (guild_id, state, started_by) VALUES ($1, $2, 7)
             ON CONFLICT (guild_id) DO UPDATE SET state = $2, updated_at = now()",
        )
        .bind(self.g as i64)
        .bind(state)
        .execute(&self.t.app.pool)
        .await
        .unwrap();
    }

    /// Saves the settings with verification `on`, as the dashboard does.
    async fn verification(&self, on: bool) {
        sqlx::query(
            "INSERT INTO guild_config (guild_id, version, config)
             SELECT guild_id, version + 1, jsonb_set(config, '{verification,enabled}', to_jsonb($2))
             FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(self.g as i64)
        .bind(on)
        .execute(&self.t.app.pool)
        .await
        .unwrap();
        self.t.app.forget_cfg(self.g);
        Box::pin(panel::ensure(&self.t.app, self.t.g(self.i)))
            .await
            .unwrap();
    }

    async fn turn(&self, b: Block, on: bool) {
        let (t, g, gid) = (self.t, self.g, self.t.g(self.i));
        let everyone =
            |deny: &str| json!([{"id": g.to_string(), "type": 0, "allow": "0", "deny": deny}]);
        match b {
            Block::Role => self.role(g, Some(if on { 0 } else { SEE }), None).await,
            Block::Channel => self.channel(everyone(if on { "1024" } else { "0" })).await,
            Block::OwnRole => {
                if on {
                    self.role(GIVEN, Some(SEE), None).await;
                    self.role(g, Some(0), None).await;
                }
                t.set(|m| {
                    if let Some(r) = m.members.get_mut(&(g, U)) {
                        *r = if on { vec![] } else { vec![GIVEN] };
                    }
                });
                self.member(U).await;
            }
            Block::OwnEntry => {
                let mut all = everyone("1024").as_array().unwrap().clone();
                if !on {
                    all.push(
                        json!({"id": U.to_string(), "type": 1, "allow": "66560", "deny": "0"}),
                    );
                }
                self.channel(json!(all)).await;
            }
            Block::Button => {
                t.set(|m| {
                    m.fail_channels = if on { vec![700] } else { vec![] };
                    // The mock gives each message the same id, 1.
                    m.gone_messages = if on { vec![5, 1] } else { vec![] };
                });
                if on {
                    self.event(
                        "MESSAGE_DELETE",
                        json!({"id": "5", "channel_id": "700", "guild_id": g.to_string()}),
                    )
                    .await;
                }
            }
            Block::RoleAbove => self.role(503, None, Some(if on { 20 } else { 3 })).await,
            Block::BrimRole => {
                t.set(|m| {
                    m.members
                        .insert((g, ME), if on { vec![] } else { vec![520] });
                });
                self.member(ME).await;
            }
            Block::Quarantine if on => {
                self.sql("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 851, '{}')")
                    .await;
            }
            Block::Quarantine => {
                let release = brim_antinuke::Inverse::Unquarantine { user: U };
                Box::pin(crate::antinuke::apply_inverse(&t.app, gid, &release))
                    .await
                    .unwrap();
            }
            Block::Timeout => {
                t.set(|m| {
                    match on {
                        true => m.timeouts.insert((g, U), iso(now_secs() + 86_400)),
                        false => m.timeouts.remove(&(g, U)),
                    };
                });
                self.member(U).await;
            }
            // Discord tells of the start only. It ends when `turn` is called with `on` false.
            Block::TimeoutEnds => {}
            Block::Lock => {
                match on {
                    true => drop(
                        Box::pin(crate::lockdown::lock(&t.app, gid, LockKind::Blind))
                            .await
                            .unwrap(),
                    ),
                    false => drop(
                        Box::pin(crate::lockdown::unlock(&t.app, gid, None))
                            .await
                            .unwrap(),
                    ),
                }
                self.role(g, None, None).await;
                assert_eq!(
                    t.mock.lock().unwrap().roles[&g][0].2 & 1024 == 0,
                    on,
                    "the lock"
                );
            }
            Block::Setup => self.setup_run(if on { "running" } else { "done" }).await,
            Block::Gap if on => crate::gap::Watch::new(self.shard, now_secs()).failed(),
            Block::Gap => {
                limit::stood_still(&t.app.pool, now_secs() - 300, false, self.shard)
                    .await
                    .unwrap();
                crate::gap::over(self.shard);
            }
            // While it is down no worker runs ([`World::pass`]). What a start does for all servers.
            Block::Down if on => {}
            Block::Down => limit::again(&t.app.pool, limit::Who::Server(g as i64), None)
                .await
                .unwrap(),
            Block::Unavailable if on => {
                let gone = json!({"id": g.to_string(), "unavailable": true});
                let gone = Event::GuildDelete(serde_json::from_value(gone).unwrap());
                let mut watch = crate::gap::Watch::new(self.shard, now_secs());
                watch.event(&Event::GatewayHeartbeatAck, now_secs());
                crate::gap::over(self.shard);
                watch.event(&gone, now_secs());
            }
            Block::Unavailable => {
                if crate::gap::server_back(gid, now_secs()) {
                    limit::server_back(&t.app.pool, gid).await;
                }
                assert!(!crate::gap::lost(gid));
            }
            Block::Away if on => t.set(|m| drop(m.members.remove(&(g, U)))),
            Block::Away => self.join(U).await,
            Block::Passed if on => {
                brim_core::jobs::enqueue(
                    &t.app.pool,
                    g as i64,
                    "verify_grant",
                    json!({"user": U}),
                    now_secs() + 86_400,
                )
                .await
                .unwrap();
            }
            Block::Passed => {
                self.sql("DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'verify_grant'")
                    .await
            }
            Block::Off => self.verification(!on).await,
            Block::Fails(what) => {
                let what = what.replace("{g}", &g.to_string());
                t.set(|m| m.fail_at = on.then_some(what));
            }
        }
    }

    /// `secs` go by, and the jobs that are due by then are claimed.
    async fn later(&self, secs: i64) -> Vec<Job> {
        let (g, p) = (self.g as i64, &self.t.app.pool);
        self.t.set(|m| {
            m.joined
                .iter_mut()
                .filter(|j| j.0 .0 == self.g)
                .for_each(|j| *j.1 -= secs);
            for (_, until) in m.timeouts.iter_mut().filter(|t| t.0 .0 == self.g) {
                let at = until
                    .parse::<twilight_model::util::Timestamp>()
                    .unwrap()
                    .as_secs();
                *until = iso(at - secs);
            }
        });
        // What Brim keeps in memory for up to five minutes.
        self.t.app.invalidate_guild(self.t.g(self.i));
        panel::age_by(self.t.g(self.i), secs);
        sqlx::query(
            "UPDATE auto_setup_runs SET updated_at = CASE WHEN state = 'running' THEN now()
                     ELSE updated_at - make_interval(secs => $2::float8) END WHERE guild_id = $1",
        )
        .bind(g)
        .bind(secs)
        .execute(p)
        .await
        .unwrap();
        // One statement each: the workers of other tests claim every row that is due.
        let mut tx = p.begin().await.unwrap();
        sqlx::query(
            "UPDATE scheduled_jobs SET run_at = run_at - make_interval(secs => $2::float8),
                    payload = payload
                      || CASE WHEN payload->>'from' IS NULL THEN '{}' ELSE
                           jsonb_build_object('from', (payload->>'from')::bigint - $2) END
                      || CASE WHEN payload->>'paused_until' IS NULL THEN '{}' ELSE
                           jsonb_build_object('paused_until', (payload->>'paused_until')::bigint - $2) END
             WHERE guild_id = $1 AND kind IN ('verify_deadline', 'verify_look')",
        )
        .bind(g)
        .bind(secs)
        .execute(&mut *tx)
        .await
        .unwrap();
        let due: Vec<Job> = sqlx::query_as(
            "UPDATE scheduled_jobs SET locked_until = now() + interval '1 minute', attempts = attempts + 1,
                    waiting = false
             WHERE guild_id = $1 AND kind IN ('verify_deadline', 'verify_look') AND run_at <= now()
             RETURNING id, guild_id, kind, payload, attempts",
        )
        .bind(g)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        due
    }

    /// `secs` go by with a worker, or `down` without one. True when `user` is still here.
    async fn pass(&self, secs: i64, down: bool, user: u64) -> bool {
        let mut left = secs;
        while left > 0 && self.here(user) {
            let step = left.min(STEP);
            left -= step;
            let due = self.later(step).await;
            if !down {
                run_claimed(&self.t.app, due).await;
            }
        }
        self.here(user)
    }

    async fn end(&self) {
        self.t.set(|m| {
            m.fail_at = None;
            m.fail_channels.clear();
            m.gone_messages.clear();
            m.timeouts.clear();
            m.log.clear();
        });
        for sql in [
            "DELETE FROM verify_started WHERE guild_id = $1",
            "DELETE FROM auto_setup_runs WHERE guild_id = $1",
            "DELETE FROM lock_snapshots WHERE guild_id = $1",
            "DELETE FROM config_handled WHERE guild_id = $1",
            "DELETE FROM jobs_given_up WHERE guild_id = $1",
        ] {
            self.sql(sql).await;
        }
        self.t.cleanup().await;
    }
}

/// When something stands in the way (seconds after the join), and when no more. With `claimed`, it
/// comes and goes after a worker took the job and before it runs.
const TIMES: [(&str, i64, i64, bool); 4] = [
    ("at the join", 0, 60, false),
    ("in the middle", 40, 80, false),
    ("over the end", 60, 360, false),
    ("after the claim", 120, 120, true),
];

/// Runs these cases one after the other on servers of their own.
async fn table(n: u64, blocks: &[Block]) {
    let Some(t) = T::on_own_shard(n).await else {
        return;
    };
    let mut wrong = vec![];
    for &b in blocks {
        for (when, on, off, claimed) in TIMES {
            let w = World::new(&t, 0).await;
            let case = format!("{b:?} {when}");
            if on == 0 && b != Block::Away {
                Box::pin(w.turn(b, true)).await;
            }
            if b == Block::TimeoutEnds && on == 0 {
                t.set(|m| drop(m.timeouts.insert((w.g, U), iso(now_secs() + off))));
            }
            w.join(U).await;
            if matches!(b, Block::OwnRole | Block::OwnEntry) && on > 0 {
                // They saw it from the start.
                Box::pin(w.turn(b, true)).await;
                Box::pin(w.turn(b, false)).await;
            }
            if on == 0 && b == Block::Away {
                Box::pin(w.turn(b, true)).await;
            }
            let mut held = vec![];
            if claimed {
                assert!(w.pass(on - STEP, false, U).await, "{case}: gone too early");
                held = w.later(STEP).await;
                assert!(!held.is_empty(), "{case}: nothing is due");
            } else if on > 0 && !w.pass(on, false, U).await {
                wrong.push(format!("{case}: removed before it"));
            }
            if on > 0 {
                Box::pin(w.turn(b, true)).await;
                if b == Block::TimeoutEnds {
                    let end = now_secs() + (off - on).max(1);
                    t.set(|m| drop(m.timeouts.insert((w.g, U), iso(end))));
                    w.member(U).await;
                }
            }
            let gone = |w: &World| b != Block::Away && !w.here(U);
            w.pass(
                off - on,
                b == Block::Down,
                if b == Block::Away { ME } else { U },
            )
            .await;
            if gone(&w) {
                wrong.push(format!("{case}: removed during it"));
            }
            Box::pin(w.turn(b, false)).await;
            run_claimed(&t.app, held).await;
            // These stop nobody from pressing: only at the end of a limit they hold the removal.
            let breaks = !matches!(b, Block::Fails(_) | Block::Passed) || off > LIMIT;
            if breaks && (gone(&w) || !w.pass(LIMIT - STEP, false, U).await) {
                wrong.push(format!("{case}: removed before a whole limit after it"));
            }
            let stays = w.pass(AT_LAST, false, U).await;
            if stays != (b == Block::Off) {
                wrong.push(format!("{case}: stays for ever {stays}"));
            }
            w.end().await;
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

// The table in parts, so they run side by side.
#[tokio::test]
async fn who_could_not_verify_gets_a_whole_limit_channel() {
    Box::pin(table(1, &BLOCKS[..5])).await;
}
#[tokio::test]
async fn who_could_not_verify_gets_a_whole_limit_member() {
    Box::pin(table(2, &BLOCKS[5..11])).await;
}
#[tokio::test]
async fn who_could_not_verify_gets_a_whole_limit_brim() {
    Box::pin(table(3, &BLOCKS[11..18])).await;
}
#[tokio::test]
async fn a_failed_read_removes_nobody_and_loses_no_limit() {
    Box::pin(table(4, &BLOCKS[18..])).await;
}

/// Nothing stands in the way: a member goes at the end of the limit, and not a step before.
#[tokio::test]
async fn who_had_the_whole_time_is_removed_on_time() {
    let Some(t) = T::on_own_shard(5).await else {
        return;
    };
    let w = World::new(&t, 0).await;
    w.join(U).await;
    assert!(w.pass(LIMIT - STEP, false, U).await, "too early");
    // Another role and another color of a role are no break.
    t.set(|m| m.members.get_mut(&(w.g, U)).unwrap().push(GIVEN));
    w.member(U).await;
    w.role(GIVEN, None, None).await;
    assert!(!w.pass(2 * STEP, false, U).await, "too late");
    // An entry of each new member's own shows the channel, to nobody else: one that has it goes, and
    // the entry of the next one does not start the time of the first again.
    let entry = |u: u64| json!({"id": u.to_string(), "type": 1, "allow": "66560", "deny": "0"});
    let hidden = json!({"id": w.g.to_string(), "type": 0, "allow": "0", "deny": "1024"});
    w.join(U).await;
    w.channel(json!([hidden, entry(U)])).await;
    w.pass(LIMIT / 2, false, U).await;
    w.join(U + 1).await;
    w.channel(json!([hidden, entry(U), entry(U + 1)])).await;
    assert!(
        !w.pass(LIMIT / 2 + 2 * STEP, false, U).await,
        "it never ends"
    );
    assert!(w.here(U + 1));
    let closed: Option<String> =
        sqlx::query_scalar("SELECT verify_closed FROM config_handled WHERE guild_id = $1")
            .bind(w.g as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(closed, None, "called closed");
    w.end().await;
}

/// Many members whose limits run out in the same second.
#[tokio::test]
async fn many_limits_at_once_all_start_again_and_all_end() {
    let Some(t) = T::on_own_shard(6).await else {
        return;
    };
    let w = World::new(&t, 0).await;
    let users: Vec<u64> = (U..U + 60).collect();
    for u in &users {
        w.join(*u).await;
    }
    let here = || users.iter().filter(|u| w.here(**u)).count();
    // Events of the opening get lost here: the first limit that looks finds it open again.
    Box::pin(w.turn(Block::Role, true)).await;
    w.pass(LIMIT + 60, false, U).await;
    assert_eq!(here(), 60);
    t.set(|m| m.roles.get_mut(&w.g).unwrap()[0].2 = SEE);
    w.pass(LIMIT - STEP, false, U).await;
    assert_eq!(here(), 60, "removed after a part of the time");
    for _ in 0..AT_LAST / STEP {
        run_claimed(&t.app, w.later(STEP).await).await;
    }
    assert_eq!(here(), 0, "some stay for ever");
    w.end().await;
}

/// Never: a permit, the role, a bot, and who waits for staff after the website's check.
#[tokio::test]
async fn some_are_never_removed() {
    let Some(t) = T::on_own_shard(7).await else {
        return;
    };
    for who in ["permit", "role", "bot", "staff"] {
        let w = World::new(&t, 0).await;
        w.join(U).await;
        w.pass(LIMIT / 2, false, U).await;
        match who {
            "permit" => {
                sqlx::query("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 851)")
                    .bind(w.g as i64)
                    .execute(&t.app.pool)
                    .await
                    .unwrap();
                t.app.forget_level(w.g, U);
            }
            "role" => t.set(|m| m.members.get_mut(&(w.g, U)).unwrap().push(503)),
            "bot" => t.set(|m| m.bots.push(U)),
            _ => {
                w.sql(
                    r#"INSERT INTO guild_config (guild_id, version, config)
                       SELECT guild_id, 2, jsonb_set(jsonb_set(config, '{verification,alt_action}',
                           '"Hold"'), '{verification,mode}', '"Web"')
                       FROM guild_config WHERE guild_id = $1"#,
                )
                .await;
                t.app.forget_cfg(w.g);
                t.set(|m| drop(m.members.insert((w.g, 860), vec![503])));
                Box::pin(super::web_grant(
                    &t.app,
                    t.g(0),
                    Id::new(U),
                    &[860],
                    &[],
                    &[],
                ))
                .await
                .unwrap();
                // What starts the time of others again starts none for them.
                Box::pin(w.turn(Block::Role, true)).await;
                Box::pin(w.turn(Block::Role, false)).await;
            }
        }
        assert!(w.pass(20 * LIMIT, false, U).await, "{who}: removed");
        if who == "staff" {
            // They leave and come back: a new join with a limit.
            w.join(U).await;
            assert!(w.pass(LIMIT - STEP, false, U).await);
            assert!(
                !w.pass(AT_LAST, false, U).await,
                "no limit after a new join"
            );
        } else {
            let left = t.take(limit::DEADLINE).await;
            assert!(left.is_empty(), "{who}: {left:?}");
        }
        t.set(|m| m.bots.retain(|b| *b != U));
        w.end().await;
    }
}
