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
            resume_one(&t.app, gid, &snap[0], false).await.unwrap();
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
