//! Reaction roles on Discord: the button's private list, the drop-down, real reactions, the
//! per-server queue that changes the roles, the catch-up after a restart, and the roles Brim holds
//! back from Discord's join questions until a member has verified. The rows, the pick rules
//! ([`store::plan`]) and the messages are in `brim_core::reaction_roles`; the dashboard posts the
//! menus.
use anyhow::Result;
use brim_core::{
    give_role::For,
    jobs,
    reaction_roles::{self as store, How, Menu, Post, Style},
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use twilight_http::request::channel::reaction::RequestReactionType;
use twilight_http::request::Method;
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{component::Component, Embed, EmojiReactionType, MessageFlags},
    gateway::payload::incoming::{ReactionAdd, ReactionRemove},
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
        Id,
    },
    util::Timestamp,
};

use crate::{
    app::{now_secs, App},
    giveaways::{button_emoji, ms, rendered},
    http_err,
};

/// Adds the reactions of a reaction menu and takes off those of emoji that left it. Payload
/// `{"post": id, "drop": [emoji, ...]}`.
pub const REACT_JOB: &str = brim_core::reaction_roles::POST_JOB;
/// Takes a role from everyone who holds it. Payload `{"role": id}`.
pub const STRIP_JOB: &str = "rr_strip";
/// Compares the reactions of a server's reaction menus with the roles Brim gave, and fixes the
/// difference. No payload.
pub const CATCHUP_JOB: &str = "rr_catchup";

/// One member may press again after this long; also the gap between two refusal DMs to them.
const COOLDOWN: Duration = Duration::from_secs(3);
/// Jobs waiting for one server. Above it Brim says it is busy: the queue would hold a press longer
/// than its answer lives (15 minutes).
const MAX_QUEUE: usize = 3_000;
/// Pause between two Discord calls of one server's queue. Bans and timeouts share the bucket.
const PACE: Duration = Duration::from_millis(200);
/// Refusal DMs of reactions one server may send in a minute.
const DMS_PER_MINUTE: u32 = 60;
/// A held-roles DM goes to one member at most this often.
const HELD_DM_SECS: i64 = 600;
/// Reactors one emoji's catch-up reads (Discord pages of 100); the rest is left alone.
const MAX_REACTORS: usize = 50_000;

// ---------------------------------------------------------------------------------------------
// Who may pick

enum Refuse {
    Verify,
    Paused,
    NotNow,
}

impl Refuse {
    fn key(&self) -> &'static str {
        match self {
            Refuse::Verify => "rr.verify_first",
            Refuse::Paused => "rr.paused",
            Refuse::NotNow => "rr.not_now",
        }
    }
}

/// The member's roles and times, as the press or the reaction carries them.
struct Who<'a> {
    user: Id<UserMarker>,
    bot: bool,
    roles: &'a [Id<RoleMarker>],
    joined: Option<Timestamp>,
    timeout: Option<Timestamp>,
}

/// Why this member may not pick now, in the order of the plan: verified first, then quarantine,
/// timeout and flags, then an attack (panic, lockdown or a join raid).
async fn gate(app: &App, gid: Id<GuildMarker>, w: &Who<'_>) -> Result<Option<Refuse>> {
    let f = crate::giveaways::facts(
        app,
        gid,
        w.user.get(),
        w.bot,
        w.roles,
        ms(w.joined),
        w.timeout,
    )
    .await?;
    if f.unverified {
        return Ok(Some(Refuse::Verify));
    }
    if f.quarantined || f.flagged || f.timed_out {
        return Ok(Some(Refuse::NotNow));
    }
    if crate::protecting::now(app, gid).await?.is_some() {
        return Ok(Some(Refuse::Paused));
    }
    Ok(None)
}

type Marks = Mutex<HashMap<(u64, u64), Instant>>;

/// True when this member did not act within the cooldown, and notes the time. The map stays small:
/// entries older than the cooldown go when it grows.
fn cooled(map: &Marks, gid: u64, user: u64) -> bool {
    let mut m = map.lock().unwrap();
    let now = Instant::now();
    if m.len() > 20_000 {
        m.retain(|_, t| now.duration_since(*t) < COOLDOWN);
    }
    match m.get(&(gid, user)) {
        Some(t) if now.duration_since(*t) < COOLDOWN => false,
        _ => {
            m.insert((gid, user), now);
            true
        }
    }
}

static PRESSED: LazyLock<Marks> = LazyLock::new(Default::default);
static TOLD: LazyLock<Marks> = LazyLock::new(Default::default);
/// Refusal DMs sent in the current minute, by server: (minute, count).
static DMS: LazyLock<Mutex<HashMap<u64, (i64, u32)>>> = LazyLock::new(Default::default);

fn dm_room(gid: u64) -> bool {
    let minute = now_secs() / 60;
    let mut m = DMS.lock().unwrap();
    if m.len() > 10_000 {
        m.retain(|_, (t, _)| *t == minute);
    }
    let e = m.entry(gid).or_insert((minute, 0));
    if e.0 != minute {
        *e = (minute, 0);
    }
    e.1 += 1;
    e.1 <= DMS_PER_MINUTE
}

// ---------------------------------------------------------------------------------------------
// The queue

/// What a member wants from a menu.
#[derive(Clone)]
enum Want {
    List(Vec<Id<RoleMarker>>),
    Toggle(Vec<Id<RoleMarker>>),
    Add(Id<RoleMarker>),
    Remove(Id<RoleMarker>),
}

/// Where the answer goes.
enum Answer {
    /// A private reply to edit: the interaction's token.
    Reply(String),
    /// A reaction or the catch-up: nobody to tell. `remove` is the reaction to take back when the
    /// pick fails.
    Quiet,
}

type Pressed = (Vec<Id<RoleMarker>>, Option<Timestamp>, Option<Timestamp>);

struct Job {
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    post: i64,
    menu: usize,
    want: Want,
    /// The member's roles, join time and timeout end as the press carried them; none (the
    /// catch-up): Brim reads the member. The join time names this stay: a Join Gate action of an
    /// earlier stay does not refuse the pick.
    have: Option<Pressed>,
    answer: Answer,
    /// A reaction on this message: a refused or replaced pick takes the reaction back.
    reaction: Option<(Id<ChannelMarker>, Id<MessageMarker>)>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// Members with a private answer waiting: one at a time each.
    waiting: HashSet<u64>,
    running: bool,
}

static QUEUES: LazyLock<Mutex<HashMap<u64, Queue>>> = LazyLock::new(Default::default);

/// Puts a job in its server's queue. The job comes back when the queue is full or the member has
/// a pick waiting.
#[allow(clippy::result_large_err)] // the refused job comes back to its caller, who retries it
fn push(app: &Arc<App>, job: Job) -> Result<(), Job> {
    let g = job.gid.get();
    let start = {
        let mut all = QUEUES.lock().unwrap();
        let q = all.entry(g).or_default();
        let reply = matches!(job.answer, Answer::Reply(_));
        if q.jobs.len() >= MAX_QUEUE || (reply && !q.waiting.insert(job.user.get())) {
            return Err(job);
        }
        q.jobs.push_back(job);
        !std::mem::replace(&mut q.running, true)
    };
    if start {
        crate::events::spawn_waited(worker(app.clone(), g));
    }
    Ok(())
}

async fn worker(app: Arc<App>, g: u64) {
    loop {
        let job = {
            let mut all = QUEUES.lock().unwrap();
            let Some(q) = all.get_mut(&g) else { return };
            match q.jobs.pop_front() {
                Some(j) => j,
                None => {
                    all.remove(&g);
                    return;
                }
            }
        };
        let (user, reply) = (job.user.get(), matches!(job.answer, Answer::Reply(_)));
        let token = match &job.answer {
            Answer::Reply(t) => Some(t.clone()),
            Answer::Quiet => None,
        };
        let out = match run(&app, &job).await {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!(?e, guild = g, "a reaction role pick failed");
                Done::Said("rr.failed")
            }
        };
        if let Some(q) = QUEUES.lock().unwrap().get_mut(&g).filter(|_| reply) {
            q.waiting.remove(&user);
        }
        if let Some(t) = token {
            let who = (job.user, None);
            crate::reply::WHO
                .scope(who, answer(&app, job.gid, &t, out))
                .await;
        }
    }
}

/// What a job did.
enum Done {
    /// A line of the `rr.` entries, with its variables.
    Said(&'static str),
    Limit(usize),
    Changed {
        added: Vec<Id<RoleMarker>>,
        removed: Vec<Id<RoleMarker>>,
        skipped: Vec<Id<RoleMarker>>,
    },
}

async fn answer(app: &App, gid: Id<GuildMarker>, token: &str, d: Done) {
    let (key, vars): (&str, Vec<(&str, String)>) = match d {
        Done::Said(k) => (k, vec![]),
        Done::Limit(n) => ("rr.limit", vec![("limit", n.to_string())]),
        Done::Changed {
            added,
            removed,
            skipped,
        } => {
            let list = |v: &[Id<RoleMarker>]| {
                v.iter()
                    .map(|r| format!("<@&{r}>"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut text = match (added.is_empty(), removed.is_empty()) {
                (false, false) => {
                    rendered(
                        app,
                        gid,
                        "rr.picked",
                        &[
                            ("roles_added", &list(&added)),
                            ("roles_taken", &list(&removed)),
                        ],
                    )
                    .await
                }
                (false, true) => {
                    rendered(app, gid, "rr.added", &[("roles_added", &list(&added))]).await
                }
                (true, false) => {
                    rendered(app, gid, "rr.removed", &[("roles_taken", &list(&removed))]).await
                }
                (true, true) => rendered(app, gid, "rr.nothing", &[]).await,
            };
            if !skipped.is_empty() {
                let (t, e) = rendered(app, gid, "rr.skipped", &[("roles", &list(&skipped))]).await;
                text.0 = [text.0, t]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                text.1.extend(e);
            }
            edit(app, token, text).await;
            return;
        }
    };
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    edit(app, token, rendered(app, gid, key, &vars).await).await;
}

async fn edit(app: &App, token: &str, (text, embeds): (String, Vec<Embed>)) {
    let r = app
        .http
        .interaction(app.me.cast())
        .update_response(token)
        .content(Some(text.as_str()).filter(|t| !t.is_empty()))
        .embeds(Some(&embeds))
        .components(Some(&[]))
        .await;
    // The token lives 15 minutes; a member who closed the message needs no answer.
    http_err::best_effort(r, "reaction roles answer");
}

/// Gives and takes the roles of one pick.
async fn run(app: &Arc<App>, j: &Job) -> Result<Done> {
    let (gid, g) = (j.gid, j.gid.get() as i64);
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.reaction_roles.enabled {
        return Ok(Done::Said("rr.off"));
    }
    let Some(post) = store::post(&app.pool, g, j.post).await? else {
        return Ok(Done::Said("rr.out_of_date"));
    };
    let Some(menu) = post.menus.0.get(j.menu) else {
        return Ok(Done::Said("rr.out_of_date"));
    };
    // Only a role Brim gave through a reaction goes with it: a refused reaction (taken back by Brim
    // itself) never gave one, and a role from another source stays. Read here, not at the event: a
    // pick still in the queue has given its role by now.
    if let Want::Remove(r) = j.want {
        let (u, r) = (j.user.get() as i64, r.get() as i64);
        if !store::has_pick(&app.pool, j.post, u, r).await? {
            return Ok(Done::Said("rr.nothing"));
        }
    }
    // The roles the press carried, or the member as Discord has them now. A reaction waits in the
    // queue (up to minutes in a flood): its member is read now, not as at the reaction.
    let (have, bot, joined, timeout): (
        Vec<Id<RoleMarker>>,
        bool,
        Option<Timestamp>,
        Option<Timestamp>,
    ) = match j.have.as_ref().filter(|_| j.reaction.is_none()) {
        Some((h, joined, timeout)) => (h.clone(), false, *joined, *timeout),
        None => match http_err::member(&app.http, gid, j.user).await? {
            Some(m) => (
                m.roles,
                m.user.bot,
                m.joined_at,
                m.communication_disabled_until,
            ),
            None => {
                // The catch-up saw no reaction of a member who left: the pick goes too.
                if let Want::Remove(r) = j.want {
                    store::unpick(&app.pool, j.post, j.user.get() as i64, r.get() as i64).await?;
                }
                return Ok(Done::Said("rr.nothing"));
            }
        },
    };
    if bot {
        return Ok(Done::Said("rr.nothing"));
    }
    // A press was checked when it came; the catch-up and a long wait are checked now. Taking a
    // role needs no check: it is always safe.
    if !matches!(j.want, Want::Remove(_)) {
        let w = Who {
            user: j.user,
            bot,
            roles: &have,
            joined,
            timeout,
        };
        if let Some(r) = gate(app, gid, &w).await? {
            take_back(app, j, menu, &[]).await;
            return Ok(Done::Said(r.key()));
        }
    }
    let held: HashSet<Id<RoleMarker>> = have.iter().copied().collect();
    let how = match &j.want {
        Want::List(p) => How::List(p),
        Want::Toggle(p) => How::Toggle(p),
        Want::Add(r) => How::Add(*r),
        Want::Remove(r) => How::Remove(*r),
    };
    let change = match store::plan(menu, &held, how) {
        Ok(c) => c,
        Err(store::Limit(n)) => {
            take_back(app, j, menu, &[]).await;
            return Ok(Done::Limit(n));
        }
    };
    let (ok, no, _) = crate::give_role::allowed(app, gid, &change.add, For::Menu).await?;
    let mut done = Done::Changed {
        added: vec![],
        removed: vec![],
        skipped: no.iter().map(|(r, _)| *r).collect(),
    };
    let Done::Changed { added, removed, .. } = &mut done else {
        unreachable!()
    };
    let u = j.user.get() as i64;
    // Reactions keep a record, so a restart can find what it missed. Each role is recorded at once:
    // a later role call can fail.
    let record = menu.style == Style::Reaction;
    for r in &ok {
        if change_role(app, gid, j.user, *r, true).await? {
            store::note_given(&app.pool, g, u, r.get() as i64, true).await?;
            if record {
                store::pick(&app.pool, j.post, g, u, r.get() as i64).await?;
            }
            added.push(*r);
        }
    }
    for r in &change.remove {
        if change_role(app, gid, j.user, *r, false).await? {
            store::note_given(&app.pool, g, u, r.get() as i64, false).await?;
            if record {
                store::unpick(&app.pool, j.post, u, r.get() as i64).await?;
            }
            removed.push(*r);
        }
    }
    if record {
        if let Want::Remove(r) = j.want {
            store::unpick(&app.pool, j.post, u, r.get() as i64).await?;
        }
        // A new pick of "One" takes the old reaction with its role; a refused one is taken back.
        let gone: Vec<_> = removed
            .iter()
            .copied()
            .chain(no.iter().map(|(r, _)| *r))
            .collect();
        if !gone.is_empty() {
            take_back(app, j, menu, &gone).await;
        }
    }
    if !added.is_empty() {
        brim_core::stats::spawn(
            &app.pool,
            g,
            "role_picked",
            "reaction_roles",
            added.len() as i64,
            None,
        );
    }
    Ok(done)
}

/// Takes the member's reaction for each of `roles` away (or the pick's own when `roles` is empty).
async fn take_back(app: &App, j: &Job, menu: &Menu, roles: &[Id<RoleMarker>]) {
    let Some((channel, message)) = j.reaction else {
        return;
    };
    let own = match j.want {
        Want::Add(r) => vec![r],
        _ => vec![],
    };
    let list: &[Id<RoleMarker>] = if roles.is_empty() { &own } else { roles };
    for r in list {
        let Some(item) = menu.items.iter().find(|i| i.role == *r) else {
            continue;
        };
        delete_reaction(
            app,
            channel,
            message,
            request_emoji(&item.emoji).as_ref(),
            j.user,
        )
        .await;
    }
}

/// One role call. False: nothing changed (the member left, or Discord says Brim may not).
async fn change_role(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    role: Id<RoleMarker>,
    give: bool,
) -> Result<bool> {
    match role_call(app, gid, user, role, give).await {
        Ok(()) => Ok(true),
        // The member left, or the role is gone, or Brim may not touch it.
        Err(e) if matches!(http_err::code(&e), Some(10007 | 10011 | 50001 | 50013)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Gives or takes one role, then waits [`PACE`].
async fn role_call(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    role: Id<RoleMarker>,
    give: bool,
) -> Result<()> {
    let r = if give {
        app.http
            .add_guild_member_role(gid, user, role)
            .await
            .map(drop)
    } else {
        app.http
            .remove_guild_member_role(gid, user, role)
            .await
            .map(drop)
    };
    tokio::time::sleep(PACE).await;
    Ok(r?)
}

// ---------------------------------------------------------------------------------------------
// Buttons and drop-downs

/// A private answer.
fn private(
    content: &str,
    embeds: Vec<Embed>,
    components: Vec<Component>,
    kind: InteractionResponseType,
) -> InteractionResponse {
    InteractionResponse {
        kind,
        data: Some(InteractionResponseData {
            content: Some(content.to_string()).filter(|t| !t.is_empty()),
            embeds: Some(embeds),
            components: Some(components),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    }
}

async fn said(app: &App, gid: Id<GuildMarker>, key: &str) -> InteractionResponse {
    let (t, e) = rendered(app, gid, key, &[]).await;
    private(
        &t,
        e,
        vec![],
        InteractionResponseType::ChannelMessageWithSource,
    )
}

/// Handles the post's button and drop-down and the private list. False for other interactions.
pub async fn handle(app: &Arc<App>, i: &Interaction) -> Result<bool> {
    let Some(InteractionData::MessageComponent(c)) = &i.data else {
        return Ok(false);
    };
    let Some(rest) = c.custom_id.strip_prefix("rr:") else {
        return Ok(false);
    };
    let (Some(gid), Some(member), Some(user)) = (i.guild_id, i.member.as_ref(), i.author()) else {
        return Ok(true);
    };
    let out = match press(app, i, gid, member, user, rest, &c.values).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(?e, %gid, "a reaction role press failed");
            let busy = e.chain().any(|c| {
                c.downcast_ref::<sqlx::Error>()
                    .is_some_and(|s| matches!(s, sqlx::Error::PoolTimedOut))
            });
            said(app, gid, if busy { "rr.busy" } else { "rr.failed" }).await
        }
    };
    app.http
        .interaction(app.me.cast())
        .create_response(i.id, &i.token, &out)
        .await?;
    Ok(true)
}

async fn press(
    app: &Arc<App>,
    i: &Interaction,
    gid: Id<GuildMarker>,
    member: &twilight_model::guild::PartialMember,
    user: &twilight_model::user::User,
    rest: &str,
    values: &[String],
) -> Result<InteractionResponse> {
    let parts: Vec<&str> = rest.split(':').collect();
    let num = |s: &str| s.parse::<usize>().ok();
    // The post's message: the one the button or drop-down sits on, or the one the list names.
    let (kind, message, menu_at) = match parts.as_slice() {
        ["o", n] => ("o", i.message.as_ref().map(|m| m.id.get()), num(n)),
        ["m", n] => ("m", i.message.as_ref().map(|m| m.id.get()), num(n)),
        ["l", m, n] => ("l", m.parse().ok(), num(n)),
        _ => return Ok(said(app, gid, "rr.out_of_date").await),
    };
    let (Some(message), Some(at)) = (message, menu_at) else {
        return Ok(said(app, gid, "rr.out_of_date").await);
    };
    // The list names its post's message: act only when the press came from that list.
    if !crate::reply::on_message(i, &format!("rr:{rest}")) {
        return Ok(said(app, gid, "rr.out_of_date").await);
    }
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.reaction_roles.enabled {
        return Ok(said(app, gid, "rr.off").await);
    }
    let Some(post) = store::at_message(&app.pool, gid.get() as i64, message as i64).await? else {
        return Ok(said(app, gid, "rr.out_of_date").await);
    };
    let style = match kind {
        "m" => Style::Menu,
        _ => Style::Button,
    };
    let Some(menu) = post.menus.0.get(at).filter(|m| m.style == style) else {
        return Ok(said(app, gid, "rr.out_of_date").await);
    };
    let who = Who {
        user: user.id,
        bot: user.bot,
        roles: &member.roles,
        joined: member.joined_at,
        timeout: member.communication_disabled_until,
    };
    if let Some(r) = gate(app, gid, &who).await? {
        return Ok(said(app, gid, r.key()).await);
    }
    // Opening the list changes nothing, so it has no cooldown; a change does.
    if kind != "o" && !cooled(&PRESSED, gid.get(), user.id.get()) {
        return Ok(said(app, gid, "rr.busy").await);
    }
    if kind == "o" {
        let held: HashSet<_> = member.roles.iter().copied().collect();
        let row: Component =
            serde_json::from_value(store::list_row(menu, at, message as i64, &held))?;
        let (t, e) = rendered(app, gid, "rr.list", &[]).await;
        return Ok(private(
            &t,
            e,
            vec![row],
            InteractionResponseType::ChannelMessageWithSource,
        ));
    }
    let picked: Vec<Id<RoleMarker>> = values
        .iter()
        .filter_map(|v| v.parse::<u64>().ok().and_then(Id::new_checked))
        .collect();
    let want = if kind == "l" {
        Want::List(picked)
    } else {
        Want::Toggle(picked)
    };
    let job = Job {
        gid,
        user: user.id,
        post: post.id,
        menu: at,
        want,
        have: Some((
            member.roles.clone(),
            member.joined_at,
            member.communication_disabled_until,
        )),
        answer: Answer::Reply(i.token.clone()),
        reaction: None,
    };
    if push(app, job).is_err() {
        return Ok(said(app, gid, "rr.busy").await);
    }
    let (t, e) = rendered(app, gid, "rr.saving", &[]).await;
    // The list is replaced by the answer; a drop-down gets a private answer of its own.
    let kind = if kind == "l" {
        InteractionResponseType::UpdateMessage
    } else {
        InteractionResponseType::ChannelMessageWithSource
    };
    Ok(private(&t, e, vec![], kind))
}

// ---------------------------------------------------------------------------------------------
// Reactions

fn request_emoji(s: &str) -> Option<Emoji> {
    Some(match button_emoji(s)? {
        EmojiReactionType::Unicode { name } => Emoji::Unicode(name),
        EmojiReactionType::Custom { id, name, .. } => Emoji::Custom(id, name.unwrap_or_default()),
    })
}

enum Emoji {
    Unicode(String),
    Custom(Id<twilight_model::id::marker::EmojiMarker>, String),
}

impl Emoji {
    fn as_request(&self) -> RequestReactionType<'_> {
        match self {
            Emoji::Unicode(n) => RequestReactionType::Unicode { name: n },
            Emoji::Custom(id, n) => RequestReactionType::Custom {
                id: *id,
                name: Some(n),
            },
        }
    }
}

fn same_emoji(a: &EmojiReactionType, b: &Emoji) -> bool {
    match (a, b) {
        (EmojiReactionType::Custom { id: x, .. }, Emoji::Custom(y, _)) => x == y,
        (EmojiReactionType::Unicode { name: x }, Emoji::Unicode(y)) => {
            x.trim_end_matches('\u{fe0f}') == y.trim_end_matches('\u{fe0f}')
        }
        _ => false,
    }
}

/// The messages of each server's reaction menus, and when they were read: a reaction on any other
/// message costs no database read.
type Seen = (HashSet<i64>, i64);
static MESSAGES: LazyLock<Mutex<HashMap<u64, Seen>>> = LazyLock::new(Default::default);
const MESSAGES_TTL_MS: i64 = 60_000;

fn created_ms(message: u64) -> i64 {
    ((message >> 22) + 1_420_070_400_000) as i64
}

/// The post whose reaction menu this message is.
async fn menu_post(
    app: &App,
    gid: Id<GuildMarker>,
    message: Id<MessageMarker>,
) -> Result<Option<Post>> {
    let now = crate::automod::now_ms();
    let known = {
        let m = MESSAGES.lock().unwrap();
        m.get(&gid.get())
            .map(|(set, at)| (set.contains(&(message.get() as i64)), *at))
    };
    let known = match known {
        // A message made after the last read may be a menu posted since.
        Some((hit, at))
            if now - at < MESSAGES_TTL_MS && (hit || created_ms(message.get()) < at - 5_000) =>
        {
            hit
        }
        _ => {
            let set = store::reaction_messages(&app.pool, gid.get() as i64).await?;
            let hit = set.contains(&(message.get() as i64));
            let mut m = MESSAGES.lock().unwrap();
            if m.len() > 50_000 {
                m.clear();
            }
            m.insert(gid.get(), (set, now));
            hit
        }
    };
    if !known {
        return Ok(None);
    }
    store::at_message(&app.pool, gid.get() as i64, message.get() as i64).await
}

/// A reaction was added. A pick of a reaction menu gives the role; a refused one is taken back.
pub async fn on_reaction_add(app: &Arc<App>, r: &ReactionAdd) -> Result<()> {
    let (Some(gid), Some(member)) = (r.guild_id, r.member.as_ref()) else {
        return Ok(());
    };
    if r.user_id == app.me || member.user.bot {
        return Ok(());
    }
    let Some((post, item)) = reaction_item(app, gid, r.message_id, &r.emoji).await? else {
        return Ok(());
    };
    let who = Who {
        user: r.user_id,
        bot: false,
        roles: &member.roles,
        joined: member.joined_at,
        timeout: member.communication_disabled_until,
    };
    let emoji = request_emoji(&item.emoji);
    if let Some(why) = gate(app, gid, &who).await? {
        delete_reaction(app, r.channel_id, r.message_id, emoji.as_ref(), r.user_id).await;
        // No DM during an attack: a raid would make thousands. Otherwise 1 per 3 seconds a member.
        if !matches!(why, Refuse::Paused)
            && cooled(&TOLD, gid.get(), r.user_id.get())
            && dm_room(gid.get())
        {
            crate::reply::dm_msg(app, Some(gid), r.user_id, why.key(), &[], &[]).await;
        }
        return Ok(());
    }
    let job = Job {
        gid,
        user: r.user_id,
        post: post.id,
        menu: 0,
        want: Want::Add(item.role),
        have: Some((
            member.roles.clone(),
            member.joined_at,
            member.communication_disabled_until,
        )),
        answer: Answer::Quiet,
        reaction: Some((r.channel_id, r.message_id)),
    };
    if push(app, job).is_err() {
        // Brim is busy: take the reaction back, so what members see is what they have.
        delete_reaction(app, r.channel_id, r.message_id, emoji.as_ref(), r.user_id).await;
    }
    Ok(())
}

async fn delete_reaction(
    app: &App,
    c: Id<ChannelMarker>,
    m: Id<MessageMarker>,
    e: Option<&Emoji>,
    u: Id<UserMarker>,
) {
    if let Some(e) = e {
        let e = e.as_request();
        http_err::best_effort(
            app.http.delete_reaction(c, m, &e, u).await,
            "reaction roles reaction",
        );
    }
}

/// A reaction was taken off: the role goes with it.
pub async fn on_reaction_remove(app: &Arc<App>, r: &ReactionRemove) -> Result<()> {
    let Some(gid) = r.guild_id else { return Ok(()) };
    if r.user_id == app.me {
        return Ok(());
    }
    let Some((post, item)) = reaction_item(app, gid, r.message_id, &r.emoji).await? else {
        return Ok(());
    };
    // Paused during an attack: the catch-up takes the role when it is over.
    if crate::protecting::now(app, gid).await?.is_some() {
        queue_catchup(app, gid.get() as i64, now_secs() + 600).await?;
        return Ok(());
    }
    let job = Job {
        gid,
        user: r.user_id,
        post: post.id,
        menu: 0,
        want: Want::Remove(item.role),
        have: Some((vec![item.role], None, None)),
        answer: Answer::Quiet,
        reaction: None,
    };
    if push(app, job).is_err() {
        queue_catchup(app, gid.get() as i64, now_secs() + 120).await?;
    }
    Ok(())
}

/// The post and role of a reaction on a reaction menu, if this one is.
async fn reaction_item(
    app: &Arc<App>,
    gid: Id<GuildMarker>,
    message: Id<MessageMarker>,
    emoji: &EmojiReactionType,
) -> Result<Option<(Post, store::Item)>> {
    if !app.cfg(gid.get()).await?.reaction_roles.enabled {
        return Ok(None);
    }
    let Some(post) = menu_post(app, gid, message).await? else {
        return Ok(None);
    };
    let Some(menu) = post.menus.0.first().filter(|m| m.style == Style::Reaction) else {
        return Ok(None);
    };
    let item = menu
        .items
        .iter()
        .find(|i| request_emoji(&i.emoji).is_some_and(|e| same_emoji(emoji, &e)))
        .cloned();
    Ok(item.map(|i| (post, i)))
}

/// The job `rr_react`: puts the reactions on a posted reaction menu (the same emoji again changes
/// nothing) and takes off those of roles that left it. With `edit` it writes the message first.
pub async fn react_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(id) = p["post"].as_i64() else {
        return Ok(());
    };
    let Some(post) = store::post(&app.pool, gid.get() as i64, id).await? else {
        return Ok(());
    };
    let (Some(c), Some(m)) = (post.channel_id, post.message_id) else {
        return Ok(());
    };
    if p["edit"] == true {
        let own = post.message.as_ref().map(|m| &m.0);
        let body = store::body(&app.pool, post.guild_id, own, &post.menus.0).await?;
        let path = format!("channels/{c}/messages/{m}");
        let sent = crate::channel_push::call(app, Method::Patch, path, Some(&body)).await;
        match sent {
            // Deleted, with its channel or alone: the Overview says so.
            Err(e) if http_err::gone_any(&e) => {
                return store::mark_gone(&app.pool, post.guild_id, &[m]).await;
            }
            Err(e) if http_err::refused(&e) => {
                tracing::warn!(?e, %gid, post = id, "editing a reaction roles post failed");
                return Ok(());
            }
            r => drop(r?),
        }
    }
    let (channel, message) = (Id::new(c as u64), Id::new(m as u64));
    for old in p["drop"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Some(e) = request_emoji(old) {
            let e = e.as_request();
            http_err::best_effort(
                app.http.delete_all_reaction(channel, message, &e).await,
                "reaction roles drop emoji",
            );
        }
    }
    let Some(menu) = post.menus.0.first().filter(|m| m.style == Style::Reaction) else {
        return Ok(());
    };
    for item in &menu.items {
        if let Some(e) = request_emoji(&item.emoji) {
            let e = e.as_request();
            if let Err(err) = app.http.create_reaction(channel, message, &e).await {
                let err = anyhow::Error::from(err);
                // The message or the emoji is gone: the Overview says so.
                if matches!(http_err::code(&err), Some(10003 | 10008 | 10014 | 50013)) {
                    return Ok(());
                }
                return Err(err);
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }
    Ok(())
}

/// The job `rr_catchup`: reads who reacted on each reaction menu of the server, and gives or takes
/// the roles the events missed (a restart, an attack pause). Reads slowly, a page at a time. After
/// each emoji it saves its place in the job (`post`, `item`), so a try after a failure goes on
/// from there.
pub async fn catchup_job(app: &Arc<App>, gid: Id<GuildMarker>, row: &jobs::Job) -> Result<()> {
    if crate::protecting::now(app, gid).await?.is_some() {
        queue_catchup(app, gid.get() as i64, now_secs() + 600).await?;
        return Ok(());
    }
    if !app.cfg(gid.get()).await?.reaction_roles.enabled {
        return Ok(());
    }
    let g = gid.get() as i64;
    let done = (row.payload["post"].as_i64(), row.payload["item"].as_u64());
    for post in store::reaction_posts(&app.pool, g).await? {
        if done.0.is_some_and(|p| post.id < p) {
            continue;
        }
        let (Some(c), Some(m)) = (post.channel_id, post.message_id) else {
            continue;
        };
        let (channel, message) = (Id::new(c as u64), Id::new(m as u64));
        let Some(menu) = post.menus.0.first().filter(|m| m.style == Style::Reaction) else {
            continue;
        };
        for (n, item) in menu.items.iter().enumerate() {
            if done.0 == Some(post.id) && done.1.is_some_and(|d| n as u64 <= d) {
                continue;
            }
            let place = json!({"post": post.id, "item": n});
            // A failed write only costs a longer redo.
            let save = || async {
                if let Err(e) = jobs::save_place(&app.pool, row.id, place.clone()).await {
                    tracing::warn!(?e, id = row.id, "saving the catch-up place failed");
                }
            };
            let Some(e) = request_emoji(&item.emoji) else {
                save().await;
                continue;
            };
            let Some(reactors) = reactors(app, channel, message, &e).await? else {
                // The message or the emoji is gone, and the reactions with it.
                store::forget_picks(&app.pool, post.id, Some(item.role.get() as i64)).await?;
                save().await;
                continue;
            };
            let role = item.role.get() as i64;
            let gave = store::picked(&app.pool, post.id, role).await?;
            let add: Vec<i64> = reactors
                .iter()
                .copied()
                .filter(|u| !gave.contains(u) && *u != app.me.get() as i64)
                .collect();
            // A list cut at the cap is not everyone: nobody is taken from on a partial list.
            let take: Vec<i64> = if reactors.len() >= MAX_REACTORS {
                vec![]
            } else {
                gave.iter()
                    .copied()
                    .filter(|u| !reactors.contains(u))
                    .collect()
            };
            for (users, want) in [(add, Want::Add(item.role)), (take, Want::Remove(item.role))] {
                for u in users {
                    let job = Job {
                        gid,
                        user: Id::new(u as u64),
                        post: post.id,
                        menu: 0,
                        want: want.clone(),
                        have: None,
                        answer: Answer::Quiet,
                        // Only an Add has a reaction on the message to take back.
                        reaction: matches!(want, Want::Add(_)).then_some((channel, message)),
                    };
                    // Wait for room: the queue is the one place that paces the role calls.
                    let mut job = job;
                    for _ in 0..600 {
                        match push(app, job) {
                            Ok(()) => break,
                            Err(back) => job = back,
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
            save().await;
        }
    }
    Ok(())
}

/// Queues a catch-up of the whole server. A pending one takes the new ask, so it starts again from
/// the first menu (`enqueue_once`): its saved place came from a pass that cannot have seen what
/// changed since.
async fn queue_catchup(app: &App, g: i64, at: i64) -> Result<()> {
    jobs::enqueue_once(&app.pool, g, CATCHUP_JOB, at).await
}

/// Everyone who reacted with `emoji`, a page of 100 at a time. None: the message or emoji is gone.
async fn reactors(
    app: &App,
    channel: Id<ChannelMarker>,
    message: Id<MessageMarker>,
    e: &Emoji,
) -> Result<Option<HashSet<i64>>> {
    let e = e.as_request();
    let mut out = HashSet::new();
    let mut after: Option<Id<UserMarker>> = None;
    loop {
        let req = app.http.reactions(channel, message, &e).limit(100);
        let page = match after {
            Some(a) => req.after(a).await,
            None => req.await,
        };
        let users = match page {
            Ok(r) => r.models().await?,
            Err(err) => {
                let err = anyhow::Error::from(err);
                if matches!(http_err::code(&err), Some(10003 | 10008 | 10014)) {
                    return Ok(None);
                }
                return Err(err);
            }
        };
        let n = users.len();
        out.extend(users.iter().map(|u| u.id.get() as i64));
        after = users.last().map(|u| u.id);
        if n < 100 || out.len() >= MAX_REACTORS {
            return Ok(Some(out));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Queues the catch-up of every server that has a reaction menu, a few seconds apart. Called once
/// the gateway is ready.
pub async fn on_ready(app: &App, shard: Option<twilight_model::gateway::ShardId>) -> Result<()> {
    let now = now_secs();
    for (n, g) in store::reaction_guilds(&app.pool)
        .await?
        .into_iter()
        .filter(|g| crate::welcome::on_shard(*g as u64, shard))
        .enumerate()
    {
        queue_catchup(app, g, now + 5 + 3 * n as i64).await?;
    }
    Ok(())
}

/// A saved config that turns Reaction roles on (`version`, as [`crate::settings::turned_on`] takes
/// it) queues the catch-up: the reactions of the time it was off were not acted on.
pub async fn on_saved(app: &App, gid: Id<GuildMarker>, version: Option<i32>) -> Result<()> {
    let on = "COALESCE((config->'reaction_roles'->>'enabled')::boolean, false)
        AND coalesce(config->'modules'->>'community', 'true') <> 'false'";
    if crate::settings::turned_on(app, gid, version, on).await? {
        queue_catchup(app, gid.get() as i64, now_secs()).await?;
    }
    Ok(())
}

/// A post was deleted in Discord: the Overview says so.
pub async fn on_message_delete(app: &App, gid: Id<GuildMarker>, messages: &[i64]) -> Result<()> {
    store::mark_gone(&app.pool, gid.get() as i64, messages).await
}

/// A member left. Their reaction picks stay with their reactions ([`store::forget_member`]).
pub async fn on_leave(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    store::forget_member(&app.pool, gid.get() as i64, user.get() as i64).await
}

// ---------------------------------------------------------------------------------------------
// Taking a role from its holders

/// The job `rr_strip`: takes a left-over role from the members a menu gave it to (never from
/// members who got it another way), one call at a time through the shared rate limiter. Each
/// member's row goes once the role is taken, so a retry goes on where it stopped. A member whom
/// Discord refuses keeps the row, and the job ends with that error.
pub async fn strip_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(role) = p["role"].as_u64().and_then(Id::<RoleMarker>::new_checked) else {
        return Ok(());
    };
    // Only a role that left the menus is stripped, and not one a menu offers again.
    let (g, r) = (gid.get() as i64, role.get() as i64);
    if store::offered(&app.pool, g).await?.contains(&r)
        || !store::dropped(&app.pool, g).await?.contains(&r)
    {
        return Ok(());
    }
    // The refused members keep their rows. They have the lowest ids left, so each read skips them.
    let (mut kept, mut taken, mut refused) = (0, false, None);
    'all: loop {
        let users = store::given_to(&app.pool, g, r, kept as i64 + 100).await?;
        if users.len() <= kept {
            break;
        }
        for &u in &users[kept..] {
            if let Some(user) = Id::new_checked(u as u64) {
                crate::antinuke::forget_saved_role(&app.pool, gid, Some(user), role).await?;
                match role_call(app, gid, user, role, false).await {
                    Ok(()) => taken = true,
                    // The member left, or the role is gone.
                    Err(e) if matches!(http_err::code(&e), Some(10007 | 10011)) => {}
                    Err(e) if matches!(http_err::code(&e), Some(50001 | 50013)) => {
                        refused = Some(e);
                        kept += 1;
                        // Refused for all: the role is above Brim, or Brim lost Manage Roles.
                        if !taken && kept >= STRIP_GIVES_UP {
                            break 'all;
                        }
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            store::note_given(&app.pool, g, u, r, false).await?;
        }
    }
    if let Some(e) = refused {
        return Err(e.context("taking the role from a member"));
    }
    store::forget_dropped(&app.pool, g, r).await?;
    Ok(())
}

/// Refusals with no member done, after which [`strip_job`] stops: more would be refused too.
const STRIP_GIVES_UP: usize = 10;

// ---------------------------------------------------------------------------------------------
// Roles from Discord's join questions

/// While Reaction roles is off and verification is on, roles a member gets from Discord's join
/// questions wait until they have verified: Brim takes them, keeps the list, tells the member
/// once in 10 minutes, and gives them back at verification ([`give_back`]). No punishment.
pub async fn hold_join_roles(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    bot: bool,
    roles: &[Id<RoleMarker>],
) -> Result<()> {
    if bot || roles.is_empty() {
        return Ok(());
    }
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if cfg.reaction_roles.enabled
        || !v.enabled
        || v.roles.is_empty()
        || roles.iter().any(|r| v.roles.contains(r))
    {
        return Ok(());
    }
    let g = gid.get() as i64;
    let from: Vec<i64> = sqlx::query_scalar(
        "SELECT role_id FROM unpermittable_roles WHERE guild_id = $1 AND source = $2",
    )
    .bind(g)
    .bind(brim_core::permits::FROM_ONBOARDING)
    .fetch_all(&app.pool)
    .await?;
    let hold: Vec<Id<RoleMarker>> = roles
        .iter()
        .copied()
        .filter(|r| from.contains(&(r.get() as i64)))
        .collect();
    if hold.is_empty() {
        return Ok(());
    }
    // A failed call must not lose the roles already taken: they are recorded first, the error comes after.
    let mut taken = vec![];
    let mut failed = None;
    for r in &hold {
        match change_role(app, gid, user, *r, false).await {
            Ok(true) => taken.push(r.get() as i64),
            Ok(false) => {}
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    if taken.is_empty() {
        return failed.map_or(Ok(()), Err);
    }
    // One row for the member; a second change adds to it. `asked_at` rate limits the DM.
    let asked: Option<bool> = sqlx::query_scalar(
        "INSERT INTO rr_held_roles (guild_id, user_id, roles, asked_at) VALUES ($1, $2, $3, now())
         ON CONFLICT (guild_id, user_id) DO UPDATE SET
           roles = ARRAY(SELECT DISTINCT unnest(rr_held_roles.roles || $3)),
           asked_at = CASE WHEN rr_held_roles.asked_at IS NULL OR rr_held_roles.asked_at < now() - make_interval(secs => $4)
                      THEN now() ELSE rr_held_roles.asked_at END
         RETURNING (asked_at > now() - interval '2 seconds')",
    )
    .bind(g)
    .bind(user.get() as i64)
    .bind(&taken)
    .bind(HELD_DM_SECS as f64)
    .fetch_one(&app.pool)
    .await?;
    if asked == Some(true) {
        crate::reply::dm_msg(app, Some(gid), user, "rr.held", &[], &[]).await;
    }
    failed.map_or(Ok(()), Err)
}

/// A member has verified: the roles Brim held come back (the ones Brim may still give).
pub async fn give_back(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    let g = gid.get() as i64;
    let held: Option<Vec<i64>> = sqlx::query_scalar(
        "DELETE FROM rr_held_roles WHERE guild_id = $1 AND user_id = $2 RETURNING roles",
    )
    .bind(g)
    .bind(user.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    let list: Vec<Id<RoleMarker>> = held
        .into_iter()
        .flatten()
        .filter_map(|r| Id::new_checked(r as u64))
        .collect();
    if list.is_empty() {
        return Ok(());
    }
    // A failed check or call must not lose the roles: they go back into the row for the next try.
    let (mut left, mut failed) = (vec![], None);
    let ok = match crate::give_role::allowed(app, gid, &list, For::Menu).await {
        Ok((ok, ..)) => ok,
        Err(e) => {
            left = list.iter().map(|r| r.get() as i64).collect();
            failed = Some(e);
            vec![]
        }
    };
    for r in ok {
        if failed.is_some() {
            left.push(r.get() as i64);
        } else if let Err(e) = change_role(app, gid, user, r, true).await {
            left.push(r.get() as i64);
            failed = Some(e);
        }
    }
    if !left.is_empty() {
        sqlx::query(
            "INSERT INTO rr_held_roles (guild_id, user_id, roles) VALUES ($1, $2, $3)
             ON CONFLICT (guild_id, user_id) DO UPDATE SET roles = ARRAY(SELECT DISTINCT unnest(rr_held_roles.roles || $3))",
        )
        .bind(g)
        .bind(user.get() as i64)
        .bind(&left)
        .execute(&app.pool)
        .await?;
    }
    failed.map_or(Ok(()), Err)
}

/// A member's roles changed or they joined: hold what the join questions gave.
pub async fn on_member_roles(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    bot: bool,
    roles: &[Id<RoleMarker>],
) {
    if let Err(e) = hold_join_roles(app, gid, user, bot, roles).await {
        tracing::warn!(?e, %gid, "holding the roles of the join questions failed");
    }
}

#[cfg(test)]
pub(crate) fn queue_len(g: u64) -> usize {
    QUEUES.lock().unwrap().get(&g).map_or(0, |q| q.jobs.len())
}

#[cfg(test)]
mod tests;
