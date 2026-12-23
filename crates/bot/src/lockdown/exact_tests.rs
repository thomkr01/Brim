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
    let take = would_take(&t.app, gid, &LockKind::Server).await.unwrap();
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
        assert_eq!(join_lock(&t.app, gid).await.unwrap(), None, "{what}");
        refuse(false);
        assert!(lock(&t.app, gid, new.clone()).await.unwrap(), "{what}");
        let jobs = t.take("unlock").await;
        assert_eq!(jobs.len(), 1, "{what}");
        unlock_left(&t.app, gid, Some(&old)).await.unwrap();
        holds(true, &new, &was, &all_do(&t, gid), &what);
        assert_eq!(join_lock(&t.app, gid).await.unwrap(), new.covers().2);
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
