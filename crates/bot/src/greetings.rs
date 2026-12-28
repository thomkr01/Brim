//! Greetings (Community): a post when a member joins and, when `leave` is on, when one leaves.
//! A join is greeted after Join Gate let the member stay, or after their own verification pass
//! (never from the mass grant `verify::grant_all`). Nothing is greeted while Brim protects the
//! server, and a greeting that waits when protection starts is dropped. One queue per server in
//! memory: at most one post a second, a gathered post when many wait, nothing older than a minute.
//! A restart drops what waits (seconds of greetings), so there is nothing to resume.
use crate::app::App;
use brim_core::msgvars::escape;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use twilight_model::{
    channel::message::AllowedMentions,
    id::{
        marker::{ChannelMarker, GuildMarker, UserMarker},
        Id,
    },
    user::User,
};

/// One post a second at most: Discord allows 5 posts in 5 seconds in a channel, and Brim shares
/// one rate limiter for every call.
const PACE: Duration = Duration::from_secs(1);
/// A greeting this late is not posted.
const MAX_AGE: Duration = Duration::from_secs(60);
/// More joins than this waiting: they go together in one post.
const GATHER_OVER: usize = 10;
/// Members in one gathered post.
const GATHER_MAX: usize = 20;
/// A leave waits this long, so the audit entry of Brim's own kick or ban arrives first.
const LEAVE_WAIT: Duration = Duration::from_secs(5);
/// Items one server's queue holds; more than a minute of posts cannot be sent anyway.
const MAX_QUEUE: usize = 60 * GATHER_MAX;

struct Item {
    user: u64,
    name: String,
    leave: bool,
    at: Instant,
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    running: bool,
}

static QUEUES: LazyLock<Mutex<HashMap<u64, Queue>>> = LazyLock::new(Default::default);
/// Members Brim kicked or banned itself, by (server, member), and when: that leave gets no goodbye.
static REMOVED: LazyLock<Mutex<HashMap<(u64, u64), Instant>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A member (never a bot) joined and may stay (Join Gate is done, no raid caught them, and they
/// need no verification), or passed verification themselves.
pub(crate) async fn on_join(app: &App, gid: Id<GuildMarker>, user: &User) {
    let Ok(cfg) = app.cfg(gid.get()).await else {
        return;
    };
    if !cfg.greetings.enabled {
        return;
    }
    // A member who joins while Brim protects is never greeted, also not later.
    if crate::protecting::now_or_doubt(app, gid).await.is_some() {
        return;
    }
    push(app, gid, item(user.id.get(), name(user), false));
}

fn name(user: &User) -> String {
    user.global_name
        .clone()
        .unwrap_or_else(|| user.name.clone())
}

/// A member left. No goodbye for one Brim removed itself, or one who never passed verification.
pub(crate) async fn on_leave(app: &App, gid: Id<GuildMarker>, user: &User) {
    if user.bot {
        return;
    }
    let Ok(cfg) = app.cfg(gid.get()).await else {
        return;
    };
    if !cfg.greetings.enabled || !cfg.greetings.leave {
        return;
    }
    if cfg.verification.enabled {
        match unverified(app, gid, user.id).await {
            Ok(false) => {}
            Ok(true) => return,
            Err(e) => {
                tracing::warn!(?e, %gid, "reading a leaver's verification failed");
                return;
            }
        }
    }
    push(app, gid, item(user.id.get(), name(user), true));
}

/// Brim's own kick or ban of a member: their leave gets no goodbye.
pub(crate) fn on_audit(app: &App, e: &twilight_model::guild::audit_log::AuditLogEntry) {
    use twilight_model::guild::audit_log::AuditLogEventType as A;
    if !matches!(e.action_type, A::MemberKick | A::MemberBanAdd) || e.user_id != Some(app.me) {
        return;
    }
    let (Some(g), Some(t)) = (e.guild_id, e.target_id) else {
        return;
    };
    let mut m = lock(&REMOVED);
    if m.len() > 10_000 {
        m.retain(|_, at| at.elapsed() < MAX_AGE);
    }
    m.insert((g.get(), t.get()), Instant::now());
}

/// A member still waiting for verification: held by a join quarantine, a time limit runs, or they
/// joined and did not pass yet.
async fn unverified(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM quarantines WHERE guild_id = $1 AND user_id = $2 AND on_join)
             OR EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'verify_deadline'
                       AND payload->>'user' = $3)
             OR EXISTS(SELECT 1 FROM verify_waiting WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(gid.get() as i64)
    .bind(user.get() as i64)
    .bind(user.get().to_string())
    .fetch_one(&app.pool)
    .await?)
}

fn item(user: u64, name: String, leave: bool) -> Item {
    Item {
        user,
        name,
        leave,
        at: Instant::now(),
    }
}

fn push(app: &App, gid: Id<GuildMarker>, it: Item) {
    let start = add(lock(&QUEUES).entry(gid.get()).or_default(), it);
    if start {
        match crate::invites::arc(app) {
            Some(app) => {
                crate::stop::spawn(run(app, gid));
            }
            // Before the first gateway event: nothing can post yet.
            None => {
                lock(&QUEUES).remove(&gid.get());
            }
        }
    }
}

/// Adds to a queue, the oldest out when it is full; true when no worker runs it yet.
fn add(q: &mut Queue, it: Item) -> bool {
    if q.items.len() >= MAX_QUEUE {
        q.items.pop_front();
    }
    q.items.push_back(it);
    !std::mem::replace(&mut q.running, true)
}

/// What one post holds.
enum Post {
    One(Item),
    Many(Vec<Item>),
}

/// The next post of a queue, or None when nothing is ready. Old items go first; a leave waits
/// [`LEAVE_WAIT`] and is dropped when Brim removed the member.
fn next(q: &mut VecDeque<Item>, guild: u64, now: Instant) -> Option<Post> {
    q.retain(|i| now.duration_since(i.at) < MAX_AGE);
    {
        let removed = lock(&REMOVED);
        // Near this leave only: the member may have come back since and left by themselves.
        let by_brim = |i: &Item| {
            let at = removed.get(&(guild, i.user));
            at.is_some_and(|at| i.at.saturating_duration_since(*at) < MAX_AGE)
        };
        q.retain(|i| !(i.leave && by_brim(i)));
    }
    let joins = q.iter().filter(|i| !i.leave).count();
    if joins > GATHER_OVER {
        let mut many = vec![];
        let mut rest = VecDeque::new();
        while let Some(i) = q.pop_front() {
            if !i.leave && many.len() < GATHER_MAX {
                many.push(i);
            } else {
                rest.push_back(i);
            }
        }
        *q = rest;
        return Some(Post::Many(many));
    }
    let ready = q
        .iter()
        .position(|i| !i.leave || now.duration_since(i.at) >= LEAVE_WAIT)?;
    q.remove(ready).map(Post::One)
}

/// The server's queue: one post a second until it is empty.
async fn run(app: Arc<App>, gid: Id<GuildMarker>) {
    // The System Messages channel and the member count, read again after a minute in a long run.
    let mut server: Option<(Option<Id<ChannelMarker>>, u64)> = None;
    let mut read_at = Instant::now();
    loop {
        tokio::time::sleep(PACE).await;
        let post = {
            let mut all = lock(&QUEUES);
            let Some(q) = all.get_mut(&gid.get()) else {
                return;
            };
            if q.items.is_empty() {
                all.remove(&gid.get());
                return;
            }
            next(&mut q.items, gid.get(), Instant::now())
        };
        let Some(post) = post else { continue };
        let cfg = match app.cfg(gid.get()).await {
            Ok(c) if c.greetings.enabled => c,
            _ => continue,
        };
        // Protection started while these waited: they joined in it, so they are dropped.
        if crate::protecting::now_or_doubt(&app, gid).await.is_some() {
            if let Some(q) = lock(&QUEUES).get_mut(&gid.get()) {
                q.items.clear();
            }
            continue;
        }
        if server.is_none() || read_at.elapsed() >= MAX_AGE {
            read_at = Instant::now();
            server = match app.http.guild(gid).with_counts(true).await {
                Ok(r) => r.model().await.ok().map(|g| {
                    let n = g
                        .approximate_member_count
                        .unwrap_or(g.member_count.unwrap_or(0));
                    (g.system_channel_id, n)
                }),
                Err(e) => {
                    tracing::warn!(?e, %gid, "reading the server for a greeting failed");
                    None
                }
            };
        }
        let (system, count) = server.unwrap_or((None, 0));
        let g = &cfg.greetings;
        let leave = matches!(&post, Post::One(i) if i.leave);
        let channel = if leave {
            g.leave_channel.or(g.channel)
        } else {
            g.channel
        }
        .or(system);
        let Some(channel) = channel else { continue };
        if let Err(e) = send(&app, gid, channel, post, count).await {
            tracing::warn!(?e, %gid, "posting a greeting failed");
        }
    }
}

async fn send(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    post: Post,
    count: u64,
) -> anyhow::Result<()> {
    let guild_name = crate::verify::guild_name(app, gid).await;
    let (guild_name, count) = (escape(&guild_name), count.to_string());
    let (key, users, mention, name, many) = match &post {
        Post::One(i) => (
            if i.leave { "greet.leave" } else { "greet.join" },
            vec![i.user],
            format!("<@{}>", i.user),
            escape(&i.name),
            String::new(),
        ),
        Post::Many(list) => (
            "greet.join_many",
            list.iter().map(|i| i.user).collect(),
            String::new(),
            String::new(),
            list.len().to_string(),
        ),
    };
    let members = users
        .iter()
        .map(|u| format!("<@{u}>"))
        .collect::<Vec<_>>()
        .join(", ");
    let vars = [
        ("member", mention.as_str()),
        ("member.username", name.as_str()),
        ("gr_members", members.as_str()),
        ("gr_count", many.as_str()),
        ("guild.name", guild_name.as_str()),
        ("guild.member_count", count.as_str()),
    ];
    let (text, embeds) = crate::giveaways::rendered(app, gid, key, &vars).await;
    // A goodbye pings nobody; a greeting pings only the greeted members, never a role or everyone.
    let mentions = AllowedMentions {
        users: if key == "greet.leave" {
            vec![]
        } else {
            users.into_iter().map(Id::new).collect()
        },
        ..Default::default()
    };
    app.http
        .create_message(channel)
        .content(&text)
        .embeds(&embeds)
        .allowed_mentions(Some(&mentions))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(user: u64, leave: bool, ago: u64, now: Instant) -> Item {
        Item {
            user,
            name: String::new(),
            leave,
            at: now - Duration::from_secs(ago),
        }
    }

    #[test]
    fn a_queue_paces_gathers_and_drops_old_ones() {
        let now = Instant::now() + Duration::from_secs(120);
        let mut q: VecDeque<Item> = VecDeque::new();
        // One join: posted alone; a fresh leave waits, an old one goes.
        q.push_back(it(1, true, 1, now));
        q.push_back(it(2, false, 0, now));
        assert!(matches!(next(&mut q, 9, now), Some(Post::One(i)) if i.user == 2));
        assert!(next(&mut q, 9, now).is_none());
        let later = now + LEAVE_WAIT;
        assert!(matches!(next(&mut q, 9, later), Some(Post::One(i)) if i.user == 1 && i.leave));
        // A greeting over a minute late is dropped.
        q.push_back(it(3, false, 61, now));
        assert!(next(&mut q, 9, now).is_none() && q.is_empty());
        // Over 10 joins wait: one post of at most 20, the rest wait for the next.
        for u in 0..25 {
            q.push_back(it(100 + u, false, 0, now));
        }
        q.push_back(it(7, true, 0, now));
        assert!(matches!(next(&mut q, 9, now), Some(Post::Many(l)) if l.len() == GATHER_MAX));
        assert_eq!(q.len(), 6);
        assert!(matches!(next(&mut q, 9, now), Some(Post::One(i)) if !i.leave));
        // Brim removed the member: no goodbye.
        lock(&REMOVED).insert((9, 7), now);
        while let Some(p) = next(&mut q, 9, later) {
            assert!(matches!(p, Post::One(i) if !i.leave));
        }
        assert!(q.is_empty());
        // They came back, and a long time later they left by themselves.
        let late = now + 2 * MAX_AGE;
        q.push_back(it(7, true, 5, late));
        assert!(matches!(next(&mut q, 9, late), Some(Post::One(i)) if i.user == 7 && i.leave));
    }

    /// A greeting posts in the picked channel and pings only the member; nothing posts while Brim
    /// protects; no goodbye for a member still waiting for verification.
    #[tokio::test]
    async fn greets_after_the_join_and_never_while_protecting() {
        let Some(t) = crate::test_support::T::new(62).await else {
            return;
        };
        crate::invites::set_app(&t.app);
        let (g, ch, u) = (t.g(0), t.base * 10 + 5, t.base * 10 + 1);
        let cfg = serde_json::json!({"greetings": {"enabled": true, "channel": ch.to_string(), "leave": true},
                                     "verification": {"enabled": true}});
        t.server_config(0, t.owner(), cfg).await;
        let posts = || {
            t.mock
                .lock()
                .unwrap()
                .log
                .iter()
                .filter(|l| l.starts_with("POST") && l.contains(&format!("channels/{ch}/messages")))
                .cloned()
                .collect::<Vec<_>>()
        };
        let user = |id: u64| -> User {
            serde_json::from_value(serde_json::json!({"id": id.to_string(), "username": "x", "discriminator": "0", "avatar": null})).unwrap()
        };
        on_join(&t.app, g, &user(u)).await;
        tokio::time::sleep(Duration::from_millis(1600)).await;
        let sent = posts();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(
            sent[0].contains(&format!("<@{u}>"))
                && sent[0].contains(&format!("\"users\":[\"{u}\"]")),
            "{}",
            sent[0]
        );
        // A member still waiting for verification leaves: no goodbye.
        sqlx::query("INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, 'verify_deadline', $2, now() + interval '1 hour')")
            .bind(g.get() as i64)
            .bind(serde_json::json!({"user": u + 1}))
            .execute(&t.app.pool)
            .await
            .unwrap();
        on_leave(&t.app, g, &user(u + 1)).await;
        // Panic mode runs: a join is not greeted, now or later.
        sqlx::query("INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, 'panic_end', '{}', now() + interval '1 hour')")
            .bind(g.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        on_join(&t.app, g, &user(u + 2)).await;
        tokio::time::sleep(Duration::from_millis(1600) + LEAVE_WAIT).await;
        assert_eq!(posts().len(), 1, "{:?}", posts());
        sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1")
            .bind(g.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }

    /// With action Nothing a joiner has no time limit: until they pass they count as unverified all
    /// the same, and nothing of it stays after a leave.
    #[tokio::test]
    async fn a_joiner_with_no_time_limit_counts_as_unverified() {
        let Some(t) = crate::test_support::T::new(29).await else {
            return;
        };
        let g = t.g(0);
        let role = 503u64;
        let cfg = serde_json::json!({"verification": {"enabled": true, "mode": "Web", "target": "Everyone",
            "on_fail": "Nothing", "roles": [role.to_string()], "channel": "700"}});
        crate::quarantine_tests::server(&t, 0, cfg).await;
        let (stays, leaves) = (t.base * 10 + 1, t.base * 10 + 2);
        for u in [stays, leaves] {
            t.set(|m| {
                m.members.insert((g.get(), u), vec![]);
            });
            crate::verify::on_join(&t.app, g, Id::new(u), false, false, None, None).await;
            assert!(unverified(&t.app, g, Id::new(u)).await.unwrap());
        }
        let passed = crate::verify::web_grant(&t.app, g, Id::new(stays), &[], &[], &[]).await;
        assert!(passed.is_ok(), "{passed:?}");
        assert!(!unverified(&t.app, g, Id::new(stays)).await.unwrap());
        let gone = serde_json::from_value(serde_json::json!({"guild_id": g.to_string(),
            "user": {"id": leaves.to_string(), "username": "u", "discriminator": "0", "avatar": null}}))
        .unwrap();
        let gone = twilight_gateway::Event::MemberRemove(gone);
        crate::events::handle(t.app.clone(), gone, Default::default()).await;
        assert!(!unverified(&t.app, g, Id::new(leaves)).await.unwrap());
        t.cleanup().await;
    }

    /// A 5,000-member join wave in 10 seconds: at most one post a second, every member in a post
    /// or dropped as late, and the queue never holds more than [`MAX_QUEUE`].
    #[test]
    #[ignore]
    fn a_join_wave_stays_under_the_limits() {
        let start = Instant::now();
        let mut q = Queue::default();
        let (mut posts, mut greeted, mut most) = (0, 0, 0);
        for second in 0..120u64 {
            let now = start + Duration::from_secs(second);
            if second < 10 {
                for u in 0..500 {
                    add(
                        &mut q,
                        Item {
                            user: second * 500 + u,
                            name: String::new(),
                            leave: false,
                            at: now,
                        },
                    );
                }
            }
            most = most.max(q.items.len());
            match next(&mut q.items, 1, now) {
                Some(Post::Many(l)) => (posts, greeted) = (posts + 1, greeted + l.len()),
                Some(Post::One(_)) => (posts, greeted) = (posts + 1, greeted + 1),
                None => {}
            }
        }
        assert!(posts <= 70, "one post a second: {posts}");
        assert!(most <= MAX_QUEUE, "memory stays flat: {most}");
        assert!(q.items.is_empty() && greeted <= 70 * GATHER_MAX);
        println!("{posts} posts, {greeted} members greeted, most waiting {most}");
    }
}
