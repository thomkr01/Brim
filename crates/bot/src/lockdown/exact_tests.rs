//! Whole locks and unlocks against the mock Discord: who can write and see meanwhile, and that the
//! unlock leaves every permission as it was.
use super::*;
use crate::test_support::{Live, ME, T};
use serde_json::{json, Value};

const VIEW: u64 = 1 << 10;
const SEND: u64 = 1 << 11;
const REACT: u64 = 1 << 6;
const MANAGE: u64 = 1 << 13;
const MEMBER: u64 = 10;
const STAFF: u64 = 30;
const BRIM: u64 = 520;
/// The verification channel, one members see by an allow of their own, and a plain one.
const DOOR: u64 = 700;
const INFO: u64 = 701;
const PLAIN: u64 = 702;

/// A server where @everyone may write, the Moderators' role has only Manage Messages, and Brim's
/// own role has `brim`.
async fn server(t: &T, brim: u64) -> Id<GuildMarker> {
    let gid = t.g(0);
    let g = gid.get();
    let cfg = json!({"logging": {"fallback": "88"},
        "lockdown": {"main_roles": [MEMBER.to_string()]},
        "verification": {"enabled": true, "mode": "Captcha", "target": "Everyone",
            "roles": [MEMBER.to_string()], "channel": DOOR.to_string()}});
    t.server_config(0, t.owner(), cfg).await;
    let ow = |id: u64, allow: u64, deny: u64| json!({"id": id.to_string(), "type": 0, "allow": allow.to_string(), "deny": deny.to_string()});
    t.set(|m| {
        let mut l = Live::new(g, t.owner(), VIEW | SEND | REACT);
        let perms = |p: u64, at: u64| json!({"permissions": p.to_string(), "position": at});
        l.role(MEMBER, perms(VIEW | SEND, 1));
        l.role(STAFF, perms(MANAGE, 2));
        l.role(BRIM, perms(brim, 5));
        l.channel(
            DOOR,
            json!({"permission_overwrites": [ow(MEMBER, 0, VIEW)]}),
        );
        l.channel(
            INFO,
            json!({"permission_overwrites": [ow(MEMBER, VIEW, 0), ow(STAFF, REACT, 0)]}),
        );
        l.channel(PLAIN, json!({}));
        m.live.insert(g, l);
        m.members.insert((g, ME), vec![BRIM]);
    });
    t.exec("INSERT INTO permits (id, guild_id, name) VALUES ($1, $1, 'Moderators')")
        .await;
    t.exec("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $1, 30)")
        .await;
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((gid, Id::new(88)), (false, Instant::now()));
    gid
}

async fn end(t: &T) {
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

fn bits(v: &Value) -> u64 {
    v.as_str().unwrap().parse().unwrap()
}

/// (role, permissions) and (channel, role, allow, deny), sorted; an empty overwrite counts too.
type State = (Vec<(u64, u64)>, Vec<(u64, u64, u64, u64)>);

fn state(t: &T, gid: Id<GuildMarker>) -> State {
    let m = t.mock.lock().unwrap();
    let l = &m.live[&gid.get()];
    let roles = l
        .roles
        .iter()
        .map(|r| (bits(&r["id"]), bits(&r["permissions"])));
    let mut ows: Vec<_> = l
        .channels
        .iter()
        .filter(|c| c["name"] != "server-locked")
        .flat_map(|c| {
            let all = c["permission_overwrites"].as_array().unwrap();
            all.iter().map(|o| {
                (
                    bits(&c["id"]),
                    bits(&o["id"]),
                    bits(&o["allow"]),
                    bits(&o["deny"]),
                )
            })
        })
        .collect();
    ows.sort_unstable();
    (roles.collect(), ows)
}

/// What a member with `roles` may do in `channel`, as Discord counts it.
fn may(t: &T, gid: Id<GuildMarker>, roles: &[u64], channel: u64) -> u64 {
    let (all, ows) = state(t, gid);
    let has = |r: u64| r == gid.get() || roles.contains(&r);
    let base = all.iter().filter(|r| has(r.0)).fold(0, |a, r| a | r.1);
    let here = || ows.iter().filter(|o| o.0 == channel && has(o.1));
    let first = here().filter(|o| o.1 == gid.get());
    let base = first.fold(base, |b, o| b & !o.3 | o.2);
    let rest = || here().filter(|o| o.1 != gid.get());
    base & !rest().fold(0, |a, o| a | o.3) | rest().fold(0, |a, o| a | o.2)
}

/// Staff keep writing, members do not, a new member still sees the verification channel, and the
/// unlocks in any order leave the server exactly as it was.
#[tokio::test]
async fn locks_leave_staff_writing_and_the_server_as_it_was() {
    let Some(t) = T::new(100).await else { return };
    let gid = server(&t, 1 << 3).await;
    let before = state(&t, gid);
    let one = LockKind::Channel(PLAIN);
    let (server_lock, blind, all) = (LockKind::Server, LockKind::Blind, LockKind::All);
    for locks in [
        vec![server_lock.clone()],
        vec![blind.clone()],
        vec![all],
        vec![one.clone()],
        vec![LockKind::Role, server_lock.clone()],
        vec![server_lock.clone(), LockKind::Role],
        vec![one.clone(), server_lock.clone()],
        vec![server_lock, one.clone()],
        vec![one, blind],
    ] {
        for back in [false, true] {
            for k in &locks {
                assert!(lock(&t.app, gid, k.clone()).await.unwrap(), "{locks:?}");
            }
            let at = |roles: &[u64], ch| may(&t, gid, roles, ch) & (VIEW | SEND);
            for staff in [&[STAFF][..], &[STAFF, MEMBER]] {
                assert_eq!(at(staff, PLAIN), VIEW | SEND, "{locks:?} {staff:?}");
            }
            assert_eq!(at(&[MEMBER], PLAIN) & SEND, 0, "{locks:?}");
            assert_eq!(at(&[], DOOR) & VIEW, VIEW, "{locks:?}");
            if locks.contains(&LockKind::Blind) {
                assert_eq!(at(&[MEMBER], PLAIN) | at(&[MEMBER], INFO), 0);
                assert_eq!(at(&[STAFF, MEMBER], INFO), VIEW | SEND);
            }
            let mut order = locks.clone();
            if back {
                order.reverse();
            }
            for (i, k) in order.iter().enumerate() {
                unlock(&t.app, gid, Some(k)).await.unwrap();
                if i + 1 < order.len() {
                    let writes = at(&[STAFF, MEMBER], PLAIN) & SEND;
                    assert_eq!(writes, SEND, "{locks:?} after {k:?}");
                    if matches!(order[i + 1], LockKind::Channel(_) | LockKind::Server) {
                        assert_eq!(at(&[MEMBER], PLAIN) & SEND, 0, "{locks:?} after {k:?}");
                    }
                }
            }
            assert_eq!(state(&t, gid), before, "{locks:?} back {back}");
        }
    }
    assert_eq!(t.calls("POST /channels/88/messages"), 0, "nothing was left");
    end(&t).await;
}

/// A lock cut off after any call goes on at the next start, and its unlock is exact.
#[tokio::test]
async fn a_cut_lock_goes_on_and_is_undone_exactly() {
    let Some(t) = T::new(101).await else { return };
    let gid = server(&t, 1 << 3).await;
    let before = state(&t, gid);
    t.set(|m| m.delay_ms = 4);
    let writes = || t.calls("PATCH /") + t.calls("PUT /");
    for kind in [LockKind::Blind, LockKind::All, LockKind::Channel(PLAIN)] {
        lock(&t.app, gid, kind.clone()).await.unwrap();
        let whole = state(&t, gid);
        unlock(&t.app, gid, None).await.unwrap();
        for n in 1..=6 {
            let start = writes();
            let cut = async {
                while writes() < start + n {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            let done = tokio::select! {
                _ = lock(&t.app, gid, kind.clone()) => true,
                _ = cut => false,
            };
            // A call that was on its way when the bot stopped still arrives.
            tokio::time::sleep(Duration::from_millis(20)).await;
            if done {
                unlock(&t.app, gid, None).await.unwrap();
                break;
            }
            t.app.lock_ops.lock().unwrap().clear();
            forget_locks(gid.get());
            let snap = store::locks(&t.app.pool, gid.get()).await.unwrap();
            resume_one(&t.app, gid, &snap[0]).await.unwrap();
            assert_eq!(state(&t, gid), whole, "{kind:?} cut after {n}");
            unlock(&t.app, gid, None).await.unwrap();
            assert_eq!(state(&t, gid), before, "{kind:?} cut after {n}");
        }
    }
    end(&t).await;
}

/// Brim without Administrator that may write only through @everyone: the lock leaves that, says so,
/// and the unlock works.
#[tokio::test]
async fn a_lock_says_what_it_had_to_leave() {
    let Some(t) = T::new(102).await else { return };
    let gid = server(&t, VIEW | MANAGE | (1 << 28)).await;
    let before = state(&t, gid);
    let said = || t.calls("POST /channels/88/messages");
    let take = would_take(&t.app, gid, &LockKind::Server, &[])
        .await
        .unwrap();
    assert_eq!(take, [], "a panic category gets no more");
    for kind in [LockKind::Server, LockKind::Blind] {
        let was = said();
        lock(&t.app, gid, kind).await.unwrap();
        assert_eq!(said(), was + 1, "what is left");
        let (roles, _) = state(&t, gid);
        assert_eq!(roles[0].1 & (SEND | REACT), SEND | REACT);
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(state(&t, gid), before);
        assert!(active(&t.app, gid).await.unwrap().is_empty());
    }
    end(&t).await;
}

/// Discord refuses to give the roles back: the lock is kept and tried again, a few times.
#[tokio::test]
async fn a_refused_unlock_is_tried_again() {
    let Some(t) = T::new(103).await else { return };
    let gid = server(&t, 1 << 3).await;
    let before = state(&t, gid);
    let refuse = |on| t.set(|m| m.fail_role_edit = on);
    let left = || async {
        let locks = store::locks(&t.app.pool, gid.get()).await.unwrap();
        locks.len()
    };
    lock(&t.app, gid, LockKind::Server).await.unwrap();
    refuse(true);
    assert_eq!(unlock(&t.app, gid, None).await.unwrap(), 1);
    assert_eq!(left().await, 1, "the saved permissions are gone");
    let jobs = t.take("unlock").await;
    assert!(jobs.len() == 1 && jobs[0].2 > 200, "{jobs:?}");
    refuse(false);
    let which: LockKind = serde_json::from_value(jobs[0].1["lock"].clone()).unwrap();
    unlock(&t.app, gid, Some(&which)).await.unwrap();
    assert_eq!((state(&t, gid), left().await), (before, 0));
    assert!(t.take("unlock").await.is_empty());
    // It never ends: given up after four.
    lock(&t.app, gid, LockKind::Server).await.unwrap();
    refuse(true);
    for n in 1..=4 {
        assert_eq!(left().await, 1, "try {n}");
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(t.take("unlock").await.len(), usize::from(n < 4), "try {n}");
    }
    assert_eq!(left().await, 0);
    end(&t).await;
}

/// Staff whose role has only Manage Messages, and staff whose role has writing of its own.
const OWN: u64 = 32;
/// Members see INFO by an allow, may only read RULES and do not see HIDDEN; STAFF_ROOM is for one
/// staff role; ALL is open to @everyone by an allow.
const RULES: u64 = 703;
const HIDDEN: u64 = 704;
const STAFF_ROOM: u64 = 705;
const ALL: u64 = 706;
const THREADS: u64 = 1 << 38;
/// The category of the verification channel, which has its overwrites: made before or after it.
const CATS: [u64; 2] = [690, 790];

/// A server of the table: whether there is a main role, what @everyone may do server-wide, and
/// whether Brim is Administrator. After the setup: (true, 0, _).
async fn table(t: &T, i: u64, main: bool, everyone: u64, admin: bool) -> Id<GuildMarker> {
    let gid = t.g(i);
    let g = gid.get();
    let mains = match main {
        true => json!([MEMBER.to_string()]),
        false => json!([]),
    };
    let cfg = json!({"logging": {"fallback": "88"}, "lockdown": {"main_roles": mains},
        "panic": {"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true},
        "verification": {"enabled": main, "mode": "Captcha", "target": "Everyone",
            "roles": [MEMBER.to_string()], "channel": DOOR.to_string()}});
    t.server_config(i, t.owner(), cfg).await;
    for q in [
        "INSERT INTO permits (id, guild_id, name) VALUES ($1, $1, 'Moderators')",
        "INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $1, 30), ($1, $1, 32)",
    ] {
        sqlx::query(q)
            .bind(g as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    let ow = |id: u64, allow: u64, deny: u64| json!({"id": id.to_string(), "type": 0, "allow": allow.to_string(), "deny": deny.to_string()});
    // Without a main role the channels name only @everyone.
    let who = if main { MEMBER } else { g };
    t.set(|m| {
        let mut l = Live::new(g, t.owner(), everyone);
        let perms = |p: u64, at: u64| json!({"permissions": p.to_string(), "position": at});
        if main {
            l.role(MEMBER, perms(VIEW | SEND | THREADS, 1));
        }
        l.role(STAFF, perms(MANAGE, 2));
        l.role(OWN, perms(MANAGE | VIEW | SEND, 3));
        // Not Send in Threads, which the lock takes from members.
        let brim = match admin {
            true => 1 << 3,
            false => VIEW | SEND | MANAGE | (1 << 4) | (1 << 28),
        };
        l.role(BRIM, perms(brim, 5));
        let mut add = |id: u64, ows: Value| {
            l.channel(id, json!({"permission_overwrites": ows}));
        };
        add(PLAIN, json!([]));
        add(RULES, json!([ow(who, 0, SEND)]));
        add(HIDDEN, json!([ow(who, 0, VIEW)]));
        add(
            STAFF_ROOM,
            json!([ow(g, 0, VIEW), ow(OWN, VIEW, 0), ow(BRIM, VIEW, 0)]),
        );
        if main {
            add(DOOR, json!([ow(g, VIEW, 0), ow(MEMBER, 0, VIEW)]));
            add(
                CATS[usize::from(admin)],
                json!([ow(g, VIEW, 0), ow(MEMBER, 0, VIEW)]),
            );
            add(
                INFO,
                json!([ow(g, 0, VIEW), ow(MEMBER, VIEW, 0), ow(BRIM, VIEW, 0)]),
            );
        }
        add(ALL, json!([ow(g, VIEW, 0)]));
        for c in &mut l.channels {
            if CATS.contains(&bits(&c["id"])) {
                c["type"] = json!(4);
            } else if main && bits(&c["id"]) == DOOR {
                c["parent_id"] = json!(CATS[usize::from(admin)].to_string());
            }
        }
        // The channel ids are the same in every server of the table.
        m.live.clear();
        m.live.insert(g, l);
        m.members.insert((g, ME), vec![BRIM]);
    });
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((gid, Id::new(88)), (false, Instant::now()));
    gid
}

fn channels(t: &T, gid: Id<GuildMarker>) -> Vec<u64> {
    let m = t.mock.lock().unwrap();
    let all = m.live[&gid.get()].channels.iter();
    // A category itself shows nothing.
    all.filter(|c| c["name"] != "server-locked" && c["type"] != 4)
        .map(|c| bits(&c["id"]))
        .collect()
}

/// What one of these members can really do in every channel: see it, and write where they see it.
fn does(t: &T, gid: Id<GuildMarker>, roles: &[u64]) -> Vec<(u64, u64)> {
    let of = |c| match may(t, gid, roles, c) & (VIEW | SEND) {
        SEND => 0,
        x => x,
    };
    channels(t, gid).into_iter().map(|c| (c, of(c))).collect()
}

type Did = Vec<Vec<(u64, u64)>>;

/// The people of the table: a new member, a member, then staff with and without the main role.
const PEOPLE: [&[u64]; 6] = [
    &[],
    &[MEMBER],
    &[STAFF],
    &[OWN],
    &[STAFF, MEMBER],
    &[OWN, MEMBER],
];

fn all_do(t: &T, gid: Id<GuildMarker>) -> Did {
    PEOPLE.iter().map(|p| does(t, gid, p)).collect()
}

/// During `lock`: only staff write, they go on with what they had, and nobody sees a channel that
/// they (or for staff, members) did not see.
fn holds(main: bool, lock: &LockKind, was: &Did, now: &Did, what: &str) {
    let (channels, ..) = lock.covers();
    let locked = |c: u64| channels || *lock == LockKind::Channel(c);
    for (p, roles) in PEOPLE.iter().enumerate() {
        for (&(c, had), &(_, has)) in was[p].iter().zip(&now[p]) {
            let at = format!("{what}: {roles:?} in {c}: {had} then {has}");
            let staff = p > 1;
            let members_saw = was[1].iter().any(|m| m.0 == c && m.1 & VIEW != 0);
            if has & VIEW != 0 {
                assert!(had & VIEW != 0 || (staff && members_saw), "opened, {at}");
            }
            if !staff {
                assert!(!locked(c) || has & SEND == 0, "writes, {at}");
                let door = main && c == DOOR;
                if *lock == LockKind::Blind && !door {
                    assert_eq!(has, 0, "sees, {at}");
                }
                assert!(!door || has & VIEW == had & VIEW, "door, {at}");
            } else if p > 3 || !main {
                assert_eq!(has, had, "staff, {at}");
            } else if *lock != LockKind::Channel(RULES) {
                // Staff count as wearers of the main role: one who does not wear it loses what the
                // main role is denied in the locked channel.
                assert_eq!(has & had, had, "staff alone, {at}");
            }
        }
    }
}

/// What anti-nuke puts back when someone changes a locked role or overwrite is what the lock wrote.
async fn held_as_written(t: &T, gid: Id<GuildMarker>, what: &str) {
    use brim_automod::lockdown::{held_overwrite, held_role};
    let locks = store::locks(&t.app.pool, gid.get()).await.unwrap();
    let (roles, ows) = state(t, gid);
    for s in &locks {
        for (role, _) in &s.role_perms {
            let now = roles.iter().find(|r| r.0 == *role).unwrap().1;
            assert_eq!(held_role(&locks, *role), Some(now), "{what}: role {role}");
        }
        for &(c, role, _) in &s.denied {
            let now = ows.iter().find(|o| (o.0, o.1) == (c, role)).unwrap();
            let held = held_overwrite(&locks, c, role);
            assert_eq!(held, Some((now.2, now.3)), "{what}: {role} in {c}");
        }
    }
}

/// Every lock on every kind of server: see [`holds`], and after the unlock all is as before.
#[tokio::test]
async fn every_lock_holds_on_every_kind_of_server() {
    let Some(t) = T::new(923).await else { return };
    let servers = [
        (true, 0),
        (true, VIEW),
        (true, VIEW | SEND | THREADS),
        (false, VIEW | SEND | THREADS),
        (false, VIEW),
    ];
    for (i, (main, everyone)) in servers.into_iter().enumerate() {
        for admin in [true, false] {
            let at = 2 * i as u64 + u64::from(admin);
            let gid = table(&t, at, main, everyone, admin).await;
            let (before, was) = (state(&t, gid), all_do(&t, gid));
            let combined = LockKind::Mixed {
                channels: true,
                roles: true,
                joins: false,
            };
            for kind in [
                LockKind::Server,
                LockKind::Blind,
                LockKind::Role,
                LockKind::All,
                combined,
                LockKind::Join(JoinLock::Ban),
                LockKind::Channel(PLAIN),
                LockKind::Channel(RULES),
                LockKind::Channel(ALL),
            ] {
                let what = format!("main {main} everyone {everyone} admin {admin} {kind:?}");
                assert!(lock(&t.app, gid, kind.clone()).await.unwrap(), "{what}");
                holds(main, &kind, &was, &all_do(&t, gid), &what);
                held_as_written(&t, gid, &what).await;
                assert!(!lock(&t.app, gid, kind.clone()).await.unwrap(), "{what}");
                unlock(&t.app, gid, Some(&kind)).await.unwrap();
                assert_eq!(state(&t, gid), before, "{what}");
                assert!(active(&t.app, gid).await.unwrap().is_empty(), "{what}");
            }
        }
    }
    end(&t).await;
}

/// The setup's server: a lock is one call for each staff role that lacks writing and one for the
/// members' role.
#[tokio::test]
async fn a_lock_after_the_setup_takes_few_calls() {
    let Some(t) = T::new(105).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        l.channels
            .retain(|c| bits(&c["id"]) != HIDDEN && !CATS.contains(&bits(&c["id"])));
    });
    let writes = || t.calls("PATCH /") + t.calls("PUT /") + t.calls("DELETE /");
    let start = writes();
    lock(&t.app, gid, LockKind::Server).await.unwrap();
    assert_eq!(writes() - start, 3);
    unlock(&t.app, gid, None).await.unwrap();
    // Hidden: the two staff roles and the member role, then in the two channels with an allow of
    // their own one deny and one allow for each staff role.
    let start = writes();
    lock(&t.app, gid, LockKind::Blind).await.unwrap();
    assert_eq!(writes() - start, 3 + 2 * 3);
    end(&t).await;
}

/// A bot stopped after any call of a lock or an unlock, on a server where Brim is no Administrator.
#[tokio::test]
async fn a_cut_lock_or_unlock_is_exact_without_administrator() {
    let Some(t) = T::new(924).await else { return };
    let gid = table(&t, 0, true, 0, false).await;
    let (before, was) = (state(&t, gid), all_do(&t, gid));
    t.set(|m| m.delay_ms = 4);
    let writes = || t.calls("PATCH /") + t.calls("PUT /") + t.calls("DELETE /");
    for kind in [LockKind::Blind, LockKind::Channel(ALL)] {
        for cut_unlock in [false, true] {
            for n in 1..=30 {
                if cut_unlock {
                    lock(&t.app, gid, kind.clone()).await.unwrap();
                }
                let start = writes();
                let cut = async {
                    while writes() < start + n {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                };
                let run = async {
                    match cut_unlock {
                        true => unlock(&t.app, gid, None).await.map(drop),
                        false => lock(&t.app, gid, kind.clone()).await.map(drop),
                    }
                };
                let done = tokio::select! { _ = run => true, _ = cut => false };
                tokio::time::sleep(Duration::from_millis(20)).await;
                t.app.lock_ops.lock().unwrap().clear();
                let what = format!("{kind:?} unlock {cut_unlock} cut after {n}");
                // As `store::interrupted` at the next start, for this server only.
                t.exec("UPDATE lock_snapshots SET state = 'locked' WHERE guild_id = $1 AND state = 'unlocking'")
                    .await;
                forget_locks(gid.get());
                if !cut_unlock {
                    for snap in store::locking(&t.app.pool, gid.get()).await.unwrap() {
                        resume_one(&t.app, gid, &snap).await.unwrap();
                    }
                    holds(true, &kind, &was, &all_do(&t, gid), &what);
                }
                unlock(&t.app, gid, None).await.unwrap();
                assert_eq!(state(&t, gid), before, "{what}");
                if done {
                    break;
                }
            }
        }
    }
    end(&t).await;
}

/// An unlock lost the database halfway and Brim did not restart: it goes on at the next look, but
/// not while it still runs, so nothing waits for its end for ever. A lock or unlock in between takes it over, one of
/// another part leaves it to its job, and what staff changed meanwhile stays as they left it.
#[tokio::test]
async fn an_unlock_that_stopped_halfway_goes_on() {
    let Some(t) = T::new(898).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let stop = async |kind: LockKind| {
        lock(&t.app, gid, kind).await.unwrap();
        let all = store::locks(&t.app.pool, gid.get()).await.unwrap();
        assert!(store::take_lock(&t.app.pool, gid.get(), &all[0])
            .await
            .unwrap());
        forget_locks(gid.get());
    };
    // The job that waits for each part that is left, as the worker runs it.
    let jobs = async || {
        for (_, p, _) in t.take("unlock").await {
            assert_eq!(p["left"], true, "{p}");
            let k: LockKind = serde_json::from_value(p["lock"].clone()).unwrap();
            unlock_left(&t.app, gid, Some(&k)).await.unwrap();
        }
    };
    for again in [None, Some(LockKind::Server), Some(LockKind::Blind)] {
        stop(LockKind::Blind).await;
        if let Some(kind) = again {
            assert!(lock(&t.app, gid, kind).await.unwrap());
        }
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(state(&t, gid), before);
        jobs().await;
        assert_eq!(state(&t, gid), before);
    }
    // An unlock of another part does not lift it, and its job does.
    stop(LockKind::Role).await;
    let other = LockKind::Channel(PLAIN);
    unlock(&t.app, gid, Some(&other)).await.unwrap();
    jobs().await;
    assert_eq!(state(&t, gid), before);
    // Staff closed a channel for good in that time.
    let plain = |c: &Value| bits(&c["id"]) == PLAIN;
    let set = |ows: &Value| {
        t.set(|m| {
            let l = &mut m.live.get_mut(&gid.get()).unwrap().channels;
            l.iter_mut().find(|c| plain(c)).unwrap()["permission_overwrites"] = ows.clone();
        })
    };
    let shut = json!([{"id": MEMBER.to_string(), "type": 0, "allow": "0", "deny": (VIEW | SEND).to_string()}]);
    for by_tick in [true, false] {
        stop(LockKind::Blind).await;
        set(&shut);
        if by_tick {
            let hidden = state(&t, gid);
            let runs = exclusive(&t.app, gid).await;
            resume_stopped_in(&t.app, gid).await.unwrap();
            jobs().await;
            assert_eq!(state(&t, gid), hidden, "it still runs");
            drop(runs);
            resume_stopped_in(&t.app, gid).await.unwrap();
        } else {
            unlock(&t.app, gid, None).await.unwrap();
        }
        jobs().await;
        let now = {
            let m = t.mock.lock().unwrap();
            let l = &m.live[&gid.get()].channels;
            l.iter().find(|c| plain(c)).unwrap()["permission_overwrites"].clone()
        };
        assert_eq!(now, shut);
        set(&json!([]));
        assert_eq!(state(&t, gid), before);
        let rows = store::locks(&t.app.pool, gid.get()).await.unwrap();
        assert!(rows.is_empty(), "{rows:?}");
        let going = store::unlocking(&t.app.pool, gid.get()).await.unwrap();
        assert!(going.is_empty(), "{going:?}");
    }
    end(&t).await;
}

/// Discord refuses one call of a lock, or does not answer it: the other steps still run, the
/// refused role or channel is named, and the next try finishes the rest.
#[tokio::test]
async fn one_failed_call_leaves_no_half_lock() {
    let Some(t) = T::new(933).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let (before, was) = (state(&t, gid), all_do(&t, gid));
    let said = || t.calls("POST /channels/88/messages");
    let combined = LockKind::Mixed {
        channels: true,
        roles: true,
        joins: false,
    };
    for kind in [combined, LockKind::Blind, LockKind::Channel(ALL)] {
        for n in 0..30 {
            let fail = |count, status| t.set(|m| m.fail_writes = Some((n, count, status)));
            let left = || t.mock.lock().unwrap().fail_writes.is_some_and(|f| f.1 > 0);
            let what = format!("{kind:?}, call {n}");
            // Refused: the lock is on without it, and says so.
            fail(1, 403);
            let logs = said();
            assert!(lock(&t.app, gid, kind.clone()).await.unwrap(), "{what}");
            if left() {
                t.set(|m| m.fail_writes = None);
                unlock(&t.app, gid, None).await.unwrap();
                break;
            }
            assert!(said() > logs, "{what}: nothing said");
            unlock(&t.app, gid, None).await.unwrap();
            assert_eq!(state(&t, gid), before, "{what}");
            // No answer, also not at the second try: the lock is tried again by its job.
            fail(100, 500);
            assert!(lock(&t.app, gid, kind.clone()).await.is_err(), "{what}");
            t.set(|m| m.fail_writes = None);
            // By the retry of the caller's job, or by the job that every cut lock leaves.
            if n % 2 == 0 {
                assert!(lock(&t.app, gid, kind.clone()).await.unwrap(), "{what}");
            } else {
                let jobs = t.take("lock").await;
                let job = json!({ "finish": kind });
                assert!(jobs.iter().any(|j| j.1 == job), "{what}: {jobs:?}");
                assert!(finish(&t.app, gid).await.unwrap(), "{what}");
            }
            assert!(!finish(&t.app, gid).await.unwrap(), "{what}");
            holds(true, &kind, &was, &all_do(&t, gid), &what);
            assert!(!lock(&t.app, gid, kind.clone()).await.unwrap(), "{what}");
            // The unlock: what is refused once comes back at the next try.
            fail(1, 403);
            unlock(&t.app, gid, None).await.unwrap();
            t.set(|m| m.fail_writes = None);
            for (_, job, _) in t.take("unlock").await {
                let k: LockKind = serde_json::from_value(job["lock"].clone()).unwrap();
                assert_eq!(job["left"], true);
                assert_eq!(unlock_left(&t.app, gid, Some(&k)).await.unwrap(), 1);
            }
            assert_eq!(state(&t, gid), before, "{what} at the unlock");
        }
    }
    end(&t).await;
}

/// What is left of a refused unlock removes nobody and holds up no new lock. The new lock keeps
/// what the old one saved, and the later try of the old one does not open the new one.
#[tokio::test]
async fn a_new_lock_after_a_refused_unlock_is_whole() {
    let Some(t) = T::new(934).await else { return };
    let gid = table(&t, 0, true, VIEW | SEND | THREADS, true).await;
    let (before, was) = (state(&t, gid), all_do(&t, gid));
    let refuse = |on| t.set(|m| m.fail_role_edit = on);
    for (old, new) in [
        (LockKind::All, LockKind::All),
        (LockKind::All, LockKind::Server),
        (LockKind::All, LockKind::Blind),
        (LockKind::Blind, LockKind::Blind),
        (LockKind::Blind, LockKind::Channel(ALL)),
        (LockKind::Server, LockKind::All),
    ] {
        let what = format!("{old:?} then {new:?}");
        lock(&t.app, gid, old.clone()).await.unwrap();
        refuse(true);
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(join_lock(&t.app, gid, None).await.unwrap(), None, "{what}");
        refuse(false);
        assert!(lock(&t.app, gid, new.clone()).await.unwrap(), "{what}");
        let jobs = t.take("unlock").await;
        assert_eq!(jobs.len(), 1, "{what}");
        unlock_left(&t.app, gid, Some(&old)).await.unwrap();
        holds(true, &new, &was, &all_do(&t, gid), &what);
        assert_eq!(join_lock(&t.app, gid, None).await.unwrap(), new.covers().2);
        unlock(&t.app, gid, Some(&new)).await.unwrap();
        assert_eq!(state(&t, gid), before, "{what}");
        assert!(active(&t.app, gid).await.unwrap().is_empty(), "{what}");
    }
    end(&t).await;
}

/// A job as a worker claims it, at its `tries`-th try; whether its row is still there after it.
async fn work(t: &T, gid: Id<GuildMarker>, kind: &str, payload: Value, tries: i32) -> Option<i32> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at, locked_until, attempts)
         VALUES ($1, $2, $3, now(), now() + interval '1 minute', $4) RETURNING id",
    )
    .bind(gid.get() as i64)
    .bind(kind)
    .bind(&payload)
    .bind(tries)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    let job = brim_core::jobs::Job {
        id,
        guild_id: gid.get() as i64,
        kind: kind.into(),
        payload,
        attempts: tries,
    };
    crate::scheduler::run_claimed(&t.app, vec![job]).await;
    let left: Option<i32> =
        sqlx::query_scalar("DELETE FROM scheduled_jobs WHERE id = $1 RETURNING attempts")
            .bind(id)
            .fetch_optional(&t.app.pool)
            .await
            .unwrap();
    left
}

fn no_answer(t: &T, on: bool) {
    t.set(|m| m.fail_writes = on.then_some((0, 10_000, 502)));
}

/// A lock whose job failed halfway is finished by its own `finish` job. The job that asked for it
/// is done: staff may unlock in between, and nothing locks again.
#[tokio::test]
async fn a_lock_job_that_failed_halfway_never_locks_again() {
    let Some(t) = T::new(331).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let until = (now_secs() + 600) * 1000;
    let raid = json!({"lock": LockKind::Server, "until_ms": until, "code": "x"});
    for (kind, payload) in [
        ("lock", json!({"kind": "server", "by": t.owner()})),
        (crate::joingate::RAID_LOCK, raid),
    ] {
        no_answer(&t, true);
        assert_eq!(
            work(&t, gid, kind, payload.clone(), 1).await,
            None,
            "{kind}"
        );
        // A second press meets the lock that is cut off.
        assert_eq!(work(&t, gid, kind, payload, 1).await, None, "{kind} again");
        no_answer(&t, false);
        let jobs = t.take("lock").await;
        assert!(!jobs.is_empty(), "{kind}: nobody finishes it");
        for (_, job, _) in jobs {
            assert_eq!(work(&t, gid, "lock", job, 1).await, None);
        }
        assert_eq!(holding(&t.app, gid).await.unwrap(), [LockKind::Server]);
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(state(&t, gid), before);
        assert!(t.take("lock").await.is_empty());
    }
    end(&t).await;
}

/// A lock counts once, when it is saved, also when Discord cuts it off. Its unlock counts once,
/// also when a part of it is tried again.
#[tokio::test]
async fn a_lock_and_its_unlock_count_once() {
    let Some(t) = T::new(711).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let counted = async || {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let sql = "SELECT kind || ' ' || feature || ' ' || n FROM stat_daily
            WHERE guild_id = $1 AND kind IN ('lockdown', 'unlock') ORDER BY 1";
        let q = sqlx::query_scalar::<_, String>(sql).bind(gid.get() as i64);
        q.fetch_all(&t.app.pool).await.unwrap()
    };
    no_answer(&t, true);
    lock_for(&t.app, gid, LockKind::Server, None)
        .await
        .unwrap_err();
    no_answer(&t, false);
    // The second press only finishes it.
    lock_for(&t.app, gid, LockKind::Server, None).await.unwrap();
    assert_eq!(counted().await, ["lockdown staff 1"]);
    t.set(|m| m.fail_role_edit = true);
    unlock_by_staff(&t.app, gid, None).await.unwrap();
    t.set(|m| m.fail_role_edit = false);
    let jobs = t.take("unlock").await;
    assert_eq!(work(&t, gid, "unlock", jobs[0].1.clone(), 1).await, None);
    assert_eq!(counted().await, ["lockdown staff 1", "unlock staff 1"]);
    t.exec("DELETE FROM stat_daily WHERE guild_id = $1").await;
    end(&t).await;
}

/// Discord is down at the end of a lock: no try counts, and nothing that must be put back is
/// given up. When Discord answers again, everything is as before.
#[tokio::test]
async fn an_outage_never_ends_an_unlock() {
    let Some(t) = T::new(332).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let g = gid.get();
    let down = |on: bool| t.set(|m| m.fail_at = on.then(|| format!("GET /guilds/{g}")));
    let timer = json!({"lock": LockKind::Server});
    let panic = json!({"unlock": true, "locked": false, "locked_server": true, "exempt": []});
    for (kind, job) in [("unlock", timer), ("panic_end", panic)] {
        lock(&t.app, gid, LockKind::Server).await.unwrap();
        down(true);
        assert_eq!(work(&t, gid, kind, job.clone(), 5).await, Some(4), "{kind}");
        down(false);
        assert_eq!(work(&t, gid, kind, job, 5).await, None, "{kind}");
        assert_eq!(state(&t, gid), before, "{kind}");
    }
    // The category that panic mode opened for members stays in the job until it is closed again.
    let ow = PermissionOverwrite {
        id: Id::new(MEMBER),
        kind: PermissionOverwriteType::Role,
        allow: Some(Permissions::SEND_MESSAGES),
        deny: None,
    };
    let http = &t.app.http;
    let hidden = http.update_channel_permission(Id::new(PLAIN), &ow);
    hidden.await.unwrap();
    let exempt = json!([{"channel": PLAIN, "role": MEMBER, "had": false}]);
    let panic = json!({"unlock": false, "locked": false, "exempt": exempt});
    t.set(|m| m.fail_at = Some(format!("DELETE /channels/{PLAIN}/permissions")));
    let left = work(&t, gid, "panic_end", panic.clone(), 5).await;
    assert_eq!(left, Some(4));
    down(false);
    assert_eq!(work(&t, gid, "panic_end", panic, 5).await, None);
    assert_eq!(state(&t, gid), before);
    // The lock that Discord cut off.
    no_answer(&t, true);
    lock(&t.app, gid, LockKind::Server).await.unwrap_err();
    let own_job = json!({"finish": LockKind::Server});
    assert_eq!(work(&t, gid, "lock", own_job, 5).await, Some(4));
    // The role list answers and the changes do not.
    no_answer(&t, false);
    assert!(finish(&t.app, gid).await.unwrap());
    no_answer(&t, true);
    for n in 0..8 {
        unlock(&t.app, gid, None).await.unwrap();
        let locks = store::locks(&t.app.pool, g).await.unwrap();
        assert!(locks.len() == 1 && locks[0].is_left(), "try {n}");
        assert_eq!(t.take("unlock").await.len(), 1, "try {n}");
    }
    no_answer(&t, false);
    unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(state(&t, gid), before);
    assert!(active(&t.app, gid).await.unwrap().is_empty());
    end(&t).await;
}

/// A raid lock that Discord did not answer is not made after staff unlocked the server.
#[tokio::test]
async fn a_raid_lock_ends_with_the_unlock_of_staff() {
    use crate::joingate::{raid_lock, RAID_LOCK};
    let Some(t) = T::new(18).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let until = (now_secs() + 600) * 1000;
    let raid = json!({"lock": LockKind::Server, "until_ms": until, "code": "x"});
    for (which, ends) in [
        (LockKind::Join(JoinLock::Kick), false),
        (LockKind::Server, true),
    ] {
        t.set(|m| m.fail_at = Some(format!("GET /guilds/{gid}/roles")));
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, $2, $3, now()) RETURNING id",
        )
        .bind(gid.get() as i64)
        .bind(RAID_LOCK)
        .bind(&raid)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let job = brim_core::jobs::Job {
            id,
            guild_id: gid.get() as i64,
            kind: RAID_LOCK.into(),
            payload: raid.clone(),
            attempts: 1,
        };
        raid_lock(&t.app, gid, &job).await.unwrap_err();
        t.set(|m| m.fail_at = None);
        unlock(&t.app, gid, None).await.unwrap();
        unlock_by_staff(&t.app, gid, Some(&which)).await.unwrap();
        // The worker had taken the job already.
        raid_lock(&t.app, gid, &job).await.unwrap();
        assert_eq!(t.take(RAID_LOCK).await.is_empty(), ends);
        assert_eq!(state(&t, gid) == before, ends);
        unlock(&t.app, gid, None).await.unwrap();
        t.take("unlock").await;
    }
    end(&t).await;
}

/// The time a caller asks for goes only on the lock that this caller made.
#[tokio::test]
async fn a_raid_gives_no_end_to_the_lock_of_staff() {
    let Some(t) = T::new(333).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    no_answer(&t, true);
    lock(&t.app, gid, LockKind::Server).await.unwrap_err();
    no_answer(&t, false);
    let end_job = json!({"code": "x"});
    brim_core::jobs::enqueue(
        &t.app.pool,
        gid.get() as i64,
        "raid_end",
        end_job,
        now_secs() + 600,
    )
    .await
    .unwrap();
    let until = (now_secs() + 600) * 1000;
    let raid = json!({"lock": LockKind::Server, "until_ms": until, "code": "x"});
    let ends = work(&t, gid, crate::joingate::RAID_LOCK, raid, 1).await;
    assert_eq!(ends, None);
    assert_eq!(holding(&t.app, gid).await.unwrap(), [LockKind::Server]);
    assert!(t.take("unlock").await.is_empty(), "staff set no end");
    assert!(t.take("raid_end").await[0].1["lock"].is_null());
    unlock(&t.app, gid, None).await.unwrap();
    // Its own lock has its end, also when Discord cut it off.
    no_answer(&t, true);
    lock_for(&t.app, gid, LockKind::Server, Some(600))
        .await
        .unwrap_err();
    assert_eq!(t.take("unlock").await.len(), 1);
    no_answer(&t, false);
    end(&t).await;
}

/// The invite pause and #server-locked stay with the rest of an unlock until they are put back.
#[tokio::test]
async fn an_unlock_tries_the_invites_and_the_notice_again() {
    let Some(t) = T::new(334).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let g = gid.get();
    let paused = || {
        let m = t.mock.lock().unwrap();
        !m.live[&g].guild["incidents_data"]["invites_disabled_until"].is_null()
    };
    let notice = || {
        let m = t.mock.lock().unwrap();
        let mut all = m.live[&g].channels.iter();
        all.find(|c| c["name"] == "server-locked")
            .map(|c| bits(&c["id"]))
    };
    let kick = LockKind::Join(JoinLock::Kick);
    for new_lock in [false, true] {
        lock(&t.app, gid, kick.clone()).await.unwrap();
        lock(&t.app, gid, LockKind::Blind).await.unwrap();
        assert!(paused());
        let (pause, delete) = (
            format!("PUT /guilds/{g}/incident-actions"),
            format!("DELETE /channels/{}", notice().unwrap()),
        );
        for (one, path) in [(&kick, pause), (&LockKind::Blind, delete)] {
            t.set(|m| m.fail_at = Some(path));
            unlock(&t.app, gid, Some(one)).await.unwrap();
        }
        t.set(|m| m.fail_at = None);
        assert!(paused() && notice().is_some());
        assert!(holding(&t.app, gid).await.unwrap().is_empty());
        if new_lock {
            // A new lock takes both over, and its unlock puts back what was there before the first.
            lock(&t.app, gid, kick.clone()).await.unwrap();
            lock(&t.app, gid, LockKind::Blind).await.unwrap();
            unlock(&t.app, gid, None).await.unwrap();
        } else {
            unlock_left(&t.app, gid, Some(&kick)).await.unwrap();
            unlock_left(&t.app, gid, Some(&LockKind::Blind))
                .await
                .unwrap();
        }
        t.take("unlock").await;
        assert_eq!((paused(), notice()), (false, None), "new lock {new_lock}");
        assert!(active(&t.app, gid).await.unwrap().is_empty());
    }
    end(&t).await;
}

/// The set-back of a changed lock and an unlock never run at the same time.
#[tokio::test]
async fn a_set_back_never_closes_what_an_unlock_opened() {
    let Some(t) = T::new(335).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let one = LockKind::Channel(ALL);
    lock(&t.app, gid, one.clone()).await.unwrap();
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let entry: twilight_model::guild::audit_log::AuditLogEntry = serde_json::from_value(json!({
        "action_type": 14, "changes": [{"key": "deny", "old_value": "2048", "new_value": "0"}],
        "id": "1", "user_id": "61", "target_id": ALL.to_string(), "guild_id": gid.to_string(),
        "options": {"id": MEMBER.to_string(), "type": "0"}
    }))
    .unwrap();
    let guard = |e| {
        let (app, cfg) = (t.app.clone(), cfg.clone());
        tokio::spawn(async move {
            crate::antinuke::guard_lock(&app, &cfg, &e, Id::new(61), false).await
        })
    };
    // Its call is on the way when the unlock comes.
    t.set(|m| m.slow = vec![(format!("permissions/{MEMBER}"), 400)]);
    let late = guard(entry.clone());
    tokio::time::sleep(Duration::from_millis(150)).await;
    t.set(|m| m.slow.clear());
    unlock(&t.app, gid, None).await.unwrap();
    late.await.unwrap().unwrap();
    assert_eq!(state(&t, gid), before);
    // While the lock is on, the change is set back.
    lock(&t.app, gid, one).await.unwrap();
    let whole = state(&t, gid);
    t.app
        .http
        .delete_channel_permission(Id::new(ALL))
        .role(Id::new(MEMBER))
        .await
        .unwrap();
    guard(entry).await.unwrap().unwrap();
    assert_eq!(state(&t, gid), whole);
    end(&t).await;
}

/// Channels made while a blind lock is cut off leave it cut off, so the rest is still hidden later.
#[tokio::test]
async fn new_channels_do_not_finish_a_cut_lock() {
    let Some(t) = T::new(336).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let (before, was) = (state(&t, gid), all_do(&t, gid));
    let open = json!([{"id": gid.to_string(), "type": 0, "allow": VIEW.to_string(), "deny": "0"}]);
    let make = || {
        t.set(|m| {
            let l = m.live.get_mut(&gid.get()).unwrap();
            l.channel(800, json!({"permission_overwrites": open}));
        })
    };
    let gone = || {
        t.set(|m| {
            let l = m.live.get_mut(&gid.get()).unwrap();
            l.channels.retain(|c| c["id"] != "800");
        })
    };
    for cut_first in [true, false] {
        no_answer(&t, cut_first);
        assert_eq!(lock(&t.app, gid, LockKind::Blind).await.is_err(), cut_first);
        no_answer(&t, !cut_first);
        make();
        let made = lock_new_channels(&t.app, gid, &[800]).await;
        assert_eq!(made.is_err(), !cut_first, "{made:?}");
        no_answer(&t, false);
        assert!(!t.take("lock").await.is_empty(), "nobody finishes it");
        assert!(finish(&t.app, gid).await.unwrap(), "it counts as done");
        assert_eq!(may(&t, gid, &[MEMBER], 800) & VIEW, 0);
        gone();
        holds(true, &LockKind::Blind, &was, &all_do(&t, gid), "blind");
        unlock(&t.app, gid, None).await.unwrap();
        assert_eq!(state(&t, gid), before);
    }
    end(&t).await;
}

/// A locked channel that was deleted: its lock can be lifted, and ends by itself.
#[tokio::test]
async fn a_deleted_channel_takes_its_lock_with_it() {
    let Some(t) = T::new(337).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let one = LockKind::Channel(PLAIN);
    lock(&t.app, gid, one.clone()).await.unwrap();
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        l.channels.retain(|c| bits(&c["id"]) != PLAIN);
        m.gone_channels.push(PLAIN);
    });
    assert_eq!(unlock(&t.app, gid, Some(&one)).await.unwrap(), 1);
    assert!(active(&t.app, gid).await.unwrap().is_empty());
    // By itself: some minutes later, so a restore that makes the channel again finds the lock.
    let lock_of = |c: u64| {
        t.set(|m| m.gone_channels.clear());
        let app = t.app.clone();
        async move { lock(&app, gid, LockKind::Channel(c)).await.unwrap() }
    };
    for (channel, there) in [(ALL, true), (RULES, false)] {
        assert!(lock_of(channel).await);
        channel_deleted(&t.app, gid, channel).await.unwrap();
        channel_deleted(&t.app, gid, INFO).await.unwrap();
        let jobs = t.take("unlock").await;
        assert!(jobs.len() == 1 && jobs[0].2 > 200, "{jobs:?}");
        if !there {
            t.set(|m| {
                let l = m.live.get_mut(&gid.get()).unwrap();
                l.channels.retain(|c| bits(&c["id"]) != channel);
                m.gone_channels.push(channel);
            });
        }
        let left = work(&t, gid, "unlock", jobs[0].1.clone(), 1).await;
        assert_eq!(left, None);
        let on = active(&t.app, gid).await.unwrap();
        assert_eq!(on.contains(&LockKind::Channel(channel)), there, "{on:?}");
        unlock(&t.app, gid, None).await.unwrap();
    }
    end(&t).await;
}

/// A staff role above Brim's role cannot be given writing for the lock: the log names it.
#[tokio::test]
async fn staff_above_brim_are_named_when_they_cannot_write() {
    let Some(t) = T::new(338).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let place = |role: u64, at: u64| {
        t.set(|m| {
            let l = m.live.get_mut(&gid.get()).unwrap();
            let r = l.roles.iter_mut().find(|r| bits(&r["id"]) == role).unwrap();
            r["position"] = json!(at);
        })
    };
    // The one with writing of its own needs nothing from Brim.
    place(STAFF, 8);
    place(OWN, 9);
    for (kind, logs) in [
        (LockKind::Server, 1),
        (LockKind::Blind, 1),
        (LockKind::Role, 0),
        (LockKind::Channel(PLAIN), 0),
    ] {
        t.set(|m| m.log.clear());
        lock(&t.app, gid, kind.clone()).await.unwrap();
        assert_eq!(t.calls("cannot write during this lock"), logs, "{kind:?}");
        assert_eq!(t.calls("<@&30>"), logs, "{kind:?}");
        assert_eq!(t.calls("<@&32>"), 0, "{kind:?}");
        unlock(&t.app, gid, None).await.unwrap();
    }
    end(&t).await;
}

/// While an unlock writes the old access back the server counts as locked, also after a long lock.
/// What Discord refuses for good holds up nothing once Brim has given it up.
#[tokio::test]
async fn an_unlock_counts_as_a_lock_until_it_has_ended() {
    let Some(t) = T::new(339).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let g = gid.get();
    let why = async || {
        brim_core::protect::why(&t.app.pool, g as i64)
            .await
            .unwrap()
    };
    let on = Some(brim_core::protect::Why::Lock);
    lock(&t.app, gid, LockKind::Server).await.unwrap();
    t.exec("UPDATE lock_snapshots SET created_at = now() - interval '9 days' WHERE guild_id = $1")
        .await;
    let snap = store::locks(&t.app.pool, g).await.unwrap().remove(0);
    assert!(store::take_lock(&t.app.pool, g, &snap).await.unwrap());
    assert_eq!(why().await, on);
    store::update_lock(&t.app.pool, g, &snap).await.unwrap();
    assert_eq!(why().await, on, "after its snapshot was written again");
    store::keep_lock(&t.app.pool, g, &snap).await.unwrap();
    forget_locks(g);
    t.set(|m| m.fail_role_edit = true);
    unlock(&t.app, gid, None).await.unwrap();
    for _ in 1..UNLOCK_TRIES {
        assert_eq!(why().await, on);
        unlock_left(&t.app, gid, Some(&LockKind::Server))
            .await
            .unwrap();
    }
    assert_eq!(why().await, None);
    t.set(|m| m.fail_role_edit = false);
    end(&t).await;
}

/// Discord does not answer while panic mode takes its lock: a job tries it again as long as panic
/// mode is on, panic mode owns that lock, and the log says "locked down" only when it is on.
#[tokio::test]
async fn panic_tries_a_lock_again_that_discord_did_not_answer() {
    let Some(t) = T::new(939).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let g = gid.get();
    let before = state(&t, gid);
    let down = |on: bool| {
        t.set(|m| m.fail_at = on.then(|| format!("GET /guilds/{g}/members/{ME}")));
    };
    // How often the panic log said that the server is locked, and that it is not yet.
    let said = || {
        let m = t.mock.lock().unwrap();
        let count = |what: &str| m.log.iter().filter(|l| l.contains(what)).count();
        (
            count("Panic Mode Lockdown\""),
            count("not fully locked yet"),
        )
    };
    let held = || async { holding(&t.app, gid).await.unwrap() };
    let start = |lock: bool| {
        let (app, down) = (t.app.clone(), &down);
        async move {
            down(true);
            let mut cfg = app.cfg(g).await.unwrap().panic.clone();
            cfg.lock_on_trigger = lock;
            crate::panic::start(&app, gid, &cfg, None).await.unwrap();
        }
    };
    let stop = || async {
        let p = t.take("panic_end").await.remove(0).1;
        crate::panic::end(&t.app, gid, &p).await.unwrap();
    };
    let both = [LockKind::Role, LockKind::Server];

    start(true).await;
    assert!(held().await.is_empty());
    assert_eq!(said(), (0, 1));
    assert_eq!(t.take("panic_lock").await.len(), 1);
    // An outage uses up no try.
    assert_eq!(work(&t, gid, "panic_lock", json!({}), 5).await, Some(4));
    down(false);
    assert_eq!(work(&t, gid, "panic_lock", json!({}), 5).await, None);
    assert_eq!(held().await, both);
    assert_eq!(said(), (1, 1));
    // The lock is panic's own: staff who lift it end it, and nothing locks again.
    unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(work(&t, gid, "panic_lock", json!({}), 1).await, None);
    assert!(held().await.is_empty());
    assert_eq!(state(&t, gid), before);
    stop().await;

    // The end of panic mode lifts the lock that came later.
    start(true).await;
    down(false);
    assert_eq!(work(&t, gid, "panic_lock", json!({}), 1).await, None);
    assert_eq!(held().await, both);
    stop().await;
    assert!(held().await.is_empty());
    assert_eq!(state(&t, gid), before);

    // Staff unlock, or panic mode ends, before the lock came.
    for ends in [false, true] {
        start(true).await;
        if ends {
            stop().await;
        } else {
            unlock(&t.app, gid, None).await.unwrap();
        }
        down(false);
        assert_eq!(work(&t, gid, "panic_lock", json!({}), 1).await, None);
        assert!(held().await.is_empty(), "panic ended: {ends}");
        if !ends {
            stop().await;
        }
    }

    // An older lock ends while Discord does not answer: panic's own follows.
    down(false);
    lock(&t.app, gid, LockKind::Server).await.unwrap();
    let cfg = t.app.cfg(g).await.unwrap().panic.clone();
    crate::panic::start(&t.app, gid, &cfg, None).await.unwrap();
    t.take("panic_lock").await;
    down(true);
    unlock(&t.app, gid, Some(&LockKind::Server)).await.unwrap();
    assert_eq!(held().await, [LockKind::Role]);
    assert_eq!(t.take("panic_lock").await.len(), 1);
    down(false);
    assert_eq!(work(&t, gid, "panic_lock", json!({}), 1).await, None);
    assert_eq!(held().await, both);
    stop().await;

    // With "Lock the server" off, no log speaks of a lock.
    let logs = said();
    start(false).await;
    down(false);
    assert!(t.take("panic_lock").await.is_empty());
    assert_eq!(said(), logs);
    stop().await;
    end(&t).await;
}

/// Runs the jobs that try the rest of an unlock again, as the worker does.
async fn left_jobs(t: &T, gid: Id<GuildMarker>) {
    for (_, p, _) in t.take("unlock").await {
        assert_eq!(p["left"], true, "{p}");
        let k: LockKind = serde_json::from_value(p["lock"].clone()).unwrap();
        unlock_left(&t.app, gid, Some(&k)).await.unwrap();
    }
}

fn set_perms(t: &T, gid: Id<GuildMarker>, role: u64, perms: u64) {
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        let mut all = l.roles.iter_mut();
        all.find(|r| bits(&r["id"]) == role).unwrap()["permissions"] = json!(perms.to_string());
    })
}

/// The database goes away after any step of an unlock. Discord's part goes on to its end, and what
/// staff change after that is not put back when the database is there again.
#[tokio::test]
async fn an_unlock_without_its_database_puts_nothing_back_twice() {
    let Some(t) = T::new(1).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let writes = || t.calls("PATCH /") + t.calls("PUT /") + t.calls("DELETE /");
    t.set(|m| m.delay_ms = 4);
    for n in [1, 2, 3, 6, 9] {
        lock(&t.app, gid, LockKind::Blind).await.unwrap();
        let gone = t.second_app().await;
        let start = writes();
        let away = async {
            while writes() < start + n {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            gone.pool.close().await;
        };
        let (r, ()) = tokio::join!(unlock_now(&gone, gid, None, None), away);
        r.unwrap_err();
        assert_eq!(state(&t, gid), before, "away after {n}");
        // Staff take writing from the members for good.
        set_perms(&t, gid, MEMBER, VIEW);
        let taken = state(&t, gid);
        resume_stopped_in(&t.app, gid).await.unwrap();
        left_jobs(&t, gid).await;
        assert_eq!(state(&t, gid), taken, "away after {n}");
        assert!(active(&t.app, gid).await.unwrap().is_empty());
        let going = store::unlocking(&t.app.pool, gid.get()).await.unwrap();
        assert!(going.is_empty(), "{going:?}");
        set_perms(&t, gid, MEMBER, VIEW | SEND | THREADS);
    }
    end(&t).await;
}

/// An unlock whose task died: what the database noted as done is not done again.
#[tokio::test]
async fn a_dead_unlock_does_no_noted_step_again() {
    let Some(t) = T::new(2).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    lock(&t.app, gid, LockKind::Blind).await.unwrap();
    t.set(|m| m.delay_ms = 4);
    let noted = async {
        loop {
            let all = store::unlocking(&t.app.pool, gid.get()).await.unwrap();
            if all.iter().any(|s| s.role_perms.is_empty()) {
                break;
            }
        }
    };
    tokio::select! { _ = unlock(&t.app, gid, None) => panic!("too fast"), _ = noted => {} };
    tokio::time::sleep(Duration::from_millis(20)).await;
    set_perms(&t, gid, MEMBER, VIEW);
    resume_stopped_in(&t.app, gid).await.unwrap();
    left_jobs(&t, gid).await;
    let now = state(&t, gid);
    assert_eq!(now.0.iter().find(|r| r.0 == MEMBER), Some(&(MEMBER, VIEW)));
    assert_eq!(now.1, before.1);
    end(&t).await;
}

/// Staff change another permission of a locked channel while its unlock is stopped: the channel
/// opens and the change stays. One they closed further, that was closed before the lock, stays so.
#[tokio::test]
async fn a_stopped_unlock_keeps_what_staff_changed() {
    let Some(t) = T::new(3).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let attach = 1 << 15;
    let shut = |deny: u64| json!([{"id": MEMBER.to_string(), "type": 0, "allow": "0", "deny": deny.to_string()}]);
    let of = |channel: u64, new: Option<Value>| {
        let mut m = t.mock.lock().unwrap();
        let l = &mut m.live.get_mut(&gid.get()).unwrap().channels;
        let c = l.iter_mut().find(|c| bits(&c["id"]) == channel).unwrap();
        if let Some(new) = new {
            c["permission_overwrites"] = new;
        }
        c["permission_overwrites"].clone()
    };
    for (channel, was, want) in [
        // Open before; staff also take the files.
        (PLAIN, json!([]), shut(attach)),
        // Closed before for all that the lock takes; staff hide it too.
        (RULES, shut(SILENCE), shut(SILENCE | VIEW)),
    ] {
        of(channel, Some(was));
        let kind = LockKind::Channel(channel);
        lock(&t.app, gid, kind).await.unwrap();
        let all = store::locks(&t.app.pool, gid.get()).await.unwrap();
        store::take_lock(&t.app.pool, gid.get(), &all[0])
            .await
            .unwrap();
        forget_locks(gid.get());
        let mut now = of(channel, None);
        let mut roles = now.as_array_mut().unwrap().iter_mut();
        let member = roles.find(|o| bits(&o["id"]) == MEMBER).unwrap();
        let more = if channel == PLAIN { attach } else { VIEW };
        member["deny"] = json!((bits(&member["deny"]) | more).to_string());
        of(channel, Some(now));
        resume_stopped_in(&t.app, gid).await.unwrap();
        left_jobs(&t, gid).await;
        assert_eq!(of(channel, None), want);
    }
    end(&t).await;
}

/// The rest of an older unlock that stopped takes nothing from panic's own lock.
#[tokio::test]
async fn a_stopped_rest_leaves_panic_its_lock() {
    let Some(t) = T::new(4).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let old = Snapshot {
        kind: Some(LockKind::Blind),
        tries: 1,
        ..Default::default()
    };
    store::save_lock(&t.app.pool, gid.get(), &old)
        .await
        .unwrap();
    store::take_lock(&t.app.pool, gid.get(), &old)
        .await
        .unwrap();
    let job = json!({"locked_server": true, "exempt": []});
    let at = now_secs() + 600;
    brim_core::jobs::enqueue(&t.app.pool, gid.get() as i64, "panic_end", job, at)
        .await
        .unwrap();
    resume_stopped_in(&t.app, gid).await.unwrap();
    assert_eq!(t.take("panic_end").await[0].1["locked_server"], true);
    left_jobs(&t, gid).await;
    end(&t).await;
}

/// Discord makes #server-locked but its answer is lost: the retry takes that channel, and the
/// unlock leaves none.
#[tokio::test]
async fn a_lost_answer_leaves_no_second_notice() {
    let Some(t) = T::new(13).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let notices = || {
        let m = t.mock.lock().unwrap();
        let all = m.live[&gid.get()].channels.iter();
        all.filter(|c| c["name"] == "server-locked").count()
    };
    let make = format!("POST /guilds/{gid}/channels");
    t.set(|m| m.lose_at = Some(make.clone()));
    assert!(lock(&t.app, gid, LockKind::Blind).await.unwrap());
    assert_eq!((t.calls(&make), notices()), (1, 1));
    unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(notices(), 0);
    // Discord does not list it yet when Brim looks, so a second one is made: both go.
    let hide = |on: bool| {
        t.set(|m| {
            let all = &mut m.live.get_mut(&gid.get()).unwrap().channels;
            let (from, to) = match on {
                true => ("server-locked", "late"),
                false => ("late", "server-locked"),
            };
            for c in all.iter_mut().filter(|c| c["name"] == from) {
                c["name"] = json!(to);
            }
        })
    };
    t.set(|m| m.lose_at = Some(make.clone()));
    t.set(|m| m.slow = vec![(format!("GET /guilds/{gid}/channels"), 150)]);
    let late = async {
        while notices() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        hide(true);
    };
    let (r, ()) = tokio::join!(lock(&t.app, gid, LockKind::Blind), late);
    assert!(r.unwrap());
    t.set(|m| m.slow.clear());
    hide(false);
    assert_eq!(notices(), 2);
    // Staff make one with the same name and the same look: it is not Brim's.
    let own = t.base + 700;
    t.set(|m| {
        let l = m.live.get_mut(&gid.get()).unwrap();
        let mut all = l.channels.iter();
        let mut same = all.find(|c| c["name"] == "server-locked").unwrap().clone();
        same["id"] = json!(own.to_string());
        l.channels.push(same);
        let entry = json!({"id": "1", "action_type": 10, "user_id": "61",
            "target_id": own.to_string(), "changes": []});
        let log = m.audit_by_guild.get_mut(&gid.get()).unwrap();
        log.push(entry);
    });
    unlock(&t.app, gid, None).await.unwrap();
    assert_eq!(notices(), 1, "only the channel of staff stays");
    assert_eq!(t.calls(&format!("DELETE /channels/{own}")), 0);
    end(&t).await;
}

/// A channel that was locked by itself stays visible when staff hide the server, and a log says so.
#[tokio::test]
async fn a_lock_names_the_channels_it_leaves_visible() {
    let Some(t) = T::new(14).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let said = || {
        let m = t.mock.lock().unwrap();
        let mut logs = m.log.iter();
        logs.any(|l| l.contains("Members still see") && l.contains(&format!("<#{INFO}>")))
    };
    lock(&t.app, gid, LockKind::Channel(PLAIN)).await.unwrap();
    lock(&t.app, gid, LockKind::Blind).await.unwrap();
    assert!(!said(), "members do not see a plain channel");
    unlock(&t.app, gid, None).await.unwrap();
    lock(&t.app, gid, LockKind::Channel(INFO)).await.unwrap();
    lock(&t.app, gid, LockKind::Blind).await.unwrap();
    assert_eq!(may(&t, gid, &[MEMBER], INFO) & (VIEW | SEND), VIEW);
    assert!(said());
    unlock(&t.app, gid, None).await.unwrap();
    end(&t).await;
}

/// A lock against spam that Discord did not answer is made by its job, once, and not after staff
/// unlocked the server.
#[tokio::test]
async fn a_spam_lock_waits_for_discord() {
    use crate::automod::{auto_lock, auto_lock_job, AutoLock, LOCK_JOB};
    let Some(t) = T::new(15).await else { return };
    let gid = table(&t, 0, true, 0, true).await;
    let before = state(&t, gid);
    let spam = || {
        let why = Some((MEMBER.to_string(), "Mention spam".into()));
        let cause = "automod".into();
        let kind = LockKind::Server;
        auto_lock(&t.app, gid, AutoLock { kind, cause, why })
    };
    let said = || t.calls("POST /channels/88/messages");
    let job = async || {
        let q = "SELECT id, guild_id, kind, payload, attempts FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2";
        let one: Option<(i64, i64, String, Value, i32)> = sqlx::query_as(q)
            .bind(gid.get() as i64)
            .bind(LOCK_JOB)
            .fetch_optional(&t.app.pool)
            .await
            .unwrap();
        one.map(
            |(id, guild_id, kind, payload, attempts)| brim_core::jobs::Job {
                id,
                guild_id,
                kind,
                payload,
                attempts,
            },
        )
    };
    let roles = format!("GET /guilds/{gid}/roles");
    for staff_unlock in [false, true] {
        let was = said();
        t.set(|m| m.fail_at = Some(roles.clone()));
        spam().await;
        spam().await;
        let one = job().await.expect("the lock is lost");
        auto_lock_job(&t.app, gid, &one).await.unwrap_err();
        t.set(|m| m.fail_at = None);
        assert_eq!((state(&t, gid), said()), (before.clone(), was));
        if staff_unlock {
            unlock(&t.app, gid, None).await.unwrap();
            assert!(job().await.is_some(), "a timer ends no wait");
            unlock_by_staff(&t.app, gid, None).await.unwrap();
            // The worker had taken the job already.
            auto_lock_job(&t.app, gid, &one).await.unwrap();
            assert!(job().await.is_none());
            assert_eq!(state(&t, gid), before);
        } else {
            auto_lock_job(&t.app, gid, &one).await.unwrap();
            assert_eq!(may(&t, gid, &[MEMBER], PLAIN) & SEND, 0);
            let logs = t.mock.lock().unwrap().log.clone();
            let logs = logs.iter().filter(|l| l.contains("Mention spam"));
            assert_eq!(logs.count(), 1);
            assert_eq!(t.take(LOCK_JOB).await.len(), 1);
            unlock(&t.app, gid, None).await.unwrap();
        }
    }
    end(&t).await;
}

/// A role that was deleted before the lock and is made again during it: the lock takes from it what
/// it would have taken, and the unlock gives it back. The same for a staff role.
#[tokio::test]
async fn a_role_made_again_during_a_lock_is_locked_too() {
    let Some(t) = T::new(19).await else { return };
    const AGAIN: u64 = 71;
    const PING: u64 = 1 << 17;
    let kinds = [
        LockKind::Server,
        LockKind::Role,
        LockKind::All,
        LockKind::Blind,
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        // Nobody but members with the main role may write or see.
        let gid = table(&t, i as u64, true, 0, true).await;
        let had = VIEW | SEND | PING;
        for (old, perms) in [(STAFF, MANAGE), (MEMBER, had)] {
            let at = format!("{kind:?} {old}");
            let g = gid.get();
            t.set(|m| {
                let l = m.live.get_mut(&g).unwrap();
                l.roles.retain(|r| bits(&r["id"]) != old);
            });
            lock(&t.app, gid, kind.clone()).await.unwrap();
            t.set(|m| {
                let made = json!({"permissions": perms.to_string(), "position": 1});
                m.live.get_mut(&g).unwrap().role(AGAIN, made);
            });
            // As the restore does before: every setting names the new role.
            if old == MEMBER {
                let main = json!({"lockdown": {"main_roles": [AGAIN.to_string()]}});
                sqlx::query("UPDATE guild_config SET config = config || $2 WHERE guild_id = $1")
                    .bind(g as i64)
                    .bind(main)
                    .execute(&t.app.pool)
                    .await
                    .unwrap();
                t.app.forget_cfg(g);
            } else {
                sqlx::query(
                    "UPDATE permit_roles SET role_id = $2 WHERE guild_id = $1 AND role_id = 30",
                )
                .bind(g as i64)
                .bind(AGAIN as i64)
                .execute(&t.app.pool)
                .await
                .unwrap();
            }
            relink_roles(&t.app, gid, &[(old, AGAIN)].into_iter().collect()).await;
            let now = || {
                let all = state(&t, gid).0;
                all.iter().find(|r| r.0 == AGAIN).unwrap().1
            };
            let taken = match (old, &kind) {
                (STAFF, LockKind::Role | LockKind::All) => MANAGE,
                (STAFF, _) => 0,
                (_, LockKind::Role) => PING,
                (_, LockKind::Blind) => had,
                _ => SEND | PING,
            };
            assert_eq!(now() & perms, perms & !taken, "{at}");
            if old == STAFF {
                let writes = kind != LockKind::Role;
                assert_eq!(now() & SEND != 0, writes, "{at}: staff cannot go on");
            }
            held_as_written(&t, gid, &at).await;
            unlock(&t.app, gid, None).await.unwrap();
            assert_eq!(now(), perms, "{at}");
            t.set(|m| {
                let l = m.live.get_mut(&g).unwrap();
                l.roles.retain(|r| bits(&r["id"]) != AGAIN);
            });
        }
    }
    end(&t).await;
}
