//! Logs that Discord did not take for now: an outage, or a limit with a long wait. They stay in
//! memory and go out when Discord answers again, in their order and up to 10 in one message. A
//! restart loses the ones that wait.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use futures_util::StreamExt;
use twilight_http_ratelimiting::pace;
use twilight_model::{
    channel::message::Embed,
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

use crate::{
    app::App,
    events::{fits, post_embeds, public, warn_public},
    http_err,
};

type Channel = Id<ChannelMarker>;

/// How long a log waits before it is given up.
const KEEP: Duration = Duration::from_secs(3600);
/// How many logs wait at most. With more, the channel with the most messages loses its oldest one.
const MOST: usize = 2000;
/// The wait after a failed try: twice as long each time.
const WAITS: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(60));

/// Logs that go out in one message.
struct Batch {
    guild: Id<GuildMarker>,
    embeds: Vec<Embed>,
    /// The same for every try, so Discord knows a message whose answer was lost (`pace::once`).
    work: i64,
    /// Sent before: no more logs join it, as Discord knows only the same message again.
    tried: bool,
    since: Instant,
}

struct Line {
    batches: VecDeque<Batch>,
    next: Instant,
    wait: Duration,
}

/// The waiting logs of each channel, oldest first.
#[derive(Default)]
pub struct LateLogs(Mutex<HashMap<Channel, Line>>);

/// The number of a new message for `pace::once`: the running job's, or one of its own.
pub(crate) fn work() -> i64 {
    pace::work().unwrap_or_else(rand::random)
}

impl LateLogs {
    /// Logs of this channel wait: a new one goes behind them.
    pub(crate) fn waiting(&self, channel: Channel) -> bool {
        self.0.lock().unwrap().contains_key(&channel)
    }

    /// Keeps logs of `channel` until Discord takes them. `tried`: the number of the try that failed.
    pub(crate) fn keep(
        &self,
        guild: Id<GuildMarker>,
        channel: Channel,
        embeds: Vec<Embed>,
        tried: Option<i64>,
    ) {
        let mut lines = self.0.lock().unwrap();
        let line = lines.entry(channel).or_insert_with(|| Line {
            batches: VecDeque::new(),
            next: Instant::now() + WAITS.0,
            wait: WAITS.0,
        });
        match line.batches.back_mut() {
            Some(b)
                if tried.is_none() && !b.tried && b.guild == guild && fits(&b.embeds, &embeds) =>
            {
                b.embeds.extend(embeds);
            }
            _ => line.batches.push_back(Batch {
                guild,
                embeds,
                work: tried.unwrap_or_else(rand::random),
                tried: tried.is_some(),
                since: Instant::now(),
            }),
        }
        let logs = |l: &Line| l.batches.iter().map(|b| b.embeds.len()).sum::<usize>();
        while lines.values().map(logs).sum::<usize>() > MOST {
            let Some((channel, line)) = lines.iter_mut().max_by_key(|(_, l)| l.batches.len())
            else {
                break;
            };
            let lost = line.batches.pop_front().map_or(0, |b| b.embeds.len());
            tracing::warn!(%channel, lost, "too many logs wait for Discord: the oldest are lost");
            let channel = *channel;
            if line.batches.is_empty() {
                lines.remove(&channel);
            }
        }
    }

    /// The first message of `channel`, which counts as sent from now on. Too old ones are dropped.
    fn first(&self, channel: Channel) -> Option<(Id<GuildMarker>, Vec<Embed>, i64)> {
        let mut lines = self.0.lock().unwrap();
        let line = lines.get_mut(&channel)?;
        while let Some(b) = line.batches.pop_front_if(|b| b.since.elapsed() > KEEP) {
            tracing::warn!(%channel, lost = b.embeds.len(), "Discord took no logs for an hour: lost");
        }
        let Some(b) = line.batches.front_mut() else {
            lines.remove(&channel);
            return None;
        };
        b.tried = true;
        Some((b.guild, b.embeds.clone(), b.work))
    }

    /// The try `work` ended: `instead` takes its place, for a message that Discord refused.
    fn ended(&self, channel: Channel, work: i64, instead: Vec<Embed>) {
        let mut lines = self.0.lock().unwrap();
        let Some(line) = lines.get_mut(&channel) else {
            return;
        };
        if let Some(b) = line.batches.pop_front_if(|b| b.work == work) {
            for e in instead.into_iter().rev() {
                line.batches.push_front(Batch {
                    guild: b.guild,
                    embeds: vec![e],
                    work: rand::random(),
                    tried: true,
                    since: b.since,
                });
            }
        }
        line.wait = WAITS.0;
        if line.batches.is_empty() {
            lines.remove(&channel);
        }
    }

    /// The next try of `channel` waits: as long as Discord said, or twice as long as before.
    fn hold(&self, channel: Channel, secs: Option<i32>) {
        if let Some(line) = self.0.lock().unwrap().get_mut(&channel) {
            let wait = secs.map(|s| Duration::from_secs(s.max(1) as u64));
            line.next = Instant::now() + wait.unwrap_or(line.wait);
            line.wait = (line.wait * 2).min(WAITS.1);
        }
    }

    fn due(&self, now: Instant) -> Vec<Channel> {
        let lines = self.0.lock().unwrap();
        let due = lines.iter().filter(|(_, l)| l.next <= now);
        due.map(|(&c, _)| c).collect()
    }
}

/// Posts these logs in one message, or keeps them when Discord cannot take them now. An error means
/// that Discord refused them.
pub(crate) async fn post(
    app: &App,
    guild: Id<GuildMarker>,
    channel: Channel,
    embeds: Vec<Embed>,
) -> Result<()> {
    if app.late_logs.waiting(channel) {
        app.late_logs.keep(guild, channel, embeds, None);
        return Ok(());
    }
    let work = work();
    let sent = http_err::short_waits(pace::once(work, post_embeds(app, channel, &embeds))).await;
    match sent {
        Err(e) if http_err::passing(&e) => {
            tracing::warn!(?e, %channel, "Discord took no log, trying again");
            app.late_logs.keep(guild, channel, embeds, Some(work));
            Ok(())
        }
        sent => sent,
    }
}

/// Sends the waiting logs until none is left or Discord takes no more.
async fn send_line(app: &App, channel: Channel, stopped: impl Fn() -> bool) {
    while let Some((guild, embeds, work)) = app.late_logs.first(channel) {
        if stopped() {
            return;
        }
        let sent = async {
            if public(app, guild, channel).await? {
                warn_public(app, channel).await;
                anyhow::bail!("@everyone can read the channel by now");
            }
            pace::once(work, post_embeds(app, channel, &embeds)).await
        };
        // A long wait comes back at once, so one channel does not keep the others waiting.
        match pace::hand_back(WAITS.0, Box::pin(sent)).await {
            Ok(()) => app.late_logs.ended(channel, work, vec![]),
            Err(e) if http_err::passing(&e) => {
                app.late_logs.hold(channel, http_err::wait_secs(&e));
                return;
            }
            Err(e) => {
                tracing::warn!(?e, %channel, "sending a log that waited failed");
                // One bad log must not lose the others: each goes alone.
                let alone = embeds.len() > 1;
                app.late_logs
                    .ended(channel, work, if alone { embeds } else { vec![] });
            }
        }
    }
}

async fn send(app: &App, channels: Vec<Channel>, stopped: impl Fn() -> bool + Copy) {
    futures_util::stream::iter(channels)
        .map(|c| send_line(app, c, stopped))
        .buffer_unordered(8)
        .collect::<()>()
        .await;
}

/// Sends the waiting logs once Discord answers again.
pub async fn run(app: Arc<App>, mut pause: crate::stop::Pause) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    while pause.wait(tick.tick()).await.is_some() {
        let due = app.late_logs.due(Instant::now());
        send(&app, due, || pause.stopped()).await;
    }
}

/// One last short try at shutdown.
pub async fn last_try(app: &App) {
    let all = app.late_logs.due(Instant::now() + KEEP * 2);
    let _ = tokio::time::timeout(Duration::from_secs(3), send(app, all, || false)).await;
}
