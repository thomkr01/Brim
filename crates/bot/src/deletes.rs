//! Deletes of messages that Brim does not allow. The first one in a channel goes at once; the ones
//! that come while it is on its way go together in one call after it, so a spam wave does not wait
//! for the limit of single deletes.
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

use tokio::sync::oneshot;
use twilight_model::id::{
    marker::{ChannelMarker, GuildMarker, MessageMarker},
    Id,
};

use crate::{app::App, http_err};

type Channel = Id<ChannelMarker>;
type Message = Id<MessageMarker>;

/// The most messages that Discord deletes in one call, and their greatest age, less a minute.
const TOGETHER: usize = 100;
const OLDEST_MS: u64 = (14 * 86_400 - 60) * 1000;
/// How long the event of a delete can take to come in.
const EVENT_WAIT: Duration = Duration::from_secs(120);

struct Waiting {
    guild: Id<GuildMarker>,
    message: Message,
    /// Dropped when the message is gone, or its delete failed.
    _done: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct Deletes {
    /// A channel with a delete on its way, and the messages that wait for the next call.
    lines: Mutex<HashMap<Channel, VecDeque<Waiting>>>,
    /// The messages of each call for several, for [`Deletes::ours`].
    together: Mutex<Vec<(Instant, HashSet<Message>)>>,
}

impl Deletes {
    /// One of Brim's own calls deleted these messages together.
    pub(crate) fn ours(&self, ids: &[Message]) -> bool {
        let sent = self.together.lock().unwrap();
        sent.iter().any(|(_, s)| ids.iter().all(|i| s.contains(i)))
    }

    fn note(&self, ids: &[Message]) {
        let mut sent = self.together.lock().unwrap();
        sent.retain(|(at, _)| at.elapsed() < EVENT_WAIT);
        sent.push((Instant::now(), ids.iter().copied().collect()));
    }
}

/// Deletes the message and returns when it is gone. A refusal is only logged; what an outage or a
/// long wait stops goes on as a job.
pub(crate) async fn delete(app: &App, guild: Id<GuildMarker>, channel: Channel, message: Message) {
    let (done, gone) = oneshot::channel();
    let waiting = Waiting {
        guild,
        message,
        _done: done,
    };
    let starts = {
        let mut lines = app.deletes.lines.lock().unwrap();
        match lines.get_mut(&channel) {
            Some(line) => {
                line.push_back(waiting);
                false
            }
            None => {
                lines.insert(channel, VecDeque::from([waiting]));
                true
            }
        }
    };
    // In a task of its own, so it does not end with the event that started it. Shutdown waits for
    // it: the waiting messages are only in memory.
    if starts {
        match crate::invites::arc(app) {
            Some(app) => crate::events::spawn_waited(async move { work(&app, channel).await }),
            None => Box::pin(work(app, channel)).await,
        }
    }
    let _ = crate::events::off_turn(gone).await;
}

/// Deletes the waiting messages of a channel until none is left.
async fn work(app: &App, channel: Channel) {
    // A task that stops early frees the channel, and nobody waits for it any more.
    struct Free<'a>(&'a App, Channel, bool);
    impl Drop for Free<'_> {
        fn drop(&mut self) {
            if self.2 {
                self.0.deletes.lines.lock().unwrap().remove(&self.1);
            }
        }
    }
    let mut free = Free(app, channel, true);
    let mut most = 1;
    loop {
        let batch: Vec<Waiting> = {
            let mut lines = app.deletes.lines.lock().unwrap();
            let line = lines.entry(channel).or_default();
            if line.is_empty() {
                lines.remove(&channel);
                free.2 = false;
                return;
            }
            line.drain(..line.len().min(most)).collect()
        };
        most = TOGETHER;
        let guild = batch[0].guild;
        let ids: BTreeSet<Message> = batch.iter().map(|w| w.message).collect();
        let now = crate::app::now_secs() as u64 * 1000;
        let (old, mut new): (Vec<_>, Vec<_>) = ids.into_iter().partition(|m| {
            let sent = (m.get() >> 22) + 1_420_070_400_000;
            now.saturating_sub(sent) > OLDEST_MS
        });
        if new.len() > 1 && together(app, guild, channel, &new).await {
            new.clear();
        }
        for id in old.into_iter().chain(new) {
            let r = http_err::short_waits(app.http.delete_message(channel, id)).await;
            if let Err(e) = r {
                if !http_err::gone(&e) {
                    failed(app, guild, channel, &[id], e.into()).await;
                }
            }
        }
    }
}

/// Deletes 2 to 100 messages in one call. False: Discord does not take them together.
async fn together(app: &App, guild: Id<GuildMarker>, channel: Channel, ids: &[Message]) -> bool {
    // Before the call: the event can come before the answer.
    app.deletes.note(ids);
    match http_err::short_waits(app.http.delete_messages(channel, ids)).await {
        Ok(_) => true,
        Err(e) if http_err::status(&e) == Some(400) => false,
        Err(e) => {
            if !http_err::gone(&e) {
                failed(app, guild, channel, ids, e.into()).await;
            }
            true
        }
    }
}

async fn failed(
    app: &App,
    guild: Id<GuildMarker>,
    channel: Channel,
    ids: &[Message],
    e: anyhow::Error,
) {
    tracing::warn!(?e, %channel, messages = ids.len(), "deleting messages failed");
    if !http_err::passing(&e) {
        return;
    }
    let secs = http_err::wait_secs(&e).unwrap_or(10) as u32;
    for &id in ids {
        if let Err(e) = crate::reply::delete_later(app, guild, channel, id, secs).await {
            tracing::warn!(?e, %channel, "queueing a delete failed");
        }
    }
}
