//! Bans that Brim makes by itself. Discord answers one ban at a time per server, so a raid of 500
//! accounts took minutes. One call can ban 200 people, but a server gets only one such call in a
//! few seconds.
//!
//! So a ban goes at once and alone while no other is on its way. The bans that wait behind it gather
//! and go together, and while the next call for many has to wait, they go on one by one.
use crate::{app::App, discord_health, events::off_turn, http_err, live};
use anyhow::Result;
use brim_automod::join::Action;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    sync::{oneshot, Notify},
    time::Instant,
};
use twilight_http::request::AuditLogReason;
use twilight_http_ratelimiting::pace;
use twilight_model::{
    guild::Permissions,
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

/// The most people Discord bans in one call.
const MOST: usize = 200;
/// Fewer waiting bans than this go one by one: the call for many stays free for a wave.
const TOGETHER: usize = 3;
/// How long a wave gathers before its first call.
const GATHER: Duration = Duration::from_millis(250);
/// How long a server that refused the call for many gets single bans only.
const ONE_BY_ONE: Duration = Duration::from_secs(600);

/// The bans on their way, per server.
#[derive(Default)]
pub struct Bans(Mutex<HashMap<Id<GuildMarker>, Line>>);

#[derive(Default)]
struct Line {
    /// Oldest first.
    waiting: Vec<Waiting>,
    /// A single ban is on its way.
    single: bool,
    /// A call for many is on its way.
    many: bool,
    /// When the wave that waits now began to gather.
    gathers: Option<Instant>,
    /// No call for many before this time.
    many_from: Option<Instant>,
    changed: Arc<Notify>,
}

struct Waiting {
    id: u64,
    user: Id<UserMarker>,
    reason: String,
    /// A call for many did not ban it: it goes alone, and that answer counts.
    alone: bool,
    told: oneshot::Sender<Told>,
}

/// What a waiting ban learns from the call for many.
enum Told {
    Banned,
    NoAnswer(String),
}

/// Discord did not answer a call for many. It can have banned them, and it did no harm to ban
/// somebody again: the caller tries again later.
#[derive(Debug)]
struct NoAnswer(String);

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoAnswer {}

/// What a waiting ban does next.
enum Next {
    /// It goes alone.
    Alone,
    /// It takes these along.
    Many(Vec<Waiting>),
    /// It waits for the others, or until this time.
    Wait(Option<Instant>),
}

/// A place in the line. It ends with its caller.
struct Place<'a> {
    app: &'a App,
    gid: Id<GuildMarker>,
    id: u64,
    changed: Arc<Notify>,
    /// Its single ban is on its way.
    single: bool,
    /// Its call for many is on its way.
    many: bool,
}

impl<'a> Place<'a> {
    fn new(
        app: &'a App,
        gid: Id<GuildMarker>,
        user: Id<UserMarker>,
        reason: &str,
    ) -> (Self, oneshot::Receiver<Told>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Relaxed);
        let (told, answer) = oneshot::channel();
        let mut all = app.bans.0.lock().unwrap();
        let line = all.entry(gid).or_default();
        line.waiting.push(Waiting {
            id,
            user,
            reason: reason.into(),
            alone: false,
            told,
        });
        let place = Self {
            app,
            gid,
            id,
            changed: line.changed.clone(),
            single: false,
            many: false,
        };
        (place, answer)
    }

    fn line<R>(&self, f: impl FnOnce(&mut Line) -> R) -> R {
        f(self.app.bans.0.lock().unwrap().entry(self.gid).or_default())
    }

    /// Only the oldest ban of each reason acts, the others wait for it. `many`: Brim may use the
    /// call for many here.
    fn next(&mut self, reason: &str, many: bool) -> Next {
        let now = Instant::now();
        let (next, single, took) = self.line(|line| {
            if let Some(i) = line.waiting.iter().position(|w| w.alone) {
                if line.waiting[i].id == self.id && !line.single {
                    line.waiting.remove(i);
                    line.single = true;
                    return (Next::Alone, true, false);
                }
            }
            // One call has one reason.
            let same = |w: &&Waiting| w.reason == reason && !w.alone;
            let first = line.waiting.iter().position(|w| same(&w));
            let own = first.filter(|&i| line.waiting[i].id == self.id);
            let wave = many && !line.many && {
                line.waiting.iter().filter(same).take(TOGETHER).count() == TOGETHER
            };
            let Some(own) = own else {
                // The oldest one learns that a wave begins.
                if wave && line.gathers.is_none() {
                    line.gathers = Some(now);
                    line.changed.notify_waiters();
                }
                return (Next::Wait(None), false, false);
            };
            let mut until = None;
            if wave {
                let gathered = *line.gathers.get_or_insert(now) + GATHER;
                let from = line.many_from.map_or(gathered, |t| t.max(gathered));
                if from <= now {
                    let (mut take, mut stay) = (vec![], vec![]);
                    for w in line.waiting.drain(..) {
                        match same(&&w) && take.len() < MOST {
                            true => take.push(w),
                            false => stay.push(w),
                        }
                    }
                    (line.waiting, line.many, line.gathers) = (stay, true, None);
                    return (Next::Many(take), false, true);
                }
                until = Some(from);
            }
            if !line.single {
                line.waiting.remove(own);
                line.single = true;
                return (Next::Alone, true, false);
            }
            (Next::Wait(until), false, false)
        });
        self.single |= single;
        self.many |= took;
        if single || took {
            // Another one is the oldest now.
            self.changed.notify_waiters();
        }
        next
    }

    /// The call for many ended. `back`: these wait again, in front.
    fn many_done(&mut self, from: Option<Instant>, back: Vec<Waiting>) {
        self.many = false;
        self.line(|line| {
            line.many = false;
            line.many_from = from;
            let late = std::mem::take(&mut line.waiting);
            // Whose caller stopped does not wait again.
            let back = back.into_iter().filter(|w| !w.told.is_closed());
            line.waiting = back.chain(late).collect();
        });
        self.changed.notify_waiters();
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut all = self.app.bans.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(line) = all.get_mut(&self.gid) {
            line.waiting.retain(|w| w.id != self.id);
            line.single &= !self.single;
            line.many &= !self.many;
            if line.waiting.is_empty() {
                line.gathers = None;
            }
        }
        let now = Instant::now();
        all.retain(|_, l| {
            let busy = l.single || l.many || !l.waiting.is_empty();
            busy || l.many_from.is_some_and(|t| t > now)
        });
        drop(all);
        self.changed.notify_waiters();
    }
}

/// Bans `user`, together with others when many wait. The answer is that of this person.
pub(crate) async fn ban(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    reason: &str,
) -> Result<()> {
    // Boxed: the callers are large already.
    off_turn(Box::pin(line_up(app, gid, user, reason))).await
}

async fn line_up(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    reason: &str,
) -> Result<()> {
    let needs = Permissions::BAN_MEMBERS | Permissions::MANAGE_GUILD;
    let (mut place, mut answer) = Place::new(app, gid, user, reason);
    loop {
        let changed = place.changed.clone();
        // Before the look at the line: a change after it is not missed.
        let changed = changed.notified();
        let until = match place.next(reason, live::may(app, gid, needs)) {
            Next::Alone => break,
            Next::Many(all) => {
                together(&mut place, reason, all).await;
                continue;
            }
            Next::Wait(until) => until,
        };
        let time = async {
            match until {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            told = &mut answer => match told {
                Ok(Told::Banned) => return Ok(()),
                Ok(Told::NoAnswer(e)) => return Err(NoAnswer(e).into()),
                // The caller that held the call for many stopped.
                Err(_) => break,
            },
            _ = changed => {}
            _ = time => {}
        }
    }
    // Looked at and counted with the place held, so the next one knows of a refusal.
    if discord_health::refusing(gid.get(), Action::Ban) {
        return Err(discord_health::Refusing.into());
    }
    let done = app.http.create_ban(gid, user).reason(reason).await;
    let done = done.map(drop).map_err(anyhow::Error::from);
    if let Err(e) = &done {
        if discord_health::note(gid.get(), Action::Ban, e) {
            discord_health::tell(app, gid.get()).await;
        }
    }
    done
}

/// One call for all of these, and each one's answer.
async fn together(place: &mut Place<'_>, reason: &str, all: Vec<Waiting>) {
    let users: Vec<_> = all.iter().map(|w| w.user).collect();
    let (app, gid) = (place.app, place.gid);
    // A wait comes back at once: the bans go on one by one until its end.
    let call = pace::hand_back(Duration::ZERO, async {
        let call = app.http.bulk_guild_ban(gid, &users).reason(reason);
        anyhow::Ok(call.await?.model().await?)
    });
    let e = match call.await {
        Ok(done) => {
            tracing::info!(%gid, banned = done.banned_users.len(), of = users.len(), "banned together");
            let is_banned = |w: &Waiting| done.banned_users.contains(&w.user);
            let (banned, rest) = all.into_iter().partition::<Vec<_>, _>(is_banned);
            place.many_done(None, alone(rest));
            for w in banned {
                let _ = w.told.send(Told::Banned);
            }
            return;
        }
        Err(e) => e,
    };
    if let Some(wait) = http_err::held(&e) {
        return place.many_done(Some(Instant::now() + wait.0), all);
    }
    let refused = http_err::refused(&e);
    // 400 is Discord's answer when it banned none of them, for example because all are banned.
    let from = http_err::status_any(&e)
        .is_some_and(|s| s != 400 && refused)
        .then(|| Instant::now() + ONE_BY_ONE);
    tracing::warn!(?e, %gid, of = users.len(), "banning together failed");
    if refused {
        return place.many_done(from, alone(all));
    }
    place.many_done(from, vec![]);
    let why = http_err::why(&e);
    for w in all {
        let _ = w.told.send(Told::NoAnswer(why.clone()));
    }
}

/// These go one by one now.
fn alone(all: Vec<Waiting>) -> Vec<Waiting> {
    all.into_iter()
        .map(|w| Waiting { alone: true, ..w })
        .collect()
}

#[cfg(test)]
mod tests;
