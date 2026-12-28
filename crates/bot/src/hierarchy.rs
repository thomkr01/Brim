//! Per-guild owner, roles, channel parents and the bot's top role, so a hierarchy check costs one call.
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use twilight_model::{
    channel::{Channel, ChannelType},
    guild::{Role, RoleTags},
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

use brim_core::permits;

use crate::app::App;

const TTL: Duration = Duration::from_secs(300);
/// Per guild, bumped by each of its invalidations (under the `guilds` lock): a fill whose reads
/// raced one is not kept. One entry per guild that had an invalidation, so bounded by guild count.
static GENERATION: std::sync::Mutex<std::collections::BTreeMap<u64, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn generation(gid: Id<GuildMarker>) -> u64 {
    GENERATION
        .lock()
        .unwrap()
        .get(&gid.get())
        .copied()
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct GuildInfo {
    pub owner: Id<UserMarker>,
    pub roles: HashMap<Id<RoleMarker>, i64>,
    pub role_perms: HashMap<Id<RoleMarker>, u64>,
    /// Bot, booster and integration roles: Discord hands these out itself.
    pub managed: HashSet<Id<RoleMarker>>,
    /// The bots' own roles (a managed role with a bot behind it).
    pub bots: HashSet<Id<RoleMarker>>,
    /// Linked roles and server subscription or purchase roles: Discord gives them, so they carry
    /// no permit ([`App::sync_unpermittable`] stores them with Onboarding's).
    pub unpermittable: HashSet<Id<RoleMarker>>,
    /// Channel -> its category (threads are not listed).
    pub parents: HashMap<Id<ChannelMarker>, Id<ChannelMarker>>,
    /// Every channel but threads.
    pub channels: HashSet<Id<ChannelMarker>>,
    /// Age-restricted channels (threads follow their parent).
    pub nsfw: HashSet<Id<ChannelMarker>>,
    /// Voice and stage channels.
    pub voice: HashSet<Id<ChannelMarker>>,
    pub bot_top: i64,
    /// The server permissions of Brim itself.
    pub bot_perms: u64,
    pub(crate) fetched: Instant,
}

/// The roles with each position rewritten to its rank in Discord's order (ties broken by id), so
/// every compare and every position sent back follows the order Discord enforces.
pub fn ranked(gid: Id<GuildMarker>, mut roles: Vec<Role>) -> Vec<Role> {
    let rank = brim_core::roles::ranks(roles.iter().map(|r| (r.id.get(), r.position)), gid.get());
    for r in &mut roles {
        r.position = rank[&r.id.get()];
    }
    roles
}

/// Highest role position among `member_roles` (0 = @everyone only).
pub fn top_position(roles: &HashMap<Id<RoleMarker>, i64>, member_roles: &[Id<RoleMarker>]) -> i64 {
    member_roles
        .iter()
        .filter_map(|r| roles.get(r))
        .copied()
        .max()
        .unwrap_or(0)
}

impl GuildInfo {
    /// From the server's roles and channels as Discord sends them, and Brim's own roles.
    pub(crate) fn of(
        gid: Id<GuildMarker>,
        owner: Id<UserMarker>,
        roles: Vec<Role>,
        channels: &[Channel],
        mine: &[Id<RoleMarker>],
    ) -> Self {
        let all = ranked(gid, roles);
        let roles: HashMap<_, _> = all.iter().map(|r| (r.id, r.position)).collect();
        let role_ids = |of: &dyn Fn(&&Role) -> bool| all.iter().filter(of).map(|r| r.id).collect();
        let rooms = |of: &dyn Fn(&&Channel) -> bool| -> HashSet<_> {
            channels.iter().filter(of).map(|c| c.id).collect()
        };
        let handed_out = |t: &RoleTags| {
            t.guild_connections || t.available_for_purchase || t.subscription_listing_id.is_some()
        };
        use ChannelType::{GuildStageVoice, GuildVoice};
        Self {
            owner,
            bot_top: top_position(&roles, mine),
            bot_perms: all
                .iter()
                .filter(|r| r.id == gid.cast() || mine.contains(&r.id))
                .fold(0, |p, r| p | r.permissions.bits()),
            role_perms: all.iter().map(|r| (r.id, r.permissions.bits())).collect(),
            managed: role_ids(&|r| r.managed),
            bots: role_ids(&|r| r.tags.as_ref().is_some_and(|t| t.bot_id.is_some())),
            unpermittable: role_ids(&|r| r.tags.as_ref().is_some_and(handed_out)),
            parents: channels
                .iter()
                .filter_map(|c| Some((c.id, c.parent_id?)))
                .collect(),
            channels: rooms(&|_| true),
            nsfw: rooms(&|c| c.nsfw == Some(true)),
            voice: rooms(&|c| matches!(c.kind, GuildVoice | GuildStageVoice)),
            roles,
            fetched: Instant::now(),
        }
    }

    /// [`brim_core::roles::unfit`] for a role of this guild.
    pub fn unfit(&self, gid: Id<GuildMarker>, role: Id<RoleMarker>) -> Option<&'static str> {
        let rank = self.roles.get(&role).copied().unwrap_or(0);
        let managed = self.managed.contains(&role);
        brim_core::roles::unfit(gid.get(), role.get(), managed, rank, self.bot_top)
    }
}

impl App {
    /// From Brim's copy of the server ([`crate::live`]), so with no call to Discord.
    pub async fn guild_info(&self, gid: Id<GuildMarker>) -> Result<Arc<GuildInfo>> {
        crate::live::info(self, gid, self.read_info(gid)).await
    }

    /// Read from Discord, for a server with no copy. Cached for 5 minutes; gateway
    /// role/channel/guild/bot-member events call [`App::invalidate_guild`].
    pub(crate) async fn read_info(&self, gid: Id<GuildMarker>) -> Result<Arc<GuildInfo>> {
        if let Some(i) = self.guilds.lock().unwrap().get(&gid) {
            if i.fetched.elapsed() < TTL {
                return Ok(i.clone());
            }
        }
        let generation = generation(gid);
        let owner = self.http.guild(gid).await?.model().await?.owner_id;
        let roles = self.http.roles(gid).await?.models().await?;
        let channels = self.http.guild_channels(gid).await?.models().await?;
        let me = self.http.guild_member(gid, self.me).await?.model().await?;
        let info = Arc::new(GuildInfo::of(gid, owner, roles, &channels, &me.roles));
        let mut guilds = self.guilds.lock().unwrap();
        if self::generation(gid) == generation {
            guilds.insert(gid, info.clone());
        }
        Ok(info)
    }

    /// Q5 (owner decision 11-14), at GuildCreate and GuildUpdate: stores the roles Discord hands out by
    /// itself (linked, subscription and purchase roles, and Onboarding's), which carry no permit
    /// in any lookup, and logs once each such role that has a permit. A failed Onboarding read
    /// keeps the Onboarding roles stored before.
    pub async fn sync_unpermittable(&self, gid: Id<GuildMarker>) -> Result<()> {
        let g = gid.get() as i64;
        let tags: Vec<i64> = (self.guild_info(gid).await?.unpermittable.iter())
            .map(|r| r.get() as i64)
            .collect();
        permits::set_unpermittable(&self.pool, g, permits::FROM_TAGS, &tags).await?;
        let onboarding = match self.http.guild_onboarding(gid).await {
            Ok(r) => serde_json::from_slice(&r.bytes().await?)
                .map(|v| permits::onboarding_roles(&v))
                .map_err(anyhow::Error::from),
            // No Onboarding set up.
            Err(e) if crate::http_err::gone(&e) => Ok(vec![]),
            Err(e) => Err(e.into()),
        };
        if let Ok(ids) = &onboarding {
            permits::set_unpermittable(&self.pool, g, permits::FROM_ONBOARDING, ids).await?;
        }
        let held = permits::unreported_unpermittable(&self.pool, g).await?;
        if !held.is_empty() {
            let names: Vec<String> = held.iter().map(|r| format!("<@&{r}>")).collect();
            let log = brim_logging::overlay::security_log(
                "Anti Nuke",
                "log.anti_nuke.permit_on_handed_out_role",
                &[
                    ("alert", "**A permit is on a role Discord hands out**"),
                    ("roles", &names.join(", ")),
                ],
            );
            if let Err(e) =
                crate::events::send_log(self, gid.get(), brim_logging::LogKind::AntiNuke, log).await
            {
                tracing::warn!(?e, %gid, "ignored permit log failed");
            }
        }
        onboarding.map(drop)
    }

    pub fn invalidate_guild(&self, gid: Id<GuildMarker>) {
        self.forget_info(gid);
        crate::verify::given::invalidated(gid, None);
    }

    /// [`App::invalidate_guild`] for an event about one role or channel: Brim's own marked
    /// edit of it only softens the verification gate.
    pub fn invalidate_object(&self, gid: Id<GuildMarker>, object: u64) {
        self.forget_info(gid);
        crate::verify::given::invalidated(gid, Some(object));
    }

    /// What the last read of a server with no copy gave, while it holds.
    pub(crate) fn last_read(&self, gid: Id<GuildMarker>) -> Option<Arc<GuildInfo>> {
        self.guilds.lock().unwrap().get(&gid).cloned()
    }

    pub(crate) fn forget_info(&self, gid: Id<GuildMarker>) {
        let mut guilds = self.guilds.lock().unwrap();
        guilds.remove(&gid);
        let mut g = GENERATION.lock().unwrap();
        let n = g.entry(gid.get()).or_default();
        *n = n.wrapping_add(1);
    }

    /// Tests: a cached server with this owner, so no Discord call is needed for it.
    #[cfg(test)]
    pub fn seed_guild(&self, gid: Id<GuildMarker>, owner: Id<UserMarker>) {
        let info = GuildInfo {
            owner,
            roles: HashMap::new(),
            role_perms: HashMap::new(),
            managed: HashSet::new(),
            bots: Default::default(),
            unpermittable: HashSet::new(),
            parents: HashMap::new(),
            channels: HashSet::new(),
            nsfw: HashSet::new(),
            voice: HashSet::new(),
            bot_top: 0,
            bot_perms: 1 << 3,
            fetched: Instant::now(),
        };
        self.guilds.lock().unwrap().insert(gid, Arc::new(info));
    }

    /// The channel and category whitelists apply to: a thread's parent channel, and that
    /// channel's category.
    pub async fn channel_scope(
        &self,
        gid: Id<GuildMarker>,
        ch: Id<ChannelMarker>,
    ) -> Result<(Id<ChannelMarker>, Option<Id<ChannelMarker>>)> {
        let info = self.guild_info(gid).await?;
        let channel = if info.channels.contains(&ch) {
            ch
        } else {
            let known = self.thread_parents.lock().unwrap().get(&ch).copied();
            match known {
                Some(p) => p,
                None => {
                    let p = self.http.channel(ch).await?.model().await?.parent_id;
                    if let Some(p) = p {
                        self.note_thread(ch, p);
                    }
                    p.unwrap_or(ch)
                }
            }
        };
        Ok((channel, info.parents.get(&channel).copied()))
    }

    /// Remembers a thread's parent channel (from thread events or a fetch).
    pub fn note_thread(&self, thread: Id<ChannelMarker>, parent: Id<ChannelMarker>) {
        let mut m = self.thread_parents.lock().unwrap();
        // shortcut: past the cap everything is dropped and refetched once per thread.
        if m.len() > 50_000 {
            m.clear();
        }
        m.insert(thread, parent);
    }

    /// A channel's category as a gateway event shows it. A snapshot (`GuildCreate`, a new
    /// channel) sets the baseline; an update to another category is a move.
    pub fn note_category(&self, channel: u64, parent: Option<u64>, snapshot: bool) {
        let mut m = self.category_moves.lock().unwrap();
        // Past the cap only the entries with a move in the window stay: a delete can need those.
        // The baseline of an unmoved channel is cheap to lose; a later update then counts as a move.
        if m.len() > CATEGORY_CAP {
            prune_moves(&mut m, Instant::now());
        }
        let moved = moved(m.get(&channel), parent, snapshot, Instant::now());
        m.insert(channel, (parent, moved));
    }

    /// The channel came from outside `cats` (or from where nobody saw) in the last hour.
    pub fn moved_in(&self, channel: u64, cats: &[Id<ChannelMarker>]) -> bool {
        self.category_moves
            .lock()
            .unwrap()
            .get(&channel)
            .and_then(|e| e.1)
            .is_some_and(|(t, from)| {
                t.elapsed() < MOVE_WINDOW
                    && !from.is_some_and(|f| cats.iter().any(|c| c.get() == f))
            })
    }

    /// Remembers a created or deleted channel's category until its audit entry arrives.
    /// Channels without a category are noted too, so anti-nuke can tell "no category" from "not seen yet".
    pub fn note_parent(&self, c: &twilight_model::channel::Channel) {
        let mut m = self.channel_parents.lock().unwrap();
        // shortcut: entries whose audit entry never comes (anti-nuke off) pile up until this cap clears them all.
        if m.len() > 10_000 {
            m.clear();
        }
        m.insert(c.id.get(), c.parent_id.map(|p| p.get()));
    }
}

/// Entries kept in `category_moves` before the unmoved ones are dropped.
const CATEGORY_CAP: usize = 200_000;

/// Drops every entry with no move in the window.
fn prune_moves(m: &mut HashMap<u64, (Option<u64>, CategoryMove)>, now: Instant) {
    m.retain(|_, (_, mv)| mv.is_some_and(|(t, _)| now.duration_since(t) < MOVE_WINDOW));
}

/// How long a move into a category counts against it.
const MOVE_WINDOW: Duration = Duration::from_secs(3600);

/// The channel's first move in the last hour and the category it left: kept while the category
/// stays or the move is recent, none for a snapshot, now for another move (from an unseen place
/// with nothing seen before).
fn moved(
    prev: Option<&(Option<u64>, CategoryMove)>,
    parent: Option<u64>,
    snapshot: bool,
    now: Instant,
) -> CategoryMove {
    match prev {
        Some((old, m)) if *old == parent => *m,
        _ if snapshot => None,
        Some((_, Some((t, from)))) if now.duration_since(*t) < MOVE_WINDOW => Some((*t, *from)),
        Some((old, _)) => Some((now, *old)),
        None => Some((now, None)),
    }
}

/// When a channel moved category and the category it left.
pub(crate) type CategoryMove = Option<(Instant, Option<u64>)>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_into_another_category_is_remembered() {
        let t = Instant::now();
        assert_eq!(moved(None, Some(5), true, t), None, "new channel");
        assert_eq!(
            moved(Some(&(Some(4), None)), Some(5), false, t),
            Some((t, Some(4)))
        );
        assert_eq!(
            moved(Some(&(Some(5), None)), Some(5), false, t),
            None,
            "a rename"
        );
        assert_eq!(
            moved(None, Some(5), false, t),
            Some((t, None)),
            "no baseline"
        );
        // Outside, then ticket category 4, then 5: the first move, from outside, still counts.
        let first = Some((t, Some(1)));
        let later = t + Duration::from_secs(5);
        assert_eq!(moved(Some(&(Some(4), first)), Some(5), false, later), first);
        let old = t + MOVE_WINDOW;
        assert_eq!(
            moved(Some(&(Some(4), first)), Some(5), false, old),
            Some((old, Some(4)))
        );
    }

    #[test]
    fn past_the_cap_only_recent_moves_stay() {
        let t = Instant::now();
        let mut m = HashMap::new();
        m.insert(1, (Some(5), Some((t, Some(4)))));
        m.insert(2, (Some(5), None));
        prune_moves(&mut m, t + Duration::from_secs(10));
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), [1]);
        prune_moves(&mut m, t + MOVE_WINDOW);
        assert!(m.is_empty(), "a move older than the window goes too");
    }

    #[test]
    fn top_position_picks_highest_known_role() {
        let roles = HashMap::from([(Id::new(1), 3), (Id::new(2), 7)]);
        assert_eq!(top_position(&roles, &[Id::new(1), Id::new(2)]), 7);
        assert_eq!(top_position(&roles, &[Id::new(9)]), 0); // unknown role
        assert_eq!(top_position(&roles, &[]), 0);
    }
}
