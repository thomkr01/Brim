//! The time a shard was not connected to Discord's gateway while Brim ran: nobody could press a
//! button then, and after a new session (not a resume) Discord sends nothing of it again.
use std::{collections::HashMap, sync::Mutex};
use twilight_gateway::{Event, ShardId};
use twilight_model::id::{marker::GuildMarker, Id};

/// The shards that are not connected now, one entry for each gap until [`over`].
static LOST: Mutex<Vec<ShardId>> = Mutex::new(vec![]);
/// Servers whose joins since this time (unix seconds) came in a gap and were not looked at yet.
static JOINS: Mutex<Option<HashMap<u64, i64>>> = Mutex::new(None);

/// Nobody can press a button in this server now: its shard is not connected.
pub(crate) fn lost(gid: Id<GuildMarker>) -> bool {
    let lost = LOST.lock().unwrap();
    lost.iter()
        .any(|s| crate::welcome::on_shard(gid.get(), Some(*s)))
}

/// The time limits moved past one gap of this shard: they count again.
pub(crate) fn over(shard: ShardId) {
    let mut lost = LOST.lock().unwrap();
    if let Some(i) = lost.iter().position(|s| *s == shard) {
        lost.remove(i);
    }
}

/// Joins in this server since then came in a gap.
pub(crate) fn note_joins(gid: Id<GuildMarker>, since: i64) {
    let mut joins = JOINS.lock().unwrap();
    let at = joins
        .get_or_insert_default()
        .entry(gid.get())
        .or_insert(since);
    *at = since.min(*at);
}

/// The start of the gap whose joins in this server nobody looked at, once.
pub(crate) fn joins_since(gid: Id<GuildMarker>) -> Option<i64> {
    JOINS.lock().unwrap().as_mut()?.remove(&gid.get())
}

/// Reads one shard's events for gaps.
pub(crate) struct Watch {
    shard: ShardId,
    /// The last time the connection was known to work.
    alive: i64,
    /// Since when it is gone.
    gone: Option<i64>,
    /// There was a session before in this process.
    session: bool,
}

impl Watch {
    /// Not connected yet, from `now` on.
    pub(crate) fn new(shard: ShardId, now: i64) -> Self {
        let mut w = Self {
            shard,
            alive: now,
            gone: None,
            session: false,
        };
        w.failed();
        w
    }

    /// The connection is gone.
    pub(crate) fn failed(&mut self) {
        if self.gone.is_none() {
            self.gone = Some(self.alive);
            LOST.lock().unwrap().push(self.shard);
        }
    }

    /// One event in gateway order. The start of the gap when it ends with this event: then the
    /// time limits move past it, and [`over`].
    pub(crate) fn event(&mut self, e: &Event, now: i64) -> Option<i64> {
        match e {
            Event::GatewayClose(_)
            | Event::GatewayHello(_)
            | Event::GatewayInvalidateSession(_)
            | Event::GatewayReconnect => {
                self.failed();
                return None;
            }
            // Also answered before the session is back.
            Event::GatewayHeartbeat | Event::GatewayHeartbeatAck => {
                if self.gone.is_none() {
                    self.alive = now;
                }
                return None;
            }
            _ => {}
        }
        self.alive = now;
        let since = self.gone.take();
        if let Event::Ready(r) = e {
            // The start of the process looks at the joins since Brim was last up.
            if let (Some(since), true) = (since, self.session) {
                for g in &r.guilds {
                    note_joins(g.id, since);
                }
            }
            self.session = true;
        }
        since
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A gap runs from the last sign of the connection to the first event of the session, the first
    /// session of the process and a resume look at no joins, and a new session does, once.
    #[test]
    fn a_new_session_names_the_gap() {
        let ready = |g: u64| -> Event {
            let user = json!({"id": "1", "username": "b", "discriminator": "0", "avatar": null,
                "bot": true, "mfa_enabled": false, "verified": true, "email": null, "flags": 0});
            let r = json!({"application": {"id": "1", "flags": 0}, "session_id": "s", "v": 10,
                "resume_gateway_url": "wss://x", "user": user,
                "guilds": [{"id": g.to_string(), "unavailable": true}]});
            Event::Ready(serde_json::from_value(r).unwrap())
        };
        // A shard and a server of no other test: the last one of very many.
        let shard = ShardId::new(1_000_002, 1_000_003);
        let g = Id::new(1_000_002 << 22);
        let mut w = Watch::new(shard, 100);
        assert!(lost(g) && !lost(Id::new(1 << 22)));
        assert_eq!(w.event(&Event::GatewayHeartbeatAck, 105), None);
        assert_eq!(w.event(&ready(g.get()), 110), Some(100));
        assert!(lost(g), "the limits did not move yet");
        over(shard);
        assert!(!lost(g));
        assert_eq!(joins_since(g), None, "the start of the process");
        assert_eq!(w.event(&Event::GatewayHeartbeatAck, 150), None);
        // A resume.
        assert_eq!(w.event(&Event::GatewayReconnect, 160), None);
        w.failed();
        assert!(lost(g));
        assert_eq!(w.event(&Event::Resumed, 170), Some(150));
        over(shard);
        assert!(!lost(g));
        assert_eq!(joins_since(g), None);
        // Two new sessions before the server's joins were looked at.
        for (gone, back) in [(180, 900), (910, 950)] {
            w.event(&Event::GatewayInvalidateSession(false), gone);
            w.event(&Event::GatewayHeartbeatAck, back - 5);
            assert!(w.event(&ready(g.get()), back).is_some());
        }
        over(shard);
        assert!(lost(g), "the second gap is not over");
        over(shard);
        assert!(!lost(g));
        assert_eq!(joins_since(g), Some(170));
        assert_eq!(joins_since(g), None, "looked at twice");
    }
}
