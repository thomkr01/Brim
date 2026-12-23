//! The time a shard was not connected to Discord's gateway while Brim ran: nobody could press a
//! button then, and after a new session (not a resume) Discord sends nothing of it again. The same
//! for one server that is not available at Discord while the connection stands.
use crate::verify::limit::SHORT_GAP;
use std::{collections::HashMap, sync::Mutex};
use twilight_gateway::{Event, ShardId};
use twilight_model::id::{marker::GuildMarker, Id};

/// The shards that are not connected now, one entry for each gap until [`over`].
static LOST: Mutex<Vec<ShardId>> = Mutex::new(vec![]);
/// The shards whose missed events have not all come yet: a resume sends them one by one, and the
/// first of them ends the gap in [`LOST`].
static BEHIND: Mutex<Vec<ShardId>> = Mutex::new(vec![]);
/// The servers that are not available at Discord now.
static AWAY: Mutex<Option<HashMap<u64, Away>>> = Mutex::new(None);
/// Servers whose joins since this time (unix seconds) came in a gap and were not looked at yet.
static JOINS: Mutex<Option<HashMap<u64, i64>>> = Mutex::new(None);

struct Away {
    since: i64,
    /// A session began and the server is not there yet: its limits started again with the session.
    new: bool,
    /// It is there again, and its time limits are on their way.
    back: bool,
}

/// Nobody can press a button in this server now: its shard is not connected, or Discord says that the
/// server is not available.
pub(crate) fn lost(gid: Id<GuildMarker>) -> bool {
    if (AWAY.lock().unwrap().as_ref()).is_some_and(|a| a.contains_key(&gid.get())) {
        return true;
    }
    let lost = LOST.lock().unwrap();
    lost.iter()
        .any(|s| crate::welcome::on_shard(gid.get(), Some(*s)))
}

/// Events of this server are missing, or still on their way: it is [`lost`], or its shard has not
/// got all the events of the gap yet.
pub(crate) fn behind(gid: Id<GuildMarker>) -> bool {
    let on = |s: &ShardId| crate::welcome::on_shard(gid.get(), Some(*s));
    BEHIND.lock().unwrap().iter().any(on) || lost(gid)
}

/// The time limits moved past one gap of this shard: they count again.
pub(crate) fn over(shard: ShardId) {
    let mut lost = LOST.lock().unwrap();
    if let Some(i) = lost.iter().position(|s| *s == shard) {
        lost.remove(i);
    }
}

/// Discord says that the server is not available, from `since` on.
fn server_gone(gid: Id<GuildMarker>, since: i64, new: bool) {
    let mut away = AWAY.lock().unwrap();
    let a = away.get_or_insert_default().entry(gid.get());
    let a = a.or_insert(Away {
        since,
        new,
        back: false,
    });
    a.new &= new;
    a.back = false;
}

/// The server is there, in gateway order. True: its time limits start again, and then
/// [`server_over`]. Not when it came right after the start of a session.
pub(crate) fn server_back(gid: Id<GuildMarker>, now: i64) -> bool {
    let mut away = AWAY.lock().unwrap();
    let Some(all) = away.as_mut() else {
        return false;
    };
    let Some(a) = all.get_mut(&gid.get()) else {
        return false;
    };
    if a.new && now - a.since <= SHORT_GAP {
        all.remove(&gid.get());
        return false;
    }
    a.back = true;
    true
}

/// The time limits of the server count again, unless it went away once more meanwhile.
pub(crate) fn server_over(gid: Id<GuildMarker>) {
    if let Some(all) = AWAY.lock().unwrap().as_mut() {
        if all.get(&gid.get()).is_some_and(|a| a.back) {
            all.remove(&gid.get());
        }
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
            let mut behind = BEHIND.lock().unwrap();
            if !behind.contains(&self.shard) {
                behind.push(self.shard);
            }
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
        // Both come after the last event that was missed.
        if matches!(e, Event::Resumed | Event::Ready(_)) {
            BEHIND.lock().unwrap().retain(|s| *s != self.shard);
        }
        if let Event::GuildDelete(g) = e {
            match g.unavailable {
                Some(true) => {
                    server_gone(g.id, now, false);
                    note_joins(g.id, now);
                }
                // Brim was removed.
                _ => drop(AWAY.lock().unwrap().as_mut().map(|a| a.remove(&g.id.get()))),
            }
        }
        if let Event::Ready(r) = e {
            // Each of these servers comes with its own event. One that is on the list no more never
            // does.
            if let Some(a) = AWAY.lock().unwrap().as_mut() {
                a.retain(|g, _| {
                    !crate::welcome::on_shard(*g, Some(self.shard))
                        || r.guilds.iter().any(|s| s.id.get() == *g)
                });
            }
            for g in &r.guilds {
                server_gone(g.id, now, true);
            }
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

    fn ready(servers: &[u64]) -> Event {
        let user = json!({"id": "1", "username": "b", "discriminator": "0", "avatar": null,
            "bot": true, "mfa_enabled": false, "verified": true, "email": null, "flags": 0});
        let list = servers.iter();
        let list = list.map(|g| json!({"id": g.to_string(), "unavailable": true}));
        let r = json!({"application": {"id": "1", "flags": 0}, "session_id": "s", "v": 10,
            "resume_gateway_url": "wss://x", "user": user, "guilds": list.collect::<Vec<_>>()});
        Event::Ready(serde_json::from_value(r).unwrap())
    }

    /// One server is not available at Discord while the connection stands, or is not there yet after
    /// a new session: only it is lost, until its own event says that it is back.
    #[test]
    fn one_server_is_away() {
        let gone = |g: u64, unavailable: bool| {
            let v = json!({"id": g.to_string(), "unavailable": unavailable});
            Event::GuildDelete(serde_json::from_value(v).unwrap())
        };
        let (total, n) = (1_000_005, 1_000_004u64);
        let shard = ShardId::new(n as u32, total);
        let ids = [n << 22, (n << 22) + 1, (n << 22) + 2];
        let [a, b, c] = ids.map(Id::new);
        let mut w = Watch::new(shard, 100);
        assert_eq!(w.event(&ready(&ids), 110), Some(100));
        over(shard);
        assert!([a, b, c].iter().all(|g| lost(*g)), "none has come yet");
        for g in [a, b, c] {
            assert!(!server_back(g, 115), "the limits started at the start");
            assert!(!lost(g));
        }
        assert_eq!(w.event(&gone(a.get(), true), 200), None);
        assert!(lost(a) && !lost(b));
        // Still away over a new session, then gone again before the limits moved.
        w.event(&Event::GatewayInvalidateSession(false), 205);
        w.event(&ready(&ids), 210);
        over(shard);
        assert!(!server_back(b, 220) && !server_back(c, 220));
        assert!(server_back(a, 230));
        assert!(lost(a), "the limits did not move yet");
        w.event(&gone(a.get(), true), 231);
        server_over(a);
        assert!(lost(a), "the second time is not over");
        assert!(server_back(a, 240));
        server_over(a);
        assert!(!lost(a));
        assert_eq!(joins_since(a), Some(200));
        assert_eq!(joins_since(b), Some(200));
        // One that never came back in time, one that removed Brim, and one that is on the list of
        // the next session no more.
        w.event(&gone(b.get(), true), 300);
        w.event(&gone(c.get(), true), 300);
        w.event(&gone(b.get(), false), 310);
        assert!(!lost(b) && lost(c));
        w.event(&Event::GatewayInvalidateSession(false), 320);
        w.event(&ready(&ids[..1]), 330);
        over(shard);
        assert!(!lost(c) && lost(a));
        assert!(server_back(a, 330 + SHORT_GAP + 1), "it came late");
        server_over(a);
    }

    /// A gap runs from the last sign of the connection to the first event of the session, the first
    /// session of the process and a resume look at no joins, and a new session does, once.
    #[test]
    fn a_new_session_names_the_gap() {
        // A shard and a server of no other test: the last one of very many.
        let shard = ShardId::new(1_000_002, 1_000_003);
        let g = Id::new(1_000_002 << 22);
        let mut w = Watch::new(shard, 100);
        assert!(lost(g) && !lost(Id::new(1 << 22)));
        assert_eq!(w.event(&Event::GatewayHeartbeatAck, 105), None);
        assert_eq!(w.event(&ready(&[g.get()]), 110), Some(100));
        assert!(lost(g), "the limits did not move yet");
        over(shard);
        assert!(!server_back(g, 111) && !lost(g));
        assert_eq!(joins_since(g), None, "the start of the process");
        assert_eq!(w.event(&Event::GatewayHeartbeatAck, 150), None);
        // A resume.
        assert_eq!(w.event(&Event::GatewayReconnect, 160), None);
        w.failed();
        assert!(lost(g));
        assert!(behind(g));
        assert_eq!(w.event(&Event::Resumed, 170), Some(150));
        over(shard);
        assert!(!lost(g) && !behind(g));
        assert_eq!(joins_since(g), None);
        // Two new sessions before the server's joins were looked at.
        for (gone, back) in [(180, 900), (910, 950)] {
            w.event(&Event::GatewayInvalidateSession(false), gone);
            w.event(&Event::GatewayHeartbeatAck, back - 5);
            assert!(w.event(&ready(&[g.get()]), back).is_some());
        }
        over(shard);
        assert!(lost(g), "the second gap is not over");
        over(shard);
        server_back(g, 950);
        assert!(!lost(g));
        assert_eq!(joins_since(g), Some(170));
        assert_eq!(joins_since(g), None, "looked at twice");
        // The first missed event ends the gap, but others are still on their way until `Resumed`.
        w.event(&Event::GatewayReconnect, 972);
        let v = json!({"guild_id": g.to_string(), "role_id": "5"});
        let missed = Event::RoleDelete(serde_json::from_value(v).unwrap());
        assert!(w.event(&missed, 973).is_some());
        over(shard);
        assert!(!lost(g) && behind(g));
        w.event(&Event::Resumed, 974);
        assert!(!behind(g));
    }

    /// Twilight says nothing when the connection breaks with no close message. Events are missing
    /// from then on, not from the end of the next try to connect.
    #[tokio::test]
    async fn a_silent_break_is_known_at_once() {
        use base64::Engine;
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use twilight_gateway::{ConfigBuilder, Intents, Shard};
        let gateway = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", gateway.local_addr().unwrap());
        // A shard and a server of no other test.
        let shard = ShardId::new(1_000_006, 1_000_007);
        let g = Id::new(1_000_006 << 22);
        let (cut, cut_now) = tokio::sync::oneshot::channel::<()>();
        let resume = url.clone();
        tokio::spawn(async move {
            let (socket, _) = gateway.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let (mut line, mut key) = (String::new(), String::new());
            while line != "\r\n" {
                line.clear();
                socket.read_line(&mut line).await.unwrap();
                if let Some((name, value)) = line.split_once(": ") {
                    if name.eq_ignore_ascii_case("sec-websocket-key") {
                        key = value.trim().to_owned() + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
                    }
                }
            }
            let key = sha1_smol::Sha1::from(key).digest().bytes();
            let key = base64::engine::general_purpose::STANDARD.encode(key);
            let hello = json!({"op": 10, "d": {"heartbeat_interval": 60_000}});
            let user = json!({"id": "1", "username": "b", "discriminator": "0", "avatar": null,
                "bot": true, "mfa_enabled": false, "verified": true, "email": null, "flags": 0});
            let ready = json!({"op": 0, "s": 1, "t": "READY", "d": {"session_id": "s", "v": 10,
                "application": {"id": "1", "flags": 0}, "resume_gateway_url": resume,
                "user": user, "guilds": []}});
            let mut out = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {key}\r\n\r\n"
            )
            .into_bytes();
            // A frame of 126 bytes or more has its length in two bytes.
            for text in [hello, ready].map(|v| format!("{:<126}", v.to_string())) {
                out.extend([0x81, 126]);
                out.extend((text.len() as u16).to_be_bytes());
                out.extend(text.as_bytes());
            }
            socket.write_all(&out).await.unwrap();
            cut_now.await.unwrap();
            // The end of the stream, with no close message. The next connection gets no answer.
            socket.shutdown().await.unwrap();
            let _ = socket.read_to_end(&mut vec![]).await;
            let _silent = gateway.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let config = ConfigBuilder::new("t".into(), Intents::GUILDS).proxy_url(url);
        let mut conn = Shard::with_config(shard, config.build());
        let mut w = Watch::new(shard, 100);
        while behind(g) {
            let m = crate::next_message(&mut conn, &mut w).await.unwrap();
            let e = crate::to_event(m.unwrap()).unwrap().unwrap().0;
            if w.event(&e, 100).is_some() {
                over(shard);
            }
        }
        cut.send(()).unwrap();
        // The new connection takes up to 10 seconds to fail.
        let wait = std::time::Duration::from_secs(2);
        let next = tokio::time::timeout(wait, crate::next_message(&mut conn, &mut w)).await;
        assert!(next.is_err(), "twilight told of the break: {next:?}");
        assert!(behind(g) && lost(g));
    }
}
