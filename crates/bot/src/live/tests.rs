//! The copy follows the events of a server as Discord's own lists do, and what protects a server
//! starts from it with no read.
use super::*;
use crate::test_support::{Live, ME, T};
use brim_automod::lockdown::LockKind;
use serde_json::{json, Value};
use std::time::Instant;

const VIEW: u64 = 1 << 10;
const MEMBER: u64 = 10;
const BRIM: u64 = 520;

/// One event, read as the gateway loop reads it.
fn event(kind: &str, d: &Value) -> Event {
    let text = json!({"op": 0, "s": 1, "t": kind, "d": d}).to_string();
    let m = twilight_gateway::Message::Text(text);
    crate::to_event(m).unwrap().unwrap().0
}

fn see(t: &T, kind: &str, d: &Value) -> Option<Arc<GuildInfo>> {
    observe(&t.app, &event(kind, d))
}

fn ow(id: u64, member: bool, allow: u64, deny: u64) -> Value {
    json!({"id": id.to_string(), "type": u8::from(member), "allow": allow.to_string(), "deny": deny.to_string()})
}

/// The server as `GUILD_CREATE` brings it. Its channels do not name the server.
fn whole(t: &T, gid: Id<GuildMarker>) -> Value {
    let m = t.mock.lock().unwrap();
    let l = &m.live[&gid.get()];
    let mut g = l.guild.clone();
    g["roles"] = json!(l.roles);
    g["channels"] = json!(l.channels);
    for c in g["channels"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("guild_id");
    }
    let roles: Vec<String> = m.members[&(gid.get(), ME)]
        .iter()
        .map(|r| r.to_string())
        .collect();
    let me = json!({"id": ME.to_string(), "username": "b", "discriminator": "0", "avatar": null, "bot": true});
    g["members"] = json!([{"user": me, "roles": roles, "joined_at": "2020-01-01T00:00:00.000000+00:00",
        "deaf": false, "mute": false, "flags": 0}]);
    for k in [
        "threads",
        "voice_states",
        "presences",
        "guild_scheduled_events",
    ] {
        g[k] = json!([]);
    }
    g["premium_tier"] = json!(0);
    g["unavailable"] = json!(false);
    g
}

/// A server that members see one channel of by an allow of their role, with Brim an Administrator.
async fn server(t: &T) -> Id<GuildMarker> {
    let gid = t.g(0);
    let cfg =
        json!({"logging": {"fallback": "88"}, "lockdown": {"main_roles": [MEMBER.to_string()]}});
    t.server_config(0, t.owner(), cfg).await;
    t.app.guilds.lock().unwrap().clear();
    t.set(|m| {
        let mut l = Live::new(gid.get(), t.owner(), VIEW | 1 << 11);
        l.role(
            MEMBER,
            json!({"permissions": (VIEW | 1 << 11).to_string(), "position": 1}),
        );
        l.role(
            BRIM,
            json!({"permissions": "8", "position": 5, "managed": true}),
        );
        l.channel(700, json!({"type": 4, "name": "Rooms"}));
        let seen = json!([ow(MEMBER, false, VIEW, 0), ow(50, true, VIEW, 0)]);
        l.channel(
            701,
            json!({"parent_id": "700", "permission_overwrites": seen}),
        );
        l.channel(702, json!({"type": 2, "nsfw": true}));
        m.live.insert(gid.get(), l);
        m.members.insert((gid.get(), ME), vec![BRIM]);
    });
    let quiet = (false, Instant::now());
    (t.app.log_public.lock().unwrap()).insert((gid, Id::new(88)), quiet);
    gid
}

async fn end(t: &T) {
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM quarantine_overwrites WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

fn reads(t: &T, gid: Id<GuildMarker>) -> usize {
    t.calls(&format!("GET /guilds/{gid}/channels"))
}

/// What the copy and a read of Discord say, in one form.
fn said(info: &GuildInfo, channels: &[Channel]) -> Value {
    fn sorted<T: Ord>(all: impl IntoIterator<Item = T>) -> Vec<T> {
        let mut all: Vec<T> = all.into_iter().collect();
        all.sort();
        all
    }
    let rooms = channels.iter().map(|c| {
        let ows = c.permission_overwrites.iter().flatten();
        let ows = sorted(ows.map(|o| (o.id.get(), o.allow.bits(), o.deny.bits())));
        let (name, kind) = (c.name.clone(), u8::from(c.kind));
        let nsfw = c.nsfw == Some(true);
        (c.id.get(), name, kind, c.parent_id, c.position, nsfw, ows)
    });
    json!({
        "owner": info.owner, "top": info.bot_top,
        "roles": sorted(info.roles.clone()), "perms": sorted(info.role_perms.clone()),
        "managed": sorted(info.managed.clone()), "bots": sorted(info.bots.clone()),
        "handed_out": sorted(info.unpermittable.clone()), "parents": sorted(info.parents.clone()),
        "channels": sorted(info.channels.clone()), "nsfw": sorted(info.nsfw.clone()),
        "voice": sorted(info.voice.clone()), "rooms": sorted(rooms),
    })
}

/// The copy says what Discord's own lists say.
async fn same(t: &T, gid: Id<GuildMarker>, after: &str) {
    // Straight from Discord's answers, not through the copy's own form.
    t.app.forget_info(gid);
    let info = t.app.read_info(gid).await.unwrap();
    let all = t.app.http.guild_channels(gid).await.unwrap();
    let want = said(&info, &all.models().await.unwrap());
    let have = said(
        &t.app.live.info(gid).unwrap(),
        &t.app.live.channels(gid, &[]).unwrap(),
    );
    assert_eq!(have, want, "after {after}");
}

/// Small numbers in a fixed order that looks random.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
}

/// One random change of a server and the event Discord sends for it.
fn random_change(t: &T, gid: Id<GuildMarker>, d: &mut Dice, n: u64) -> (&'static str, Value) {
    let mut m = t.mock.lock().unwrap();
    let mut mine = m.members[&(gid.get(), ME)].clone();
    let l = m.live.get_mut(&gid.get()).unwrap();
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let g = gid.to_string();
    let one = |d: &mut Dice, all: &[Value]| d.roll(all.len());
    match d.roll(9) {
        0 => {
            let tags = [
                json!({}),
                json!({"bot_id": "9"}),
                json!({"guild_connections": null}),
            ];
            let perms = (d.roll(1 << 20) as u64).to_string();
            let managed = d.roll(2) == 0;
            let r = json!({"permissions": perms, "managed": managed, "position": 1, "tags": tags[d.roll(3)]});
            l.role(1000 + n, r);
            (
                "GUILD_ROLE_CREATE",
                json!({"guild_id": g, "role": l.roles.last()}),
            )
        }
        1 | 2 => {
            let r = one(d, &l.roles);
            // Brim stays an Administrator.
            let perms = d.roll(1 << 20) as u64;
            if l.roles[r]["id"] != json!(BRIM.to_string()) {
                l.roles[r]["permissions"] = json!(perms.to_string());
            }
            l.roles[r]["name"] = json!(format!("n{n}"));
            if l.roles[r]["id"] != g.as_str() {
                l.roles[r]["position"] = json!(1 + d.roll(9));
            }
            (
                "GUILD_ROLE_UPDATE",
                json!({"guild_id": g, "role": l.roles[r]}),
            )
        }
        3 if l.roles.len() > 4 => {
            let r = l.roles.remove(3 + d.roll(l.roles.len() - 3));
            for c in &mut l.channels {
                let ows = c["permission_overwrites"].as_array_mut().unwrap();
                ows.retain(|o| o["id"] != r["id"]);
            }
            let gone = id(&r);
            mine.retain(|m| m.to_string() != gone);
            m.members.insert((gid.get(), ME), mine);
            ("GUILD_ROLE_DELETE", json!({"guild_id": g, "role_id": gone}))
        }
        4 => {
            let kind = [0, 2, 4, 13, 15][d.roll(5)];
            let role = id(&l.roles[one(d, &l.roles)]).parse().unwrap();
            let ows = json!([ow(role, false, VIEW, 0), ow(50 + n, true, 0, VIEW)]);
            let c = json!({"type": kind, "name": format!("c{n}"), "permission_overwrites": ows});
            l.channel(2000 + n, c);
            ("CHANNEL_CREATE", l.channels.last().unwrap().clone())
        }
        5 if l.channels.len() > 2 => {
            let c = l.channels.remove(d.roll(l.channels.len()));
            for x in &mut l.channels {
                if x["parent_id"] == c["id"] {
                    x["parent_id"] = Value::Null;
                }
            }
            ("CHANNEL_DELETE", c)
        }
        6 => {
            let role = id(&l.roles[one(d, &l.roles)]).parse().unwrap();
            mine = vec![BRIM, role];
            m.members.insert((gid.get(), ME), mine);
            let me = json!({"id": ME.to_string(), "username": "b", "discriminator": "0", "avatar": null, "bot": true});
            let r = json!([BRIM.to_string(), role.to_string()]);
            let d = json!({"guild_id": g, "user": me, "roles": r, "joined_at": "2020-01-01T00:00:00.000000+00:00"});
            ("GUILD_MEMBER_UPDATE", d)
        }
        _ => {
            let c = one(d, &l.channels);
            let role = id(&l.roles[one(d, &l.roles)]).parse().unwrap();
            let parent = l.channels.iter().find(|c| c["type"] == 4).map(id);
            let parent = parent.filter(|p| *p != id(&l.channels[c]));
            l.channels[c]["parent_id"] = json!(parent);
            l.channels[c]["nsfw"] = json!(d.roll(2) == 0);
            l.channels[c]["position"] = json!(d.roll(9));
            l.channels[c]["permission_overwrites"] = json!([ow(role, false, 0, VIEW)]);
            ("CHANNEL_UPDATE", l.channels[c].clone())
        }
    }
}

/// 200 changes, and permission writes of Brim whose events have not come: after each one the copy
/// is what a read of Discord gives.
#[tokio::test]
async fn the_copy_follows_the_events() {
    let Some(t) = T::new(883).await else { return };
    let gid = server(&t).await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    same(&t, gid, "the start").await;
    let mut d = Dice(20);
    for n in 0..200 {
        let (kind, data) = random_change(&t, gid, &mut d, n);
        see(&t, kind, &data);
        same(&t, gid, &format!("{n}: {kind} {data}")).await;
        if n % 5 == 0 {
            let mut all = t.app.live.channels(gid, &[]).unwrap();
            all.sort_by_key(|c| c.id);
            let c = &all[d.roll(all.len())];
            let o = http_model::PermissionOverwrite {
                id: Id::new(gid.get()),
                kind: http_model::PermissionOverwriteType::Role,
                allow: Some(Permissions::empty()),
                deny: Some(Permissions::VIEW_CHANNEL),
            };
            put_overwrite(&t.app, gid, c.id, &o, None).await.unwrap();
            same(&t, gid, "a permission put on").await;
            if n % 2 == 0 {
                let of = Of::Role(gid.cast());
                drop_overwrite(&t.app, gid, c.id, of, None).await.unwrap();
                same(&t, gid, "a permission taken off").await;
            }
            // Then its events come.
            let all = t.mock.lock().unwrap().live[&gid.get()].channels.clone();
            all.iter().for_each(|c| drop(see(&t, "CHANNEL_UPDATE", c)));
        }
    }
    let mut g = whole(&t, gid);
    g["owner_id"] = json!("77");
    t.set(|m| m.live.get_mut(&gid.get()).unwrap().guild["owner_id"] = json!("77"));
    see(&t, "GUILD_UPDATE", &g);
    same(&t, gid, "a new owner").await;
    // A role that changed: the answer is the server before it.
    let mut r = g["roles"][0].clone();
    let old = t.app.live.info(gid).unwrap().role_perms[&gid.cast()];
    r["permissions"] = json!((old ^ VIEW).to_string());
    let was = see(
        &t,
        "GUILD_ROLE_UPDATE",
        &json!({"guild_id": gid, "role": r}),
    )
    .unwrap();
    assert_eq!(was.role_perms[&gid.cast()], old);
    let now = t.app.guild_info(gid).await.unwrap();
    assert_eq!(now.role_perms[&gid.cast()], old ^ VIEW);
    // Brim is removed.
    see(&t, "GUILD_DELETE", &json!({"id": gid}));
    assert!(!t.app.live.has(gid));
    end(&t).await;
}

/// Brim's own permission writes against the events of the channel, in each order they can come, and
/// a category whose channels follow it.
#[tokio::test]
async fn an_own_write_and_a_newer_event() {
    let Some(t) = T::on_own_shard(21).await else {
        return;
    };
    let gid = server(&t).await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let live = &t.app.live;
    let (room, role) = (Id::new(701), Id::<GenericMarker>::new(MEMBER));
    let of = |allow: u64, deny: u64| PermissionOverwrite {
        id: role,
        kind: PermissionOverwriteType::Role,
        allow: Permissions::from_bits_retain(allow),
        deny: Permissions::from_bits_retain(deny),
    };
    let has = |channel: u64| {
        let all = live.channels(gid, &[]).unwrap();
        let c = all.into_iter().find(|c| c.id.get() == channel).unwrap();
        let mut ows = c.permission_overwrites.unwrap().into_iter();
        ows.find(|o| o.id == role)
    };
    let comes = |o: Option<PermissionOverwrite>| {
        let ows: Vec<Value> = o.iter().map(|o| json!(o)).collect();
        let c = json!({"id": "701", "type": 0, "guild_id": gid, "name": "new", "position": 1,
            "permission_overwrites": ows});
        see(&t, "CHANNEL_UPDATE", &c);
    };
    let (open, shut, other) = (Some(of(VIEW, 0)), Some(of(0, VIEW)), Some(of(VIEW, 1 << 6)));
    // Its event and a newer change of somebody else come before the answer.
    let call = live.begin(gid, room, role, shut);
    comes(shut);
    comes(open);
    live.answered(gid, call, true);
    assert_eq!(has(701), open, "the newer event was lost");
    // An older event comes after the answer.
    let call = live.begin(gid, room, role, shut);
    live.answered(gid, call, true);
    assert_eq!(has(701), shut);
    comes(other);
    assert_eq!(has(701), shut, "the own write was lost");
    comes(shut);
    comes(other);
    assert_eq!(has(701), other, "the own write came back");
    // Two of its own, then the events of both.
    for new in [shut, None] {
        let call = live.begin(gid, room, role, new);
        live.answered(gid, call, true);
    }
    assert_eq!(has(701), None);
    comes(shut);
    assert_eq!(has(701), None, "the second write was lost");
    comes(None);
    comes(open);
    assert_eq!(has(701), open);
    // One that Discord refuses changes nothing, and one whose event never shows it ends.
    let call = live.begin(gid, room, role, shut);
    live.answered(gid, call, false);
    assert_eq!(has(701), open);
    let call = live.begin(gid, room, role, shut);
    live.answered(gid, call, true);
    live.change(gid, |c| {
        let own = &mut c.channels.get_mut(&room).unwrap().own;
        own[0].answered = Instant::now().checked_sub(OWN_FOR);
    });
    assert_eq!(has(701), open);
    // The channels that have the overwrites of their category follow it.
    comes(None);
    let c = json!({"id": "701", "type": 0, "guild_id": gid, "name": "new", "position": 1,
        "parent_id": "700", "permission_overwrites": []});
    see(&t, "CHANNEL_UPDATE", &c);
    let call = live.begin(gid, Id::new(700), role, shut);
    live.answered(gid, call, true);
    assert_eq!((has(700), has(701), has(702)), (shut, shut, None));
    end(&t).await;
}

/// A channel Brim may not see comes as a stand-in: it is left out, as a read leaves it out, until
/// Discord sends the real one.
#[tokio::test]
async fn a_hidden_channel_is_left_out() {
    let Some(t) = T::new(884).await else { return };
    let gid = server(&t).await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let ids = || {
        let all = t.app.live.channels(gid, &[]).unwrap();
        let mut all: Vec<u64> = all.iter().map(|c| c.id.get()).collect();
        all.sort_unstable();
        all
    };
    let mut c = json!({"id": "702", "type": 0, "guild_id": gid, "position": 2, "name": HIDDEN,
        "flags": 1 << 17, "permission_overwrites": [ow(gid.get(), false, 0, VIEW)]});
    see(&t, "CHANNEL_UPDATE", &c);
    assert_eq!(ids(), [700, 701]);
    assert!(!(t.app.live.info(gid).unwrap().channels).contains(&Id::new(702)));
    // One that somebody gave this name keeps its members.
    let own = json!([ow(gid.get(), false, 0, VIEW), ow(50, true, VIEW, 0)]);
    c["permission_overwrites"] = own;
    see(&t, "CHANNEL_UPDATE", &c);
    assert_eq!(ids(), [700, 701, 702]);
    end(&t).await;
}

/// A blind lock, its unlock, twenty quarantines and the checks ask Discord for no channel list: it
/// gives only 10 a minute.
#[tokio::test]
async fn protection_reads_no_channel_list() {
    let Some(t) = T::new(885).await else { return };
    let gid = server(&t).await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let app = &t.app;
    let denied = |channel: u64, id: u64| {
        let m = t.mock.lock().unwrap();
        let all = &m.live[&gid.get()].channels;
        let c = all.iter().find(|c| c["id"] == json!(channel.to_string()));
        let ows = c.unwrap()["permission_overwrites"].as_array().unwrap();
        let o = ows.iter().find(|o| o["id"] == json!(id.to_string()));
        o.is_some_and(|o| o["deny"].as_str().unwrap().parse::<u64>().unwrap() & VIEW != 0)
    };
    for u in 0..20 {
        let mut c = t.mock.lock().unwrap().live[&gid.get()].channels[1].clone();
        let ows = c["permission_overwrites"].as_array_mut().unwrap();
        ows.push(ow(60 + u, true, VIEW, 0));
        t.set(|m| m.live.get_mut(&gid.get()).unwrap().channels[1] = c.clone());
        see(&t, "CHANNEL_UPDATE", &c);
        crate::antinuke::hide_channels(app, gid, Id::new(60 + u), &[])
            .await
            .unwrap();
        assert!(denied(701, 60 + u), "member {u} still sees the channel");
    }
    // No event of Brim's own writes has come, and the second lock still sees the first unlock.
    for _ in 0..2 {
        assert!(crate::lockdown::lock(app, gid, LockKind::Blind)
            .await
            .unwrap());
        assert!(denied(701, MEMBER));
        crate::lockdown::unlock(app, gid, None).await.unwrap();
        assert!(!denied(701, MEMBER));
    }
    // A restore made a channel again during a blind lock, and names its roles too.
    assert!(crate::lockdown::lock(app, gid, LockKind::Blind)
        .await
        .unwrap());
    let c = {
        let mut m = t.mock.lock().unwrap();
        let l = m.live.get_mut(&gid.get()).unwrap();
        let seen = json!([ow(MEMBER, false, VIEW, 0)]);
        l.channel(800, json!({"permission_overwrites": seen}));
        l.channels.last().unwrap().clone()
    };
    see(&t, "CHANNEL_CREATE", &c);
    crate::lockdown::lock_new_channels(app, gid, &[800, gid.get(), MEMBER])
        .await
        .unwrap();
    assert!(denied(800, MEMBER));
    app.is_immune(gid, Id::new(60)).await.unwrap();
    assert_eq!(reads(&t, gid), 0);
    end(&t).await;
}

/// While the connection to Discord is gone, Discord is asked, and the copy counts when it does not
/// answer soon. An event that could not be read gives a new copy.
#[tokio::test]
async fn an_unsure_copy_is_the_second_choice() {
    let Some(t) = T::on_own_shard(20).await else {
        return;
    };
    let gid = server(&t).await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let shard = ShardId::new((gid.get() >> 22) as u32, u32::MAX);
    let mut watch = gap::Watch::new(shard, 1);
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        l.channel(703, json!({}));
    });
    let count = async || channels(&t.app, gid, &[]).await.unwrap().len();
    assert_eq!(
        count().await,
        4,
        "the connection is gone, so Discord is asked"
    );
    assert_eq!(t.app.guild_info(gid).await.unwrap().channels.len(), 4);
    let list = format!("/guilds/{gid}/channels");
    t.set(|m| m.slow = vec![(list, 20_000)]);
    let at = Instant::now();
    assert_eq!(count().await, 3, "the copy");
    assert!(at.elapsed() < PATIENCE * 2, "{:?}", at.elapsed());
    t.set(|m| m.slow.clear());
    watch.event(&Event::Resumed, 2);
    gap::over(shard);
    // What was read in this gap does not come back in the next one.
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    watch.failed();
    t.set(|m| m.live.get_mut(&gid.get()).unwrap().channels.truncate(3));
    assert_eq!(t.app.guild_info(gid).await.unwrap().channels.len(), 3);
    watch.event(&Event::Resumed, 3);
    gap::over(shard);
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        l.channel(703, json!({}));
    });
    see(
        &t,
        "CHANNEL_DELETE",
        &json!({"id": "703", "type": 0, "guild_id": gid}),
    );
    let before = reads(&t, gid);
    assert_eq!(count().await, 3);
    assert_eq!(reads(&t, gid), before, "sure again");
    // A channel that was made a moment ago: its event comes in while the lock waits for it.
    let c = t.mock.lock().unwrap().live[&gid.get()].channels[3].clone();
    let late = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        see(&t, "CHANNEL_CREATE", &c);
    };
    let (all, ()) = tokio::join!(channels(&t.app, gid, &[703]), late);
    assert_eq!(all.unwrap().len(), 4);
    assert_eq!(reads(&t, gid), before);
    // One whose event never comes is asked for.
    channels(&t.app, gid, &[999]).await.unwrap();
    assert_eq!(reads(&t, gid), before + 1);
    let d = json!({"op": 0, "s": 1, "t": "CHANNEL_UPDATE", "d": {"id": "703", "guild_id": gid, "type": "?"}});
    unread(&t.app, &d.to_string());
    for _ in 0..100 {
        if t.app.live.has(gid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    same(&t, gid, "an event that could not be read").await;
    end(&t).await;
}

/// Discord takes a deleted role out of every channel and tells it with the one event of the role.
fn delete_role(t: &T, gid: Id<GuildMarker>, role: u64) {
    let id = json!(role.to_string());
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        l.roles.retain(|r| r["id"] != id);
        for c in &mut l.channels {
            let ows = c["permission_overwrites"].as_array_mut().unwrap();
            ows.retain(|o| o["id"] != id);
        }
    });
    let gone = json!({"guild_id": gid.to_string(), "role_id": id});
    see(t, "GUILD_ROLE_DELETE", &gone);
}

/// The (allow, deny) of `role` in each channel.
fn access(t: &T, gid: Id<GuildMarker>, role: &Value) -> Vec<(u64, u64, u64)> {
    let num = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    let all = t.mock.lock().unwrap().live[&gid.get()].channels.clone();
    let of = |c: &Value| {
        let mut ows = c["permission_overwrites"].as_array().unwrap().iter();
        let o = ows.find(|o| o["id"] == *role)?;
        Some((num(&c["id"]), num(&o["allow"]), num(&o["deny"])))
    };
    all.iter().filter_map(of).collect()
}

/// A nuke deleted the Member role: the role comes back with what it could do in the channels that
/// are still there. Never more than it had when it was deleted, also from an older backup. In a
/// lock it stays locked, and the unlock gives everything back, also to the roles nobody deleted.
#[tokio::test]
async fn a_role_made_again_gets_its_channels_back() {
    const SEND: u64 = 1 << 11;
    let Some(t) = T::new(652).await else { return };
    let gid = server(&t).await;
    let g = gid.get();
    t.set(|m| {
        let l = m.live.get_mut(&g).unwrap();
        let hidden = |more: Vec<Value>| {
            let all = [vec![ow(g, false, 0, VIEW)], more].concat();
            json!({"permission_overwrites": all})
        };
        l.channel(710, hidden(vec![ow(MEMBER, false, VIEW | SEND, 0)]));
        l.channel(711, hidden(vec![ow(MEMBER, false, VIEW, 0)]));
        l.channel(
            712,
            json!({"permission_overwrites": [ow(MEMBER, false, 0, SEND)]}),
        );
    });
    let save = async || {
        let image = crate::backup::snapshot(&t.app.http, gid).await.unwrap();
        sqlx::query("INSERT INTO backups (guild_id, image) VALUES ($1, $2)")
            .bind(g as i64)
            .bind(sqlx::types::Json(image))
            .execute(&t.app.pool)
            .await
            .unwrap();
    };
    let back = async |role: u64| -> Value {
        let ids = [role].into_iter().collect();
        let r = crate::backup::recreate(&t.app, gid, &ids, None).await;
        assert!(r.unwrap().back.contains(&role));
        let l = &t.mock.lock().unwrap().live[&g];
        l.roles.iter().find(|r| r["position"] == 1).unwrap()["id"].clone()
    };
    let is = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    save().await;
    // Since the backup staff took 711 from the members.
    t.set(|m| {
        let l = m.live.get_mut(&g).unwrap();
        let c = l.channels.iter_mut().find(|c| c["id"] == "711").unwrap();
        c["permission_overwrites"] = json!([ow(g, false, 0, VIEW)]);
    });
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let want = [(701, VIEW, 0), (710, VIEW | SEND, 0), (712, 0, SEND)];
    assert_eq!(access(&t, gid, &json!(MEMBER.to_string())), want);
    delete_role(&t, gid, MEMBER);
    // Discord sends the server again after an outage.
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    // A backup that was taken after the nuke does not have the role.
    save().await;
    let new = back(MEMBER).await;
    assert_eq!(access(&t, gid, &new), want, "after the nuke");

    // Again, now under a lock of one channel and a lock of the server.
    save().await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    t.app.forget_cfg(g);
    let perms = |role: &Value| {
        let m = t.mock.lock().unwrap();
        let mut all = m.live[&g].roles.iter();
        is(&all.find(|r| r["id"] == *role).unwrap()["permissions"])
    };
    let everyone = json!(g.to_string());
    for k in [LockKind::Channel(710), LockKind::Blind] {
        assert!(crate::lockdown::lock(&t.app, gid, k).await.unwrap());
    }
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    let locked = access(&t, gid, &new);
    assert_ne!(locked, want);
    assert_eq!(perms(&everyone) & (VIEW | SEND), 0);
    delete_role(&t, gid, is(&new));
    let new = back(is(&new)).await;
    assert_eq!(access(&t, gid, &new), locked, "it came back unlocked");
    assert_eq!(perms(&new) & (VIEW | SEND), 0);
    crate::lockdown::unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(access(&t, gid, &new), want, "after the unlock");
    for r in [&everyone, &new] {
        assert_eq!(perms(r) & (VIEW | SEND), VIEW | SEND, "{r}");
    }

    // The role was deleted before the server was hidden.
    save().await;
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    delete_role(&t, gid, is(&new));
    let hide = crate::lockdown::lock(&t.app, gid, LockKind::Blind).await;
    assert!(hide.unwrap());
    let new = back(is(&new)).await;
    let sees = access(&t, gid, &new);
    assert!(sees.iter().all(|a| a.1 & VIEW == 0), "{sees:?}");
    crate::lockdown::unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(access(&t, gid, &new), want);
    t.exec("DELETE FROM backups WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    end(&t).await;
}

/// `tshoot` reads the server again: what a deleted role had stays.
#[tokio::test]
async fn a_new_read_keeps_what_a_deleted_role_had() {
    let Some(t) = T::new(36).await else { return };
    let gid = server(&t).await;
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        let ows = json!([ow(MEMBER, false, VIEW, 0)]);
        l.channel(710, json!({"permission_overwrites": ows}));
    });
    see(&t, "GUILD_CREATE", &whole(&t, gid));
    delete_role(&t, gid, MEMBER);
    let had = t.app.live.had(gid, MEMBER).unwrap();
    assert!(had.contains(&(710, VIEW, 0)), "{had:?}");
    assert!(crate::live::renew_now(&t.app, gid).await);
    assert_eq!(t.app.live.had(gid, MEMBER), Some(had));
    end(&t).await;
}
