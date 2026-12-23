//! Auto Setup as a plan: the server is read once (the [`Picture`]); the steps run on it as if it
//! were Discord ([`answer`], called by the Discord layer); then only the difference is sent, each
//! role and channel with its final body in one call ([`Maker`]). So a new server needs no order
//! call for its roles, and no step reads what an earlier one wrote.
use crate::{
    discord::{Halted, Pace},
    ApiError, AppState,
};
use anyhow::Result;
use brim_core::{
    make::{self, Access},
    roles::{order, order_body, refused, Order},
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const CATEGORY: u64 = 4;
const VIEW: u64 = 1 << 10;
/// Ids of planned things: above every id Discord gives, and rising, so a planned role stands below
/// the older ones as a new role does.
const TEMP: u64 = 9_000_000_000_000_000_000;

fn id(v: &Value) -> u64 {
    let text = v.as_str().and_then(|s| s.parse().ok());
    text.or(v.as_u64()).unwrap_or(0)
}

/// Whether an overwrite lets its role see the channel.
pub(crate) fn sees(o: &Value) -> bool {
    id(&o["allow"]) & VIEW != 0
}

/// Whether these overwrites hide a channel from @everyone.
fn hides(l: &[Value], guild: u64) -> bool {
    l.iter()
        .any(|o| id(&o["id"]) == guild && id(&o["deny"]) & VIEW != 0)
}

pub(crate) fn is_temp(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n >= TEMP)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

/// Discord sorts categories, voice and text channels in three lists.
fn shelf(kind: &Value) -> u8 {
    match kind.as_u64() {
        Some(CATEGORY) => 0,
        Some(2 | 13) => 1,
        _ => 2,
    }
}

/// Overwrites as (id, is a member's) to (allow, deny). One that says nothing counts as none.
fn rights(ows: &Value) -> BTreeMap<(u64, bool), (u64, u64)> {
    list(ows)
        .iter()
        .map(|o| {
            (
                (id(&o["id"]), o["type"] == 1),
                (id(&o["allow"]), id(&o["deny"])),
            )
        })
        .filter(|(_, r)| *r != (0, 0))
        .collect()
}

fn overwrite((target, member): (u64, bool), (allow, deny): (u64, u64)) -> Value {
    json!({"id": target.to_string(), "type": u8::from(member),
           "allow": allow.to_string(), "deny": deny.to_string()})
}

/// The server as Brim read it, with Discord's own rules for each write.
#[derive(Clone, Default)]
pub(crate) struct Picture {
    pub guild: u64,
    /// Brim's user id.
    me: String,
    pub info: Value,
    pub roles: Vec<Value>,
    pub channels: Vec<Value>,
    member: Value,
    /// Channels that were locked when they were read: their overwrites are those of the lock.
    locked: Vec<u64>,
}

impl Picture {
    /// The one read of a run: the server, its roles, its channels and Brim's own member.
    pub async fn read(st: &AppState, guild: i64) -> Result<Picture, ApiError> {
        let get = |path: String| async move { st.discord.call(Method::GET, &path, None).await };
        let me = st.discord.bot_id().await?;
        let locked = brim_core::protect::locked_channels(&st.db, guild).await?;
        let (info, roles, channels, member) = tokio::try_join!(
            get(format!("/guilds/{guild}?with_counts=true")),
            get(format!("/guilds/{guild}/roles")),
            get(format!("/guilds/{guild}/channels")),
            get(format!("/guilds/{guild}/members/{me}")),
        )?;
        let guild = guild as u64;
        Ok(Picture {
            guild,
            me,
            info,
            roles: list(&roles).to_vec(),
            channels: list(&channels).to_vec(),
            member,
            locked,
        })
    }

    fn role(&self, r: u64) -> Option<&Value> {
        self.roles.iter().find(|x| id(&x["id"]) == r)
    }

    pub fn channel(&self, c: u64) -> Option<&Value> {
        self.channels.iter().find(|x| id(&x["id"]) == c)
    }

    fn channel_mut(&mut self, c: u64) -> Option<&mut Value> {
        self.channels.iter_mut().find(|x| id(&x["id"]) == c)
    }

    /// Brim's own roles.
    pub fn mine(&self) -> Vec<u64> {
        list(&self.member["roles"]).iter().map(id).collect()
    }

    /// What @everyone may do.
    pub fn everyone(&self) -> u64 {
        self.role(self.guild).map_or(0, |r| id(&r["permissions"]))
    }

    /// What Brim's own roles let it do.
    pub fn mine_may(&self) -> u64 {
        let img = crate::recovery::live_image(self.guild as i64, &json!(self.roles), &Value::Null);
        brim_antinuke::reach::bot_base(&img.roles, self.guild, &self.mine())
    }

    /// The roles as (id, raw position).
    fn raw(&self) -> HashMap<u64, i64> {
        self.roles
            .iter()
            .map(|r| (id(&r["id"]), num(&r["position"])))
            .collect()
    }

    /// Brim's highest role.
    fn top(&self) -> u64 {
        let rank = brim_core::roles::ranks(self.raw(), self.guild);
        let of = |r: &u64| rank.get(r).copied().unwrap_or(-1);
        self.mine().into_iter().max_by_key(of).unwrap_or(self.guild)
    }

    fn new_position(&self, kind: &Value) -> i64 {
        self.channels
            .iter()
            .filter(|c| shelf(&c["type"]) == shelf(kind))
            .map(|c| num(&c["position"]) + 1)
            .max()
            .unwrap_or(0)
    }

    /// The channels with this parent on this shelf, in Discord's order.
    fn group(&self, parent: Option<u64>, on: u8) -> Vec<u64> {
        let mut out: Vec<(i64, u64)> = self
            .channels
            .iter()
            .filter(|c| shelf(&c["type"]) == on && id(&c["parent_id"]) == parent.unwrap_or(0))
            .map(|c| (num(&c["position"]), id(&c["id"])))
            .collect();
        out.sort_unstable();
        out.into_iter().map(|(_, c)| c).collect()
    }

    /// The answer to a GET the picture holds.
    fn get(&self, path: &str) -> Option<(u16, Value)> {
        let gone = |what: &str| {
            (
                404,
                json!({"message": format!("Unknown {what}"), "code": 0}),
            )
        };
        let found = |v: Option<&Value>, what: &str| v.map_or(gone(what), |v| (200, v.clone()));
        let parts: Vec<&str> = path.split('/').collect();
        match parts.as_slice() {
            ["", "guilds", g, rest @ ..] if g.parse() == Ok(self.guild) => match rest {
                [] => {
                    let mut info = self.info.clone();
                    info["roles"] = json!(self.roles);
                    Some((200, info))
                }
                ["roles"] => Some((200, json!(self.roles))),
                ["roles", r] => Some(found(self.role(r.parse().ok()?), "Role")),
                ["channels"] => Some((200, json!(self.channels))),
                ["members", m] if *m == self.me => Some((200, self.member.clone())),
                _ => None,
            },
            ["", "channels", c] => {
                let (code, mut v) = found(self.channel(c.parse().ok()?), "Channel");
                if code == 200 {
                    v["guild_id"] = json!(self.guild.to_string());
                }
                Some((code, v))
            }
            _ => None,
        }
    }

    /// Sets a channel's overwrites. A change of a category reaches its channels that have the same
    /// ones (Discord's Permission Syncing).
    fn put_overwrites(&mut self, c: u64, new: Value) {
        let Some(old) = self.channel(c).map(|x| rights(&x["permission_overwrites"])) else {
            return;
        };
        let cat = self.channel(c).is_some_and(|x| x["type"] == CATEGORY);
        for x in &mut self.channels {
            let synced =
                cat && id(&x["parent_id"]) == c && rights(&x["permission_overwrites"]) == old;
            if id(&x["id"]) == c || synced {
                x["permission_overwrites"] = new.clone();
            }
        }
    }

    /// Does one write as Discord does: what a body leaves out gets Discord's default. `new` is the
    /// id of a made thing. None: not a write a plan can hold.
    fn write(
        &mut self,
        method: &Method,
        path: &str,
        body: &Value,
        new: u64,
    ) -> Option<(u16, Value)> {
        let parts: Vec<&str> = path.split('/').collect();
        let gone = Some((404, json!({"message": "Unknown", "code": 0})));
        let done = Some((204, Value::Null));
        let merge = |v: &mut Value| {
            for (k, x) in body.as_object().into_iter().flatten() {
                if k != "permission_overwrites" && k != "lock_permissions" {
                    v[k] = x.clone();
                }
            }
        };
        match (method.as_str(), parts.as_slice()) {
            ("PATCH", ["", "guilds", _]) => {
                merge(&mut self.info);
                Some((200, self.info.clone()))
            }
            ("POST", ["", "guilds", _, "roles"]) => {
                let everyone = self.role(self.guild).map(|r| r["permissions"].clone());
                let mut r = json!({"name": "new role", "color": 0, "hoist": false, "managed": false,
                    "mentionable": false, "permissions": everyone, "position": 1});
                merge(&mut r);
                r["id"] = json!(new.to_string());
                self.roles.push(r.clone());
                Some((200, r))
            }
            ("PATCH", ["", "guilds", _, "roles"]) => {
                for e in list(body) {
                    let at = self.roles.iter_mut().find(|r| id(&r["id"]) == id(&e["id"]));
                    if let (Some(r), Some(_)) = (at, e["position"].as_i64()) {
                        r["position"] = e["position"].clone();
                    }
                }
                Some((200, json!(self.roles)))
            }
            ("PATCH", ["", "guilds", _, "roles", r]) => {
                let at = self.roles.iter_mut().find(|x| x["id"] == **r);
                at.map_or(gone, |x| {
                    merge(x);
                    Some((200, x.clone()))
                })
            }
            ("DELETE", ["", "guilds", _, "roles", r]) => {
                self.roles.retain(|x| x["id"] != **r);
                for c in &mut self.channels {
                    if let Some(o) = c["permission_overwrites"].as_array_mut() {
                        o.retain(|o| o["id"] != **r);
                    }
                }
                done
            }
            ("PUT", ["", "guilds", _, "members", m, "roles", r]) if *m == self.me => {
                if !self.member["roles"].is_array() {
                    self.member["roles"] = json!([]);
                }
                if let Some(l) = self.member["roles"].as_array_mut() {
                    if !l.iter().any(|x| x == *r) {
                        l.push(json!(r));
                    }
                }
                done
            }
            ("POST", ["", "guilds", _, "channels"]) => {
                let parent = self.channel(id(&body["parent_id"]));
                let ows = match &body["permission_overwrites"] {
                    Value::Array(l) => json!(l),
                    _ => parent.map_or(json!([]), |p| p["permission_overwrites"].clone()),
                };
                let mut c = json!({"type": 0, "parent_id": null, "topic": null,
                    "position": self.new_position(&body["type"])});
                merge(&mut c);
                c["id"] = json!(new.to_string());
                c["permission_overwrites"] = ows;
                self.channels.push(c.clone());
                Some((201, c))
            }
            ("PATCH", ["", "guilds", _, "channels"]) => {
                for e in list(body) {
                    let Some(c) = self.channel_mut(id(&e["id"])) else {
                        return gone;
                    };
                    for k in ["position", "parent_id"] {
                        if let Some(v) = e.get(k) {
                            c[k] = v.clone();
                        }
                    }
                }
                done
            }
            ("PATCH", ["", "channels", c]) => {
                let c = c.parse().ok()?;
                let Some(x) = self.channel_mut(c) else {
                    return gone;
                };
                merge(x);
                if body["permission_overwrites"].is_array() {
                    self.put_overwrites(c, body["permission_overwrites"].clone());
                }
                Some((200, self.channel(c)?.clone()))
            }
            ("DELETE", ["", "channels", c]) => {
                self.channels.retain(|x| x["id"] != **c);
                for x in self.channels.iter_mut().filter(|x| x["parent_id"] == **c) {
                    x["parent_id"] = Value::Null;
                }
                Some((200, Value::Null))
            }
            ("PUT" | "DELETE", ["", "channels", c, "permissions", t]) => {
                let (c, t) = (c.parse().ok()?, t.parse::<u64>().ok()?);
                let Some(x) = self.channel(c) else {
                    return gone;
                };
                let mut all = rights(&x["permission_overwrites"]);
                all.retain(|(who, _), _| *who != t);
                if method == Method::PUT {
                    all.insert(
                        (t, body["type"] == 1),
                        (id(&body["allow"]), id(&body["deny"])),
                    );
                }
                let all: Vec<Value> = all.into_iter().map(|(k, v)| overwrite(k, v)).collect();
                self.put_overwrites(c, json!(all));
                done
            }
            _ => None,
        }
    }
}

/// A plan in the making.
struct Planning {
    first: Picture,
    now: Picture,
    made: u64,
    /// The step that runs now.
    step: usize,
    /// The steps that changed a thing (`r<id>`, `c<id>`, `me`, `guild`, `roles`), the first one first.
    by: BTreeMap<String, Vec<usize>>,
    /// The order the roles below Brim get, highest first.
    order: Vec<u64>,
}

tokio::task_local! {
    static PLAN: Arc<Mutex<Planning>>;
}

/// Plans `f`: every read and write of this server's roles and channels in it goes to a copy of
/// `first`. Nothing is sent to Discord. Gives the plan's changes.
pub(crate) async fn planning<F: std::future::Future>(first: Picture, f: F) -> (F::Output, Changes) {
    let p = Arc::new(Mutex::new(Planning {
        now: first.clone(),
        first,
        made: 0,
        step: 0,
        by: BTreeMap::new(),
        order: vec![],
    }));
    let out = PLAN.scope(p.clone(), f).await;
    let p = p.lock().unwrap();
    (out, p.changes())
}

/// The changes from here on belong to step `i`.
pub(crate) fn at_step(i: usize) {
    let _ = PLAN.try_with(|p| p.lock().unwrap().step = i);
}

/// The server as planned so far.
pub(crate) fn so_far() -> Picture {
    PLAN.try_with(|p| p.lock().unwrap().now.clone())
        .unwrap_or_default()
}

/// Whether a plan answers GET `path` now.
pub(crate) fn holds(path: &str) -> bool {
    PLAN.try_with(|p| p.lock().unwrap().now.get(path).is_some())
        .unwrap_or(false)
}

/// Whether a setup is planned now, so that no write goes to Discord.
pub(crate) fn planned() -> bool {
    PLAN.try_with(|_| ()).is_ok()
}

/// Keeps the role order for the end of the plan: false when nothing is planned now.
pub(crate) fn want_roles(want: &[u64]) -> bool {
    PLAN.try_with(|p| {
        let mut p = p.lock().unwrap();
        p.order = want.to_vec();
        p.touch("roles".into());
    })
    .is_ok()
}

/// While a setup is planned: the plan's answer to a call of the Discord layer. None: the call goes
/// to Discord (a read of something else). A write a plan cannot hold is an error, never sent.
pub(crate) fn answer(
    method: &Method,
    path: &str,
    body: Option<&Value>,
) -> Option<Result<reqwest::Response>> {
    let got = PLAN
        .try_with(|p| {
            let mut p = p.lock().unwrap();
            match *method == Method::GET {
                true => p.now.get(path).map(Ok),
                false => Some(p.write(method, path, body.unwrap_or(&Value::Null))),
            }
        })
        .ok()??;
    Some(got.map(|(status, v)| {
        let text = match v.is_null() {
            true => String::new(),
            false => v.to_string(),
        };
        let mut r = axum::http::Response::new(text);
        *r.status_mut() = axum::http::StatusCode::from_u16(status).unwrap_or_default();
        r.into()
    }))
}

/// The fields of `now` that `was` has otherwise, without those of `skip`.
fn fields(was: &Value, now: &Value, skip: &[&str]) -> Map<String, Value> {
    now.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| !skip.contains(&k.as_str()) && was.get(*k) != Some(v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

impl Planning {
    fn touch(&mut self, what: String) {
        let step = self.step;
        let by = self.by.entry(what).or_default();
        if !by.contains(&step) {
            by.push(step);
        }
    }

    fn write(&mut self, method: &Method, path: &str, body: &Value) -> Result<(u16, Value)> {
        let before = self.watched(path);
        let out = self
            .now
            .write(method, path, body, TEMP + self.made + 1)
            .ok_or_else(|| anyhow::anyhow!("a setup cannot plan {method} {path}"))?;
        if *method == Method::POST {
            self.made += 1;
        }
        // Only a real change belongs to the step: writing what is there already is none.
        let after = self.watched(path);
        let changed: BTreeSet<&String> = before
            .iter()
            .filter(|(k, v)| after.get(*k) != Some(*v))
            .chain(after.iter().filter(|(k, _)| !before.contains_key(*k)))
            .map(|(k, _)| k)
            .collect();
        for k in changed {
            self.touch(k.clone());
        }
        Ok(out)
    }

    /// What a write to `path` can change, by the keys of `by`.
    fn watched(&self, path: &str) -> BTreeMap<String, Value> {
        let parts: Vec<&str> = path.split('/').collect();
        let now = &self.now;
        let of = |k: char, l: &[Value], f: &dyn Fn(&Value) -> bool| -> BTreeMap<String, Value> {
            l.iter()
                .filter(|x| f(x))
                .map(|x| (format!("{k}{}", id(&x["id"])), x.clone()))
                .collect()
        };
        match parts.as_slice() {
            ["", "channels", c, ..] => of('c', &now.channels, &|x| {
                x["id"] == **c || x["parent_id"] == **c
            }),
            ["", "guilds", _, "channels", ..] => of('c', &now.channels, &|_| true),
            ["", "guilds", _, "roles", ..] => of('r', &now.roles, &|_| true),
            ["", "guilds", _, "members", ..] => [("me".into(), now.member.clone())].into(),
            _ => [("guild".into(), now.info.clone())].into(),
        }
    }

    fn by(&self, what: &str) -> Vec<usize> {
        self.by.get(what).cloned().unwrap_or_default()
    }

    /// The change of a channel that was there, with the steps that asked for it.
    fn edit(&self, was: &Value) -> Option<(What, Vec<usize>)> {
        let i = id(&was["id"]);
        let now = self.now.channel(i)?;
        let set = fields(was, now, &["position", "permission_overwrites"]);
        let (a, b) = (
            rights(&was["permission_overwrites"]),
            rights(&now["permission_overwrites"]),
        );
        let allow: Vec<Value> = b
            .iter()
            .filter(|(k, v)| a.get(*k) != Some(*v))
            .map(|(k, v)| overwrite(*k, *v))
            .collect();
        let drop: Vec<String> = a
            .keys()
            .filter(|k| !b.contains_key(*k))
            .map(|k| k.0.to_string())
            .collect();
        if set.is_empty() && allow.is_empty() && drop.is_empty() {
            return None;
        }
        let what = What::EditChannel {
            id: i,
            name: was["name"].as_str().unwrap_or_default().to_string(),
            set,
            allow,
            drop,
        };
        Some((what, self.by(&format!("c{i}"))))
    }

    /// The difference between the server and the plan, in the order it is made.
    fn changes(&self) -> Changes {
        let mut ops = vec![];
        let mut add = |what: What, by: Vec<usize>| {
            ops.push(Op {
                what,
                by,
                late: false,
            })
        };
        let made = |l: &[Value]| -> Vec<Value> {
            l.iter().filter(|x| id(&x["id"]) >= TEMP).cloned().collect()
        };
        // Only the step that made a thing answers for it; a later one only added to its body.
        let maker = |k: String| self.by(&k).into_iter().take(1).collect::<Vec<_>>();
        for r in made(&self.now.roles) {
            let i = id(&r["id"]);
            let more = json!({"color": r["color"], "hoist": r["hoist"]});
            let name = r["name"].as_str().unwrap_or_default();
            let body = make::role(name, id(&r["permissions"]), more);
            add(What::MakeRole { temp: i, body }, maker(format!("r{i}")));
        }
        for was in &self.first.roles {
            let i = id(&was["id"]);
            let by = self.by(&format!("r{i}"));
            match self.now.role(i) {
                None => add(What::Delete { role: true, id: i }, by),
                Some(now) => {
                    let set = fields(was, now, &["position"]);
                    if !set.is_empty() {
                        add(What::EditRole { id: i, set }, by);
                    }
                }
            }
        }
        for r in self.now.mine() {
            if !self.first.mine().contains(&r) {
                add(What::Wear { role: r }, self.by("me"));
            }
        }
        if !self.order.is_empty() {
            let want = self.order.clone();
            add(What::SortRoles { want }, self.by("roles"));
        }
        let mut old: Vec<&Value> = self.first.channels.iter().collect();
        old.sort_by_key(|c| c["type"] != CATEGORY);
        // First the categories that were there: a channel made in one starts with its overwrites, so
        // a private category must be private before it.
        let split = old.iter().take_while(|c| c["type"] == CATEGORY).count();
        for (what, by) in old[..split].iter().filter_map(|c| self.edit(c)) {
            add(what, by);
        }
        let new = made(&self.now.channels);
        let cats = new.iter().filter(|c| c["type"] == CATEGORY);
        for c in cats.chain(new.iter().filter(|c| c["type"] != CATEGORY)) {
            let i = id(&c["id"]);
            let mut more = c.clone();
            if let Some(o) = more.as_object_mut() {
                // The place is set once at the end, for all.
                o.retain(|k, v| !v.is_null() && !["id", "position"].contains(&k.as_str()));
            }
            let own = rights(&c["permission_overwrites"]);
            let parent = self.now.channel(id(&c["parent_id"]));
            // The same as its category: made synced with it.
            let access = match parent {
                Some(p) if rights(&p["permission_overwrites"]) == own => Access::Category,
                _ => Access::Own(own.into_iter().map(|(k, v)| overwrite(k, v)).collect()),
            };
            let kind = c["type"].as_u64().unwrap_or(0) as u8;
            let name = c["name"].as_str().unwrap_or_default();
            let body = make::channel(name, kind, access, more);
            add(What::MakeChannel { temp: i, body }, maker(format!("c{i}")));
        }
        for (what, by) in old[split..].iter().filter_map(|c| self.edit(c)) {
            add(what, by);
        }
        for was in &old {
            let i = id(&was["id"]);
            if self.now.channel(i).is_none() {
                add(
                    What::Delete { role: false, id: i },
                    self.by(&format!("c{i}")),
                );
            }
        }
        let set = fields(&self.first.info, &self.now.info, &["roles"]);
        if !set.is_empty() {
            add(What::Server { set }, self.by("guild"));
        }
        let ids = |l: &[Value]| l.iter().map(|x| id(&x["id"])).collect();
        Changes {
            ops,
            had_roles: ids(&self.first.roles),
            had_channels: ids(&self.first.channels),
        }
    }
}

/// One change of the server; mostly one call.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) enum What {
    MakeRole {
        temp: u64,
        body: Value,
    },
    EditRole {
        id: u64,
        set: Map<String, Value>,
    },
    /// Brim gets this role.
    Wear {
        role: u64,
    },
    /// Every role below Brim's highest, highest first.
    SortRoles {
        want: Vec<u64>,
    },
    MakeChannel {
        temp: u64,
        body: Value,
    },
    /// The overwrites are a change to those of the moment it is sent, so one set meanwhile stays.
    EditChannel {
        id: u64,
        name: String,
        set: Map<String, Value>,
        allow: Vec<Value>,
        drop: Vec<String>,
    },
    /// Channels that stand together, each list in its wanted order.
    SortChannels {
        want: Vec<Vec<u64>>,
    },
    Server {
        set: Map<String, Value>,
    },
    Delete {
        role: bool,
        id: u64,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Op {
    pub what: What,
    /// The steps that asked for it.
    pub by: Vec<usize>,
    /// Sent after the settings are saved.
    #[serde(default)]
    pub late: bool,
}

/// What a plan sends, and what was there before it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(crate) struct Changes {
    pub ops: Vec<Op>,
    had_roles: BTreeSet<u64>,
    had_channels: BTreeSet<u64>,
}

impl Changes {
    pub fn new_roles(&self) -> usize {
        self.count(|w| matches!(w, What::MakeRole { .. }))
    }

    pub fn new_channels(&self) -> usize {
        self.count(|w| matches!(w, What::MakeChannel { .. }))
    }

    fn count(&self, f: impl Fn(&What) -> bool) -> usize {
        self.ops.iter().filter(|o| f(&o.what)).count()
    }

    /// Every permission bit the plan allows or denies somewhere, or gives a role: Discord lets a bot
    /// without Administrator set only the ones it has.
    pub fn bits(&self) -> u64 {
        let of = |l: &[Value]| {
            l.iter()
                .fold(0, |b, o| b | id(&o["allow"]) | id(&o["deny"]))
        };
        self.ops.iter().fold(0, |b, o| {
            b | match &o.what {
                What::MakeRole { body, .. } => id(&body["permissions"]),
                What::MakeChannel { body, .. } => of(list(&body["permission_overwrites"])),
                What::EditChannel { allow, .. } => of(allow),
                _ => 0,
            }
        })
    }

    /// After the settings are saved go: the changes that hide a channel that members (`main`) see at
    /// the `end` from @everyone, or take permissions from it (until the save the bot gives nobody the
    /// Member role), and those of `keep`, which the bot puts back in its old place until it knows the
    /// new one. A channel that only staff see at the end waits for nobody: it is private at once.
    pub fn sort_late(&mut self, end: &Picture, keep: Option<u64>, main: &[u64]) {
        let (guild, roles, channels) = (end.guild, json!(end.roles), json!(end.channels));
        let img = crate::recovery::live_image(guild as i64, &roles, &channels);
        let members = |i: u64| {
            let Some(c) = img.channels.iter().find(|c| c.id == i) else {
                return false;
            };
            let may = |r: &u64| brim_antinuke::reach::perms_in(c, &img.roles, guild, &[*r], None);
            main.iter().any(|r| may(r) & VIEW != 0)
        };
        for o in &mut self.ops {
            if let What::EditChannel { id: i, allow, .. } = &o.what {
                o.late = (hides(allow, guild) && members(*i)) || Some(*i) == keep;
            }
            if let What::EditRole { id: i, .. } = &o.what {
                o.late = *i == guild;
            }
        }
    }

    /// Whether a change takes from @everyone what the members' role gives: it waits until everyone
    /// here has that role.
    pub fn shuts(&self, guild: i64) -> bool {
        self.ops.iter().any(|o| match &o.what {
            What::EditRole { id: i, .. } => *i == guild as u64,
            What::EditChannel { allow, .. } if o.late => {
                allow.iter().any(|a| id(&a["id"]) == guild as u64)
            }
            _ => false,
        })
    }

    /// Takes those changes ([`Self::shuts`]) out; the rest of the plan stays.
    pub fn stay_open(&mut self, guild: i64) {
        for o in self.ops.iter_mut().filter(|o| o.late) {
            match &mut o.what {
                What::EditRole { id: i, set } if *i == guild as u64 => set.clear(),
                What::EditChannel { allow, .. } => {
                    allow.retain(|a| id(&a["id"]) != guild as u64);
                }
                _ => {}
            }
        }
    }

    /// @everyone loses only what the plan takes from it (`had` until `set`), also when someone gave
    /// or took more meanwhile (`now`). Nothing when not every role got its permissions (`whole`).
    pub fn everyone_loses(&mut self, guild: i64, had: u64, now: u64, whole: bool) {
        for o in self.ops.iter_mut() {
            match &mut o.what {
                What::EditRole { id: i, set } if *i == guild as u64 => {
                    if !whole {
                        set.clear();
                    } else if let Some(v) = set.get_mut("permissions") {
                        let taken = had & !id(v);
                        *v = json!((now & !taken).to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds the one call that puts channels in their place, when the plan's end has another order.
    pub fn sort_channels(&mut self, at: &Picture, by: Vec<usize>, first: [Option<u64>; 3]) {
        let [verify, golden, info] = first;
        let front = |mut l: Vec<u64>, f: &[Option<u64>]| {
            for &x in f.iter().rev().flatten() {
                if l.contains(&x) {
                    l.retain(|y| *y != x);
                    l.insert(0, x);
                }
            }
            l
        };
        let mut want = vec![
            (
                at.group(None, 2),
                front(at.group(None, 2), &[verify, golden]),
            ),
            (at.group(None, 0), front(at.group(None, 0), &[info])),
        ];
        if let Some(info) = info {
            let now = at.group(Some(info), 2);
            let mut l = now.clone();
            if let Some(g) = golden.filter(|g| l.contains(g)) {
                l.retain(|y| *y != g);
                l.push(g);
            }
            want.push((now, l));
        }
        let want: Vec<Vec<u64>> = want
            .into_iter()
            .filter(|(now, l)| now != l)
            .map(|(_, l)| l)
            .collect();
        if !want.is_empty() {
            self.ops.push(Op {
                what: What::SortChannels { want },
                by,
                late: true,
            });
        }
    }
}

/// How far a run is; kept in its row after every call.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub(crate) struct Progress {
    /// A planned id (as text) to the id Discord gave.
    pub ids: BTreeMap<String, String>,
    /// The changes done, by their place in the plan: null, or why Discord refused.
    pub done: BTreeMap<usize, Option<String>>,
    /// The settings are saved.
    pub saved: bool,
    /// When the run asked the bot to give the members' role to everyone here (unix seconds, the
    /// database's clock); 0 before.
    #[serde(default)]
    pub asked: i64,
    /// Verification went on, after its button was there.
    #[serde(default)]
    pub turned: bool,
    /// Nobody here loses a channel without the role, so nobody is given it.
    #[serde(default)]
    pub nobody: bool,
    /// Everyone here has the role, or why not: then no channel is hidden.
    #[serde(default)]
    pub here: Option<Result<(), String>>,
    /// The members Discord refused the role for a reason of their own.
    #[serde(default)]
    pub missed: u32,
    /// The members the pass left out because they came in a raid.
    #[serde(default)]
    pub raiders: u32,
    pub touched: crate::discord::Touched,
}

impl Progress {
    /// `v` with real ids. A value whose planned thing was not made goes back to what `was` says; in
    /// a list it goes out.
    pub fn real(&self, v: &Value, was: &Value) -> Value {
        match v {
            Value::String(s) if is_temp(s) => match self.ids.get(s) {
                Some(r) => json!(r),
                None => was.clone(),
            },
            Value::Array(a) => a
                .iter()
                .filter(|x| !self.lacks(x))
                .map(|x| self.real(x, &Value::Null))
                .collect(),
            Value::Object(o) => o
                .iter()
                .map(|(k, x)| (k.clone(), self.real(x, &was[k])))
                .collect::<Map<_, _>>()
                .into(),
            _ => v.clone(),
        }
    }

    /// Whether `v` names a planned thing that was not made.
    pub fn lacks(&self, v: &Value) -> bool {
        match v {
            Value::String(s) => is_temp(s) && !self.ids.contains_key(s),
            Value::Array(a) => a.iter().any(|x| self.lacks(x)),
            Value::Object(o) => o.values().any(|x| self.lacks(x)),
            _ => false,
        }
    }

    /// The real id of a planned one; None when it was not made.
    fn of(&self, i: u64) -> Option<u64> {
        match i >= TEMP {
            true => self.ids.get(&i.to_string())?.parse().ok(),
            false => Some(i),
        }
    }
}

/// Why a call did not work.
enum Bad {
    /// Discord refused this one; the others go on.
    No(String),
    /// Every other call would be refused too.
    All(String),
    /// The run must stop now ([`Pace::halt`]).
    Halt,
    /// It needs something that was not made, which is already said on its own step.
    Needs(String),
    /// Discord Onboarding shows the channel to new members, so Discord refuses to hide it.
    Shown,
}

const LOCKED: &str = "Brim locked it during the setup, and the unlock puts its old permissions back. Unlock it, then run setup again";
const SHOWN: &str = "Discord Onboarding shows it to new members, so it stays open to everyone. To close it, open Server Settings, then Onboarding, then Default Channels in Discord and take it out. Then run setup again";

/// Discord's refusal in plain words, by its status and its error code. Its raw answer goes to the log.
pub(crate) fn plain(status: u16, body: &Value) -> String {
    let full = body.to_string().contains("CHANNEL_PARENT_MAX_CHANNELS");
    match (body["code"].as_u64().unwrap_or(0), status) {
        (60003, _) => "this server asks for 2FA from everyone who manages it, and the Discord account that owns the bot has no 2FA. Turn on 2FA for that account".into(),
        _ if full => "the category is full. A category holds 50 channels at most, so move or delete some".into(),
        (30005, _) => "the server is full of roles. Discord allows 250, so delete some".into(),
        (30013, _) => "the server is full of channels. Discord allows 500, so delete some".into(),
        (50001 | 50013, _) | (_, 403) => "Brim lacks a permission for it, or the role is above Brim's role".into(),
        (_, 404) => "it was deleted in Discord meanwhile".into(),
        (_, 500..) => "Discord had a problem. Try again in a few minutes".into(),
        _ => "Discord did not accept it".into(),
    }
}

/// Sends a plan. `at` is the server as it is now; it follows each call.
pub(crate) struct Maker<'a> {
    pub st: &'a AppState,
    pub guild: i64,
    pub at: Picture,
    pub pace: Arc<Pace>,
    /// Planned roles without which a channel must not be shut: the members' roles.
    pub members: Vec<u64>,
    /// Set when this run goes on after a cut: a thing of the plan may be there with its id unsaved.
    pub look: bool,
}

/// How [`Maker::make`] ended.
#[derive(Debug, PartialEq)]
pub(crate) enum End {
    Done,
    Halted,
    /// Every call would be refused, for this reason.
    Refused(String),
}

impl Maker<'_> {
    /// Sends the open changes of the plan (`late`: those after the save). `keep` saves the progress
    /// after each and says whether the run still holds its row.
    pub async fn make<F: std::future::Future<Output = bool>>(
        &mut self,
        plan: &Changes,
        late: bool,
        p: &mut Progress,
        keep: impl Fn(&Progress) -> F,
    ) -> End {
        let mut followed = vec![];
        for (n, op) in plan.ops.iter().enumerate() {
            if op.late != late || p.done.contains_key(&n) {
                continue;
            }
            let out = match self.one(plan, op, p).await {
                Ok(sent) => {
                    if !sent && matches!(op.what, What::EditChannel { .. }) {
                        followed.push(op);
                    }
                    None
                }
                Err(Bad::Halt) => return End::Halted,
                Err(Bad::All(why)) => {
                    p.done.insert(n, Some(self.about(op, &why)));
                    keep(p).await;
                    return End::Refused(why);
                }
                Err(Bad::Shown) => Some(self.about(op, SHOWN)),
                Err(Bad::No(why)) => Some(self.about(op, &why)),
                Err(Bad::Needs(what)) => Some(self.about(op, &what)),
            };
            p.done.insert(n, out);
            p.touched = crate::discord::touched_now();
            if !keep(p).await {
                return End::Halted;
            }
        }
        if !followed.is_empty() {
            return self.check(plan, &followed, p).await;
        }
        End::Done
    }

    /// Channels that should have followed their category got no call of their own: one read shows
    /// whether they did, and the others get their call now.
    async fn check(&mut self, plan: &Changes, ops: &[&Op], p: &mut Progress) -> End {
        let path = format!("/guilds/{}/channels", self.guild);
        match self.st.discord.call(Method::GET, &path, None).await {
            Ok(l) => self.at.channels = list(&l).to_vec(),
            Err(e) if e.is::<Halted>() => return End::Halted,
            // Not read: nothing is known to be wrong.
            Err(_) => return End::Done,
        }
        for op in ops {
            match self.one(plan, op, p).await {
                Err(Bad::Halt) => return End::Halted,
                Err(Bad::All(why)) => return End::Refused(why),
                Err(e @ (Bad::Shown | Bad::No(_) | Bad::Needs(_))) => {
                    let why = match e {
                        Bad::No(why) | Bad::Needs(why) => why,
                        _ => SHOWN.into(),
                    };
                    let n = plan.ops.iter().position(|o| std::ptr::eq(o, *op));
                    p.done.insert(n.unwrap_or(0), Some(self.about(op, &why)));
                }
                Ok(_) => {}
            }
        }
        End::Done
    }

    /// What was not done, and why, for the step's result.
    fn about(&self, op: &Op, why: &str) -> String {
        let name = |b: &Value| b["name"].as_str().unwrap_or_default().to_string();
        let what = match &op.what {
            What::MakeRole { body, .. } => format!("The role {} was not made", name(body)),
            What::EditRole { id, .. } => format!(
                "The role {} was not changed",
                self.at.role(*id).map(name).unwrap_or_default()
            ),
            What::Wear { .. } => "Brim did not get its own colour".into(),
            What::SortRoles { .. } => "The roles were not put in order".into(),
            What::MakeChannel { body, .. } if body["type"] == CATEGORY => {
                format!("The category {} was not made", name(body))
            }
            What::MakeChannel { body, .. } => format!("The channel {} was not made", name(body)),
            What::EditChannel { name, .. } => format!("The channel {name} was not changed"),
            What::SortChannels { .. } => "The channels were not put in order".into(),
            What::Server { .. } => "Discord's own settings were not changed".into(),
            What::Delete { .. } => "An old channel was not deleted".into(),
        };
        format!("{what}: {}.", why.trim_end_matches('.'))
    }

    /// Does one change. False when it was there already and nothing was sent.
    async fn one(&mut self, plan: &Changes, op: &Op, p: &mut Progress) -> Result<bool, Bad> {
        let g = self.guild;
        match &op.what {
            What::MakeRole { temp, body } => {
                self.make_one(plan, *temp, "roles", body.clone(), p).await?;
            }
            What::MakeChannel { temp, body } => {
                let mut body = body.clone();
                let parent = id(&body["parent_id"]);
                if parent != 0 {
                    let at = p
                        .of(parent)
                        .ok_or_else(|| Bad::Needs("its category was not made".into()))?;
                    body["parent_id"] = json!(at.to_string());
                    // It starts with the overwrites of its category: members would see it.
                    let shut = |o: &Op| match &o.what {
                        What::EditChannel { id, allow, .. } => {
                            *id == at && !o.late && hides(allow, g as u64)
                        }
                        _ => false,
                    };
                    let mut ops = plan.ops.iter().enumerate().filter(|(_, o)| shut(o));
                    let refused = ops.any(|(n, _)| matches!(p.done.get(&n), Some(Some(_))));
                    if refused && body.get("permission_overwrites").is_none() {
                        return Err(Bad::Needs("its category could not be made private".into()));
                    }
                }
                if let Some(l) = body.get("permission_overwrites").map(|l| list(l).to_vec()) {
                    body["permission_overwrites"] = json!(self.real_rights(&l, p)?);
                }
                self.make_one(plan, *temp, "channels", body, p).await?;
            }
            What::EditRole { id, set } => {
                let now = self.at.role(*id);
                if now.is_some_and(|r| set.iter().all(|(k, v)| r.get(k) == Some(v))) {
                    return Ok(false);
                }
                let path = format!("/guilds/{g}/roles/{id}");
                self.send(Method::PATCH, &path, Some(json!(set))).await?;
            }
            What::Wear { role } => {
                let r = p
                    .of(*role)
                    .ok_or_else(|| Bad::Needs("it was not made".into()))?;
                if self.at.mine().contains(&r) {
                    return Ok(false);
                }
                let path = format!("/guilds/{g}/members/{}/roles/{r}", self.at.me);
                if let Err(e) = self.send(Method::PUT, &path, None).await {
                    // A role Brim does not wear is never used again: removed, so a retry makes no second.
                    if *role >= TEMP && !matches!(e, Bad::Halt) {
                        let _ = self
                            .send(Method::DELETE, &format!("/guilds/{g}/roles/{r}"), None)
                            .await;
                        p.ids.remove(&role.to_string());
                    }
                    return Err(e);
                }
            }
            What::SortRoles { want } => return self.sort_roles(want, p).await,
            What::EditChannel {
                id: c,
                set,
                allow,
                drop,
                ..
            } => {
                let now = self
                    .at
                    .channel(*c)
                    .ok_or_else(|| Bad::No(plain(404, &Value::Null)))?;
                let mut body = Map::new();
                for (k, v) in set {
                    let v = match v.as_str().filter(|s| is_temp(s)) {
                        Some(s) => json!(p
                            .ids
                            .get(s)
                            .ok_or_else(|| Bad::Needs("its category was not made".into()))?),
                        None => v.clone(),
                    };
                    if now.get(k) != Some(&v) {
                        body.insert(k.clone(), v);
                    }
                }
                let category = now["type"] == CATEGORY;
                let was = rights(&now["permission_overwrites"]);
                let mut all = was.clone();
                all.retain(|(who, _), _| !drop.contains(&who.to_string()));
                for o in self.real_rights(allow, p)? {
                    all.extend(rights(&json!([o])));
                }
                if all != was {
                    let l: Vec<Value> = all.into_iter().map(|(k, v)| overwrite(k, v)).collect();
                    body.insert("permission_overwrites".into(), json!(l));
                }
                if body.is_empty() {
                    return Ok(false);
                }
                if body.contains_key("permission_overwrites") && self.locked(*c).await {
                    return Err(Bad::No(LOCKED.into()));
                }
                let path = format!("/channels/{c}");
                let sent = self.send(Method::PATCH, &path, Some(json!(body))).await;
                if let Err(Bad::Shown) = sent {
                    // All but the part of @everyone, which keeps its View there: soon it has none
                    // on the server. A category is refused for a channel in it, which has its own turn.
                    let every = was.get(&(g as u64, false)).copied();
                    let every = match category {
                        true => every,
                        false => every.or(Some((0, 0))).map(|(a, d)| (a | VIEW, d & !VIEW)),
                    };
                    let mut l = list(&body["permission_overwrites"]).to_vec();
                    l.retain(|o| id(&o["id"]) != g as u64);
                    l.extend(every.map(|r| overwrite((g as u64, false), r)));
                    body.insert("permission_overwrites".into(), json!(l));
                    self.send(Method::PATCH, &path, Some(json!(body))).await?;
                }
                sent?;
            }
            What::SortChannels { want } => {
                let mut body = vec![];
                for l in want {
                    let l: Vec<u64> = l
                        .iter()
                        .filter_map(|c| p.of(*c))
                        .filter(|c| self.at.channel(*c).is_some())
                        .collect();
                    let mut now: Vec<(i64, u64)> = l
                        .iter()
                        .filter_map(|c| Some((num(&self.at.channel(*c)?["position"]), *c)))
                        .collect();
                    now.sort_unstable();
                    if now.iter().map(|x| x.1).ne(l.iter().copied()) {
                        body.extend(
                            l.iter()
                                .enumerate()
                                .map(|(i, c)| json!({"id": c.to_string(), "position": i})),
                        );
                    }
                }
                if body.is_empty() {
                    return Ok(false);
                }
                let path = format!("/guilds/{g}/channels");
                self.send(Method::PATCH, &path, Some(json!(body))).await?;
            }
            What::Server { set } => {
                if set.iter().all(|(k, v)| self.at.info.get(k) == Some(v)) {
                    return Ok(false);
                }
                self.send(Method::PATCH, &format!("/guilds/{g}"), Some(json!(set)))
                    .await?;
            }
            What::Delete { role, id } => {
                let (path, there) = match role {
                    true => (format!("/guilds/{g}/roles/{id}"), self.at.role(*id)),
                    false => (format!("/channels/{id}"), self.at.channel(*id)),
                };
                if there.is_none() {
                    return Ok(false);
                }
                self.send(Method::DELETE, &path, None).await?;
            }
        }
        Ok(true)
    }

    /// Whether a lock holds the overwrites of this channel, now or when they were read.
    async fn locked(&self, c: u64) -> bool {
        self.at.locked.contains(&c) || crate::channel_access::locked(self.st, c).await
    }

    /// Overwrites with real ids. One for a role that was not made is left out, but a channel that
    /// lets in members by a role that is not there would be shut for all: that one is not made.
    fn real_rights(&self, l: &[Value], p: &Progress) -> Result<Vec<Value>, Bad> {
        let mut out = vec![];
        for o in l {
            let i = id(&o["id"]);
            match p.of(i) {
                Some(r) => {
                    let mut o = o.clone();
                    o["id"] = json!(r.to_string());
                    out.push(o);
                }
                None if self.members.contains(&i) => {
                    return Err(Bad::Needs("the Member role was not made".into()))
                }
                None => {}
            }
        }
        Ok(out)
    }

    /// Makes a role or channel (`kind`), or takes the one this run made before it was cut.
    async fn make_one(
        &mut self,
        plan: &Changes,
        temp: u64,
        kind: &str,
        body: Value,
        p: &mut Progress,
    ) -> Result<(), Bad> {
        let path = format!("/guilds/{}/{kind}", self.guild);
        let mut found = match self.look {
            true => self.lost(plan, kind, &body, p),
            false => None,
        };
        let mut tries = 0;
        let new = loop {
            if let Some(i) = found {
                // Layout Guard must know it as made here too.
                crate::discord::made_before(&path, i);
                break i;
            }
            match self.try_send(Method::POST, &path, Some(body.clone())).await {
                Ok(v) if id(&v["id"]) != 0 => break id(&v["id"]),
                // No clear answer: it may be made. Look before trying again.
                Ok(_) | Err(None) if tries < RETRIES => {
                    self.rest(tries).await?;
                    tries += 1;
                    self.read(kind).await?;
                    found = self.lost(plan, kind, &body, p);
                }
                Ok(_) | Err(None) => return Err(Bad::No(plain(500, &Value::Null))),
                Err(Some(e)) => return Err(e),
            }
        };
        p.ids.insert(temp.to_string(), new.to_string());
        Ok(())
    }

    /// A thing with this name, type and category that was not there when the run began and that the
    /// run does not know: it was made just before the cut.
    fn lost(&self, plan: &Changes, kind: &str, body: &Value, p: &Progress) -> Option<u64> {
        let (l, had) = match kind {
            "roles" => (&self.at.roles, &plan.had_roles),
            _ => (&self.at.channels, &plan.had_channels),
        };
        let text = |v: &Value| v["name"].as_str().map(str::to_lowercase);
        l.iter()
            .filter(|x| text(x) == text(body))
            .filter(|x| match kind {
                // One that a person made at that moment has other permissions.
                "roles" => id(&x["permissions"]) == id(&body["permissions"]),
                _ => x["type"] == body["type"],
            })
            .filter(|x| id(&x["parent_id"]) == id(&body["parent_id"]))
            .map(|x| id(&x["id"]))
            .find(|i| !had.contains(i) && !p.ids.values().any(|v| *v == i.to_string()))
    }

    async fn read(&mut self, kind: &str) -> Result<(), Bad> {
        let path = format!("/guilds/{}/{kind}", self.guild);
        let v = self
            .try_send(Method::GET, &path, None)
            .await
            .map_err(|e| e.unwrap_or_else(|| Bad::No(plain(500, &Value::Null))))?;
        match kind {
            "roles" => self.at.roles = list(&v).to_vec(),
            _ => self.at.channels = list(&v).to_vec(),
        }
        Ok(())
    }

    async fn sort_roles(&mut self, want: &[u64], p: &Progress) -> Result<bool, Bad> {
        // Discord's own numbers now: a new role can have moved the others.
        self.read("roles").await?;
        let want: Vec<u64> = want
            .iter()
            .filter_map(|r| p.of(*r))
            .filter(|r| self.at.role(*r).is_some())
            .collect();
        let (raw, top) = (self.at.raw(), self.at.top());
        let Order::Send(l) = order(&raw, self.guild as u64, top, &want) else {
            return Ok(false);
        };
        let path = format!("/guilds/{}/roles", self.guild);
        let sent = self.send(Method::PATCH, &path, Some(order_body(&l))).await;
        sent.map(|_| true).map_err(|e| match e {
            Bad::No(why) if why == plain(403, &Value::Null) => {
                Bad::No(refused(self.at.mine_may()).into())
            }
            e => e,
        })
    }

    /// One call that may be sent again (all but the makers).
    async fn send(&mut self, m: Method, path: &str, body: Option<Value>) -> Result<Value, Bad> {
        let mut tries = 0;
        loop {
            match self.try_send(m.clone(), path, body.clone()).await {
                Ok(v) => return Ok(v),
                Err(Some(e)) => return Err(e),
                Err(None) if tries < RETRIES => {
                    self.rest(tries).await?;
                    tries += 1;
                }
                Err(None) => return Err(Bad::No(plain(500, &Value::Null))),
            }
        }
    }

    async fn rest(&self, tries: u32) -> Result<(), Bad> {
        let at = Instant::now() + REST * 3u32.pow(tries);
        self.pace.wait(at).await.map_err(|_| Bad::Halt)
    }

    /// One call. `Err(None)`: no clear answer (Discord down, the connection lost).
    async fn try_send(
        &mut self,
        m: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Option<Bad>> {
        let r = match self.st.discord.send(m.clone(), path, body.clone()).await {
            Ok(r) => r,
            Err(e) if e.is::<Halted>() => return Err(Some(Bad::Halt)),
            Err(e) => {
                tracing::warn!(guild = self.guild, %m, path, "setup: no answer: {e}");
                return Err(None);
            }
        };
        let status = r.status();
        let text = r.text().await.map_err(|_| None)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        if status.is_success() {
            if m == Method::POST {
                crate::discord::made_before(path, id(&v["id"]));
            }
            if m != Method::GET {
                self.follow(&m, path, body.unwrap_or_default(), &v);
            }
            return Ok(v);
        }
        tracing::warn!(guild = self.guild, %m, path, %status, "setup: Discord refused: {text}");
        let why = plain(status.as_u16(), &v);
        Err(match (v["code"].as_u64(), status.as_u16()) {
            (Some(60003), _) | (_, 401) => Some(Bad::All(why)),
            (Some(350003), _) => Some(Bad::Shown),
            (_, 500..) => None,
            _ => Some(Bad::No(why)),
        })
    }

    /// The picture after a call: Discord's rules, then what Discord answered.
    fn follow(&mut self, m: &Method, path: &str, body: Value, got: &Value) {
        let new = id(&got["id"]);
        self.at.write(m, path, &body, new);
        if new == 0 {
            return;
        }
        for x in self.at.roles.iter_mut().chain(&mut self.at.channels) {
            if id(&x["id"]) == new {
                *x = got.clone();
            }
        }
    }
}

/// How often a call with no clear answer is sent again, with a rest that grows threefold.
const RETRIES: u32 = 3;
const REST: Duration = match cfg!(test) {
    true => Duration::from_millis(20),
    false => Duration::from_secs(2),
};
