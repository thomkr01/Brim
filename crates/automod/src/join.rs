//! Join gate, join-raid detection and verification mode selection.
use serde::{Deserialize, Serialize};

const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
const DAY_MS: i64 = 86_400_000;
/// Allowed minimum account age (`jg 3c` and the dashboard): 5 seconds to 100 days, in ms.
pub const MIN_AGE_MS: (i64, i64) = (5_000, 100 * DAY_MS);
/// Verification time limit: 0 would kick every joiner before they can press Verify.
pub const VERIFY_TIME_LIMIT_MS: (i64, i64) = (10_000, 7 * DAY_MS);
const HOUR_MS: i64 = 3_600_000;

/// Discord's undocumented "likely spammer" bit in `public_flags`; twilight's `UserFlags` drops it.
pub const SPAMMER_FLAG: u64 = 1 << 20;

pub fn account_created_ms(user_id: u64) -> i64 {
    (user_id >> 22) as i64 + DISCORD_EPOCH_MS
}

/// Ordered by severity; the gate applies the harshest action any filter asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(from = "ActionRepr")]
pub enum Action {
    Log,
    /// Sets the nick to "Moderated Nickname"; only the username filter offers it.
    Rename,
    Warn,
    /// Milliseconds, 0 for the default timeout. For the age filter this is replaced by the remaining time.
    Timeout(i64),
    Kick,
    Ban,
}

/// Also accepts a bare `"Timeout"` (what the dashboard select sends) as the default timeout.
#[derive(Deserialize)]
#[serde(untagged)]
enum ActionRepr {
    Name(ActionName),
    Timeout {
        #[serde(rename = "Timeout")]
        ms: i64,
    },
}

#[derive(Deserialize)]
enum ActionName {
    Log,
    Rename,
    Warn,
    Timeout,
    Kick,
    Ban,
}

/// The default timeout is written as a bare `"Timeout"`, the value the dashboard select shows;
/// `{"Timeout": 0}` matched no option there.
impl Serialize for Action {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let name = match *self {
            Self::Timeout(ms) if ms != 0 => {
                let mut m = s.serialize_map(Some(1))?;
                m.serialize_entry("Timeout", &ms)?;
                return m.end();
            }
            Self::Log => "Log",
            Self::Rename => "Rename",
            Self::Warn => "Warn",
            Self::Timeout(_) => "Timeout",
            Self::Kick => "Kick",
            Self::Ban => "Ban",
        };
        s.serialize_str(name)
    }
}

impl From<ActionRepr> for Action {
    fn from(r: ActionRepr) -> Self {
        match r {
            ActionRepr::Timeout { ms } => Self::Timeout(ms),
            ActionRepr::Name(n) => match n {
                ActionName::Log => Self::Log,
                ActionName::Rename => Self::Rename,
                ActionName::Warn => Self::Warn,
                ActionName::Timeout => Self::Timeout(0),
                ActionName::Kick => Self::Kick,
                ActionName::Ban => Self::Ban,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    NoAvatar,
    AccountAge,
    UnauthorizedBot,
    UnverifiedBot,
    InviteInName,
    Suspicious,
    UsernameFilter,
    SuspectedSpammer,
}

impl Filter {
    /// Trigger action for the card when none is saved.
    pub fn default_action(self) -> Action {
        match self {
            Filter::InviteInName => Action::Timeout(0),
            Filter::UsernameFilter => Action::Ban,
            _ => Action::Kick,
        }
    }

    /// The card name staff see in the Join Gate log and records.
    pub fn name(self) -> &'static str {
        match self {
            Filter::NoAvatar => "No Avatar",
            Filter::AccountAge => "Account Age",
            Filter::UnauthorizedBot => "Bot Addition",
            Filter::UnverifiedBot => "Unverified Bot",
            Filter::InviteInName => "Advertising Names",
            Filter::Suspicious => "Suspicious Account",
            Filter::UsernameFilter => "Username Filter",
            Filter::SuspectedSpammer => "Suspected Spammer",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GateCfg {
    pub enabled: bool,
    /// The gate only logs what it would do: nobody is punished.
    pub test_mode: bool,
    pub dm_punished: bool,
    #[serde(deserialize_with = "no_rename")]
    pub no_avatar: GateFilter,
    #[serde(deserialize_with = "no_rename")]
    pub account_age: GateFilter,
    pub min_age_days: u32,
    /// Minimum age in ms (`jg 3c`, seconds to days); wins over `min_age_days`.
    pub min_age_override_ms: Option<i64>,
    /// Tell a punished member the minimum age in the DM (`jg 3d`).
    pub expose_min_age: bool,
    #[serde(deserialize_with = "no_rename")]
    pub unauthorized_bot: GateFilter,
    #[serde(deserialize_with = "no_rename")]
    pub unverified_bot: GateFilter,
    #[serde(deserialize_with = "no_rename")]
    pub invite_in_name: GateFilter,
    #[serde(deserialize_with = "no_rename")]
    pub suspicious: GateFilter,
    pub username_filter: GateFilter,
    /// Discord's undocumented "likely spammer" user flag (bit 20).
    #[serde(deserialize_with = "no_rename")]
    pub spammer: GateFilter,
    /// Wildcard words, checked against the sanitized name; `*` is a wildcard, no `*` means "contains".
    pub username_terms: Vec<String>,
    /// Strict words: the whole name, case-insensitive.
    pub username_strict: Vec<String>,
    /// Also run the username filter when a member changes their name or nickname.
    pub username_post_join: bool,
    /// Act only when every enabled filter matches, with the harshest action.
    pub require_all: bool,
    /// Bots added by the owner or an Extra Owner skip the account filters (the bot filters still apply).
    pub exclude_trusted_bots: bool,
}

/// One Join Gate card: its status switch and trigger action (None: the card default).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "GateFilterRepr")]
pub struct GateFilter {
    pub enabled: bool,
    pub action: Option<Action>,
}

impl GateFilter {
    #[cfg(test)]
    pub fn on(action: Action) -> Self {
        Self {
            enabled: true,
            action: Some(action),
        }
    }

    /// The action to take, None while the filter is off.
    pub fn get(self, default: Action) -> Option<Action> {
        self.enabled.then(|| self.action.unwrap_or(default))
    }
}

fn time_limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    let (lo, hi) = VERIFY_TIME_LIMIT_MS;
    i64::deserialize(d).map(|v| v.clamp(lo, hi))
}

/// Renaming only fixes a name, so only the username filter may take Rename.
pub(crate) fn no_rename<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Into<Option<Action>> + Copy,
{
    let v = T::deserialize(d)?;
    if v.into() == Some(Action::Rename) {
        return Err(serde::de::Error::custom(
            "Rename is only for the username filter",
        ));
    }
    Ok(v)
}

impl From<GateFilter> for Option<Action> {
    fn from(f: GateFilter) -> Self {
        f.action
    }
}

/// Configs saved before the status switch stored the bare action, null meaning off.
#[derive(Deserialize)]
#[serde(untagged)]
enum GateFilterRepr {
    Old(Option<Action>),
    New {
        #[serde(default)]
        enabled: bool,
        #[serde(default)]
        action: Option<Action>,
    },
}

impl From<GateFilterRepr> for GateFilter {
    fn from(r: GateFilterRepr) -> Self {
        match r {
            GateFilterRepr::Old(action) => Self {
                enabled: action.is_some(),
                action,
            },
            GateFilterRepr::New { enabled, action } => Self { enabled, action },
        }
    }
}

impl Default for GateCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            test_mode: false,
            dm_punished: false,
            no_avatar: GateFilter::default(),
            account_age: GateFilter::default(),
            min_age_days: 5,
            min_age_override_ms: None,
            expose_min_age: true,
            unauthorized_bot: GateFilter::default(),
            unverified_bot: GateFilter::default(),
            invite_in_name: GateFilter::default(),
            suspicious: GateFilter::default(),
            username_filter: GateFilter::default(),
            spammer: GateFilter::default(),
            username_terms: vec![],
            username_strict: vec![],
            username_post_join: false,
            require_all: false,
            exclude_trusted_bots: false,
        }
    }
}

impl GateCfg {
    /// The configured minimum account age; also the "young account" limit of Suspicious while the age filter is off.
    /// Values saved before the limits existed are pulled inside [`MIN_AGE_MS`].
    pub fn min_age_ms(&self) -> i64 {
        self.min_age_override_ms
            .unwrap_or(i64::from(self.min_age_days) * DAY_MS)
            .clamp(MIN_AGE_MS.0, MIN_AGE_MS.1)
    }

    /// `names` holds one name per line (username, display name, nickname).
    pub fn name_matches(&self, names: &str) -> bool {
        names.lines().any(|name| {
            self.username_terms.iter().any(|t| term_matches(t, name))
                || self
                    .username_strict
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(name))
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Joiner<'a> {
    pub id: u64,
    /// Username and display name, one per line, already cured of lookalikes by the caller.
    pub name: &'a str,
    pub has_avatar: bool,
    pub is_bot: bool,
    pub bot_verified: bool,
    /// For bots: whoever added it is Owner/EO/TA or above the bot.
    pub added_by_authorized: bool,
    /// For bots: the audit log names the owner or an Extra Owner as the one who added it.
    pub added_by_owner: bool,
    /// The invite code the member joined with, when known.
    pub invite: Option<&'a str>,
    /// Discord flags the account as a likely spammer (read from the raw gateway frame).
    pub spammer: bool,
}

/// `*`-wildcard match, case-insensitive. A term without `*` matches as a substring.
pub fn term_matches(term: &str, name: &str) -> bool {
    let (term, name) = (term.to_lowercase(), name.to_lowercase());
    if !term.contains('*') {
        return name.contains(&term);
    }
    let parts: Vec<&str> = term.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || !name.ends_with(last) || name.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// Suspicious = default avatar, young account, username-filter match or Discord's spammer flag.
pub fn is_suspicious(j: &Joiner, cfg: &GateCfg, min_age_ms: i64, now: i64) -> bool {
    !j.has_avatar
        || now - account_created_ms(j.id) < min_age_ms
        || cfg.name_matches(j.name)
        || j.spammer
}

/// Filters that matched, with the action each wants.
pub fn gate(j: &Joiner, cfg: &GateCfg, now: i64) -> Vec<(Filter, Action)> {
    if !cfg.enabled {
        return vec![];
    }
    let age = now - account_created_ms(j.id);
    // The account filters (all but the two bot filters) leave out bots the owner vouched for.
    let account = !(cfg.exclude_trusted_bots && j.is_bot && j.added_by_owner);
    let mut enabled = 0;
    let mut hits = vec![];
    // "Require all" counts only the filters that can apply to this joiner: a person never
    // matches a bot filter, and a vouched bot skips the account filters.
    let mut check = |on: GateFilter, f: Filter, applies: bool, hit: bool| {
        if let Some(a) = on.get(f.default_action()).filter(|_| applies) {
            enabled += 1;
            if hit {
                hits.push((f, a));
            }
        }
    };
    check(cfg.no_avatar, Filter::NoAvatar, account, !j.has_avatar);
    let min = cfg.min_age_ms();
    check(
        cfg.account_age,
        Filter::AccountAge,
        account,
        age < min.max(5_000),
    );
    check(
        cfg.unauthorized_bot,
        Filter::UnauthorizedBot,
        j.is_bot,
        !j.added_by_authorized,
    );
    check(
        cfg.unverified_bot,
        Filter::UnverifiedBot,
        j.is_bot,
        !j.bot_verified,
    );
    check(
        cfg.invite_in_name,
        Filter::InviteInName,
        account,
        crate::filters::is_invite(j.name),
    );
    check(
        cfg.suspicious,
        Filter::Suspicious,
        account,
        is_suspicious(j, cfg, min, now),
    );
    check(
        cfg.username_filter,
        Filter::UsernameFilter,
        account,
        cfg.name_matches(j.name),
    );
    check(cfg.spammer, Filter::SuspectedSpammer, account, j.spammer);
    // Age timeouts only last for the remaining period.
    for h in &mut hits {
        if let (Filter::AccountAge, Action::Timeout(_)) = *h {
            h.1 = Action::Timeout(min - age);
        }
    }
    if cfg.require_all && hits.len() < enabled {
        hits.clear();
    }
    hits
}

pub fn harshest(hits: &[(Filter, Action)]) -> Option<Action> {
    hits.iter().map(|h| h.1).max()
}

// ---- Join raid ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StringOp {
    Exact,
    Exclude,
    Include,
    EndsWith,
}

/// Parse `=exact`, `!exclude`, `'include`, `$endswith`; a bare string is an include.
pub fn parse_pattern(p: &str) -> (StringOp, String) {
    let op = match p.chars().next() {
        Some('=') => StringOp::Exact,
        Some('!') => StringOp::Exclude,
        Some('\'') => StringOp::Include,
        Some('$') => StringOp::EndsWith,
        _ => return (StringOp::Include, p.to_lowercase()),
    };
    (op, p[1..].to_lowercase())
}

/// Missing fields take `RaidCfg::default`, so a first save that sets only a few of them works.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RaidCfg {
    #[serde(default)]
    pub enabled: bool,
    pub count: usize,
    pub span_ms: i64,
    /// Count only the accounts the raid can act on toward the trigger ([`RaidDetector::counted`]).
    pub suspicious_only: bool,
    /// How long the raid state stays active once triggered.
    pub active_ms: i64,
    pub string_patterns: Vec<String>,
    pub flag_younger_than_ms: Option<i64>,
    pub flag_no_avatar: bool,
    /// Flag accounts Discord marks as likely spammers.
    pub flag_spammer: bool,
    /// The ID flag switch. None in a config saved before the switch: then `id_flag_min` saved
    /// empty means off (see [`RaidCfg::id_min`]).
    #[serde(default)]
    pub id_flag: Option<bool>,
    /// Minimum accounts in one creation-time bucket to call it a bot farm; empty is the default 4.
    #[serde(default = "default_id_min")]
    pub id_flag_min: Option<usize>,
    #[serde(default)]
    pub id_granularity: IdGranularity,
    /// Accounts created this close to a bucket count toward its matches ("Margin: 1h").
    /// Old configs stored a bucket count under `id_margin`; it reads as a few ms, i.e. no margin.
    #[serde(default, alias = "id_margin")]
    pub id_margin_ms: i64,
    /// What happens to flagged raiders.
    #[serde(default = "default_raid_action", deserialize_with = "no_rename")]
    pub action: Action,
    /// Lock the server when a raid starts, until the raid's active time ends (`lock`).
    #[serde(default)]
    pub lock_on: bool,
    /// What the raid lock locks; None reads as [`RaidLock::Server`].
    #[serde(default)]
    pub lock: Option<RaidLock>,
    #[serde(default)]
    pub warned_roles: Vec<String>,
    /// The Voice Raid card: many members joining voice at once.
    #[serde(default)]
    pub voice: crate::voice::VoiceRaidCfg,
}

/// What a join raid locks. `JoinKick` and `JoinBan` lock only joins: new joiners are kicked or
/// banned and chat stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RaidLock {
    Server,
    Blind,
    Role,
    All,
    JoinKick,
    JoinBan,
}

impl RaidLock {
    pub fn kind(self) -> crate::lockdown::LockKind {
        use crate::lockdown::{JoinLock, LockKind};
        match self {
            RaidLock::Server => LockKind::Server,
            RaidLock::Blind => LockKind::Blind,
            RaidLock::Role => LockKind::Role,
            RaidLock::All => LockKind::All,
            RaidLock::JoinKick => LockKind::Join(JoinLock::Kick),
            RaidLock::JoinBan => LockKind::Join(JoinLock::Ban),
        }
    }
}

impl RaidCfg {
    /// The lock a raid takes, or None when its switch is off.
    pub fn lock_kind(&self) -> Option<crate::lockdown::LockKind> {
        self.lock_on
            .then(|| self.lock.unwrap_or(RaidLock::Server).kind())
    }
}

/// Bucket size for the ID flag. Adaptive starts at a day and narrows to an hour when one day
/// holds over half the window and the hour still finds nearly all that the day found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdGranularity {
    #[default]
    Adaptive,
    Hour,
    Day,
    Month,
}

fn default_id_min() -> Option<usize> {
    Some(4)
}

fn default_raid_action() -> Action {
    Action::Ban
}

impl RaidCfg {
    /// The minimum matches of the ID flag, None while it is off. With the switch saved, an empty
    /// number is the default 4. Without it (a config saved before the switch) the number alone
    /// decides: saved empty is off, left out is 4.
    pub fn id_min(&self) -> Option<usize> {
        match self.id_flag {
            Some(on) => on.then(|| self.id_flag_min.or(default_id_min()).unwrap_or(4)),
            None => self.id_flag_min,
        }
    }

    /// A flag is on, so a raid punishes the accounts it finds.
    fn flags(&self) -> bool {
        self.id_min().is_some()
            || !self.string_patterns.is_empty()
            || self.flag_younger_than_ms.is_some()
            || self.flag_no_avatar
            || self.flag_spammer
    }
}

impl Default for RaidCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            count: 10,
            span_ms: 3 * 60 * 60_000,
            suspicious_only: false,
            active_ms: 30 * 60_000,
            string_patterns: vec![],
            flag_younger_than_ms: None,
            flag_no_avatar: false,
            flag_spammer: false,
            id_flag: None,
            id_flag_min: default_id_min(),
            id_granularity: IdGranularity::Adaptive,
            id_margin_ms: 60 * 60_000,
            action: Action::Ban,
            lock_on: false,
            lock: None,
            warned_roles: vec![],
            voice: Default::default(),
        }
    }
}

#[derive(Debug, Clone)]
struct JoinRec {
    id: u64,
    at: i64,
    name: String,
    has_avatar: bool,
    suspicious: bool,
    spammer: bool,
    invite: Option<String>,
    /// The Raider List already acted on this joiner: counted, never punished by the raid.
    listed: bool,
    /// The join's own roles and bot flag; None once the member changed since (read again).
    roles: Option<(Vec<u64>, bool)>,
    /// This raid already returned the join in [`RaidOutcome::flagged`].
    returned: bool,
    /// The name matches the raid's name patterns ([`Patterns`]).
    named: bool,
}

/// The raid's name patterns, read once: with many patterns, reading them for every name of the
/// window took longer than the rest of the detector.
#[derive(Debug, Clone, Default)]
struct Patterns {
    raw: Vec<String>,
    read: Vec<(StringOp, String)>,
}

/// A raid as another detector knows it: when it started and ends (ms), and its code.
type Known = (i64, i64, String);

#[derive(Debug, Clone, Default)]
pub struct RaidDetector {
    joins: Vec<JoinRec>,
    patterns: Patterns,
    /// Of a detector for the joins of a gap ([`Self::for_gap`]): the joins seen live after them, not
    /// yet counted here.
    ahead: Vec<JoinRec>,
    /// Of a detector for the joins of a gap: the raid of the live one, from its start on.
    coming: Option<Known>,
    active_until: i64,
    /// When the current (or last) raid started; it names the raid in the raid log.
    pub started: i64,
    /// Public report code of the current raid, `<10 random>_<last 10 digits of the guild id>`.
    pub code: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct RaidOutcome {
    /// This join started the raid.
    pub triggered: bool,
    /// Accounts to punish now: every flagged join in the window that this raid did not return yet.
    pub flagged: Vec<u64>,
}

impl RaidDetector {
    /// A raid that was still running at restart; the joins that started it are gone but the
    /// algorithms keep flagging until `until_ms`.
    pub fn restored(started_ms: i64, until_ms: i64, code: String) -> Self {
        Self {
            started: started_ms,
            code,
            active_until: until_ms,
            ..Self::default()
        }
    }

    pub fn active(&self, now: i64) -> bool {
        now < self.active_until
    }

    /// When the current (or last) raid ends.
    pub fn until(&self) -> i64 {
        self.active_until
    }

    /// The detector for the joins made in a gap since `since` (Brim was offline or not connected):
    /// they are counted in their own time order, with the joins this live detector saw before the gap
    /// and after it, and they belong to its raid from the start of that raid.
    pub fn for_gap(&self, since: i64) -> Self {
        let (joins, ahead) = self.joins.iter().cloned().partition(|r| r.at <= since);
        Self {
            joins,
            ahead,
            coming: self.known(),
            ..Self::default()
        }
    }

    fn known(&self) -> Option<Known> {
        (self.active_until > 0).then(|| (self.started, self.active_until, self.code.clone()))
    }

    /// The live detector counted the join of `id`: the detector of a gap, which still works, counts
    /// it too, later and in its place.
    pub fn seen_live(&mut self, live: &Self, id: u64, triggered: bool, flagged: &[u64]) {
        if self.ahead.len() < MAX_JOINS {
            self.ahead
                .extend(live.joins.iter().find(|r| r.id == id).cloned());
        }
        self.returned(flagged);
        if triggered {
            self.coming = live.known();
        }
    }

    /// The detector of a gap counted `ids` and returned `flagged`: this live one knows those joins
    /// and the raid too, so the raid goes on here and nobody is returned twice.
    pub fn learn(&mut self, gap: &Self, ids: &[u64], flagged: &[u64]) {
        if gap.active_until > self.active_until {
            self.started = gap.started;
            self.active_until = gap.active_until;
            self.code = gap.code.clone();
        }
        for r in gap.joins.iter().filter(|r| ids.contains(&r.id)) {
            if self.joins.len() < MAX_JOINS && self.joins.iter().all(|l| l.id != r.id) {
                let at = self.joins.partition_point(|l| l.at <= r.at);
                self.joins.insert(at, r.clone());
            }
        }
        self.returned(flagged);
    }

    fn returned(&mut self, ids: &[u64]) {
        for r in self.joins.iter_mut().chain(&mut self.ahead) {
            r.returned |= ids.contains(&r.id);
        }
    }

    /// Counts the joins that were seen live up to `now`, in their own time.
    pub fn catch_up(&mut self, cfg: &RaidCfg, now: i64) -> RaidOutcome {
        let n = self.ahead.partition_point(|r| r.at <= now);
        let mut all = RaidOutcome::default();
        for r in self.ahead.drain(..n).collect::<Vec<_>>() {
            let out = self.count_in(r, cfg);
            all.triggered |= out.triggered;
            all.flagged.extend(out.flagged);
        }
        all
    }

    pub fn on_join(
        &mut self,
        j: &Joiner,
        suspicious: bool,
        cfg: &RaidCfg,
        now: i64,
    ) -> RaidOutcome {
        let mut all = self.catch_up(cfg, now);
        let out = self.count_in(
            JoinRec {
                id: j.id,
                at: now,
                name: j.name.lines().next().unwrap_or_default().to_lowercase(),
                has_avatar: j.has_avatar,
                suspicious,
                spammer: j.spammer,
                invite: j.invite.map(Into::into),
                listed: false,
                roles: None,
                returned: false,
                named: false,
            },
            cfg,
        );
        all.triggered |= out.triggered;
        all.flagged.extend(out.flagged);
        all
    }

    /// Counts one join at its time.
    fn count_in(&mut self, mut join: JoinRec, cfg: &RaidCfg) -> RaidOutcome {
        let now = join.at;
        if self.patterns.raw != cfg.string_patterns {
            self.patterns = Patterns::read(&cfg.string_patterns);
            for r in &mut self.joins {
                r.named = self.patterns.flag(&r.name);
            }
        }
        join.named = self.patterns.flag(&join.name);
        if self.coming.as_ref().is_some_and(|c| c.0 <= now) {
            self.enter();
        }
        // A raid that ended counts no join from before its end: the same joins would start it again.
        let ended = self.active_until;
        self.joins
            .retain(|r| now - r.at <= cfg.span_ms && (now < ended || r.at >= ended));
        // Bounds the analysis below (it runs on every join while a raid is active).
        if self.joins.len() >= MAX_JOINS {
            self.joins.drain(..self.joins.len() + 1 - MAX_JOINS);
        }
        // One record for each account: a member who comes back again and again is one joiner.
        join.listed |= self.listed(join.id);
        self.joins.retain(|r| r.id != join.id);
        self.joins.push(join);
        let mut triggered = !self.active(now) && self.counted(cfg, now) >= cfg.count;
        // The live detector found this raid, only later: it is one raid.
        let coming = self.coming.as_ref();
        if triggered && coming.is_some_and(|c| c.0 - now <= cfg.active_ms) {
            self.enter();
            triggered = false;
        } else if triggered {
            self.active_until = now + cfg.active_ms;
            self.started = now;
        }
        if !self.active(now) {
            return RaidOutcome::default();
        }
        // The first accounts of a new batch are found only once the batch shows.
        let found: std::collections::HashSet<u64> = self.flagged(cfg, now).into_iter().collect();
        let mut flagged = vec![];
        for r in self.joins.iter_mut() {
            if !r.returned && found.contains(&r.id) {
                r.returned = true;
                flagged.push(r.id);
            }
        }
        RaidOutcome { triggered, flagged }
    }

    /// The live detector's raid is on from here.
    fn enter(&mut self) {
        if let Some((started, until, code)) = self.coming.take() {
            self.started = started;
            self.active_until = until;
            self.code = code;
        }
    }

    /// The (cured, lowercased) name of a joiner still in the window.
    pub fn name_of(&self, id: u64) -> Option<&str> {
        self.joins
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.name.as_str())
    }

    /// Notes what was learned about a joiner after detection: the Raider List acted on them
    /// (`listed`), or the invite they used (looked up after detection).
    pub fn note(&mut self, id: u64, listed: bool, invite: Option<&str>) {
        for r in self.joins.iter_mut().filter(|r| r.id == id) {
            r.listed |= listed;
            if let Some(i) = invite {
                r.invite = Some(i.into());
            }
        }
    }

    /// Keeps the join's roles and bot flag, so the raid's trigger reads an earlier joiner's level
    /// with no member fetch. None forgets them (a member update since the join).
    pub fn set_roles(&mut self, id: u64, roles: Option<(Vec<u64>, bool)>) {
        let all = self.joins.iter_mut().chain(&mut self.ahead);
        for r in all.filter(|r| r.id == id) {
            r.roles = roles.clone();
        }
    }

    /// The roles and bot flag kept from the join, if still known.
    pub fn roles_of(&self, id: u64) -> Option<(Vec<u64>, bool)> {
        self.joins
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.roles.clone())
    }

    /// True when the Raider List already acted on this joiner.
    pub fn listed(&self, id: u64) -> bool {
        self.joins.iter().any(|r| r.id == id && r.listed)
    }

    /// The invite a joiner still in the window used.
    pub fn invite_of(&self, id: u64) -> Option<&str> {
        self.joins
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.invite.as_deref())
    }

    /// The joins that count towards the minimum trigger. With `suspicious_only`: the accounts the
    /// flags find ([`Self::flagged`], who the raid then punishes). An account that only looks
    /// suspicious counts when the raid can do something about it: it locks the server, or no flag
    /// is on and it is an alarm for staff.
    fn counted(&self, cfg: &RaidCfg, now: i64) -> usize {
        // The flags are looked at only when they can decide it.
        if !cfg.suspicious_only || self.joins.len() < cfg.count {
            return self.joins.len();
        }
        let flagged: std::collections::HashSet<u64> = self.flagged(cfg, now).into_iter().collect();
        let suspicious = cfg.lock_on || !cfg.flags();
        let counts = |r: &&JoinRec| (suspicious && r.suspicious) || flagged.contains(&r.id);
        self.joins.iter().filter(counts).count()
    }

    /// Accounts in the window that any enabled algorithm flags.
    fn flagged(&self, cfg: &RaidCfg, now: i64) -> Vec<u64> {
        let farm = cfg
            .id_min()
            .map(|min| self.farm_ids(min, cfg.id_granularity, cfg.id_margin_ms));
        self.joins
            .iter()
            .filter(|r| {
                r.named
                    || cfg
                        .flag_younger_than_ms
                        .is_some_and(|y| now - account_created_ms(r.id) < y)
                    || (cfg.flag_no_avatar && !r.has_avatar)
                    || (cfg.flag_spammer && r.spammer)
                    || farm.as_ref().is_some_and(|f| f.contains(&r.id))
            })
            .map(|r| r.id)
            .collect()
    }

    /// ID flag: bucket joiners by account creation time; a bucket plus the buckets within `margin_ms`
    /// on each side holding at least `min` accounts, plus [`FARM_SHARE`] of the window, is a bot farm.
    /// Linear in the window: it runs under the raid lock every server shares, on every join of an
    /// active raid, and of any window that is long enough while only suspicious accounts count.
    fn farm_ids(
        &self,
        min: usize,
        by: IdGranularity,
        margin_ms: i64,
    ) -> std::collections::HashSet<u64> {
        let min = min + self.joins.len() * FARM_SHARE / 100;
        let group = |size| self.group_ids(min, size, margin_ms);
        let day = match by {
            IdGranularity::Hour => return group(HOUR_MS).0,
            IdGranularity::Month => return group(30 * DAY_MS).0,
            IdGranularity::Day | IdGranularity::Adaptive => group(DAY_MS),
        };
        if by == IdGranularity::Adaptive && day.1 * 2 > self.joins.len() {
            let hour = group(HOUR_MS).0;
            if hour.len() * 100 > day.0.len() * NARROW_OVER {
                return hour;
            }
        }
        day.0
    }

    /// The accounts made in groups of at least `min`, by buckets of `size` ms with the margin on
    /// each side, and the joins in the fullest bucket.
    fn group_ids(
        &self,
        min: usize,
        size: i64,
        margin_ms: i64,
    ) -> (std::collections::HashSet<u64>, usize) {
        let made = |r: &JoinRec| account_created_ms(r.id);
        let first = self.joins.iter().map(made).min().unwrap_or_default();
        let last = self.joins.iter().map(made).max().unwrap_or_default();
        // The accounts of each bucket, from the oldest account in the window to the youngest.
        let mut counts = vec![0usize; (last / size - first / size + 1) as usize];
        for r in &self.joins {
            counts[(made(r) / size - first / size) as usize] += 1;
        }
        let fullest = counts.iter().copied().max().unwrap_or_default();
        let margin = ((margin_ms.max(0) + size - 1) / size) as usize;
        // Running sums give the count within the margin at once, whatever the margin.
        let mut sum = 0;
        for n in &mut counts {
            sum += *n;
            *n = sum;
        }
        let ids = self
            .joins
            .iter()
            .filter(|r| {
                let b = (made(r) / size - first / size) as usize;
                let below = b.checked_sub(margin + 1).map_or(0, |i| counts[i]);
                counts[b.saturating_add(margin).min(counts.len() - 1)] - below >= min
            })
            .map(|r| r.id)
            .collect();
        (ids, fullest)
    }
}

/// Percent of the joins in the window an ID flag group must hold on top of its minimum: on a busy
/// server some young accounts were always made on the same days. The highest value that still finds
/// 12 accounts among 100 other joins.
const FARM_SHARE: usize = 8;

/// Adaptive narrows to the hour only when the hour still finds more than this percent of the accounts
/// that the day found: narrowing spares an honest account made on the same day as a farm, but a farm
/// made over many hours falls apart by the hour. Of 10 accounts it may lose none (the raid would not
/// count 10 any more), of 11 to 20 one.
const NARROW_OVER: usize = 90;

/// Most joins the detector keeps in its window.
const MAX_JOINS: usize = 5000;

impl Patterns {
    fn read(raw: &[String]) -> Self {
        Self {
            raw: raw.to_vec(),
            read: raw.iter().map(|p| parse_pattern(p)).collect(),
        }
    }

    /// Include/Exact/EndsWith patterns flag; any matching Exclude pattern vetoes.
    fn flag(&self, name: &str) -> bool {
        let mut flagged = false;
        for (op, s) in &self.read {
            let hit = match op {
                StringOp::Exact => name == s,
                StringOp::Include | StringOp::Exclude => name.contains(s),
                StringOp::EndsWith => name.ends_with(s),
            };
            if *op == StringOp::Exclude {
                if hit {
                    return false;
                }
            } else {
                flagged |= hit;
            }
        }
        flagged
    }
}

// ---- Verification ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifyMode {
    Button,
    Captcha,
    SimpleCaptcha,
    Dm,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifyTarget {
    Everyone,
    SuspiciousOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailAction {
    Nothing,
    Kick,
    Ban,
    Quarantine,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyCfg {
    pub mode: VerifyMode,
    pub target: VerifyTarget,
    /// Pulled inside `VERIFY_TIME_LIMIT_MS` on read: a value saved before the range still works.
    #[serde(deserialize_with = "time_limit")]
    pub time_limit_ms: i64,
    pub on_fail: FailAction,
    /// Legacy: quarantine every joiner until they verify.
    pub quarantine_on_join: bool,
    /// On a pass the member's roles are replaced by the verification roles instead of added to.
    pub replace_roles: bool,
    /// Helpful notes next to the captcha.
    pub show_notes: bool,
    /// Send a new captcha image every this many ms while a member is solving one (`v 12`); None is off.
    pub regen_ms: Option<i64>,
    pub captcha: CaptchaCfg,
    /// Kick, ban and quarantine at the time limit write a reason into the audit log (`v 14`).
    pub audit_reason: bool,
    /// Web mode refuses Tor, VPN and proxy addresses (`v 15`). The dashboard does the check.
    pub block_vpn: bool,
    /// With `block_vpn`, hosting/datacenter networks are refused too (`v 16`).
    pub block_hosting: bool,
    /// Web mode compares new members with the members of the server (the alt account finder). Off
    /// by default; the dashboard's verify page and the hourly prune read the same default.
    pub alt_finder: bool,
    /// The finder also compares a random id the verify page keeps in the browser. On by default.
    pub alt_browser: bool,
    /// What the alt account finder does on a match (Log only by default).
    pub alt_action: AltAction,
    /// The action also hits the matched member, not only the new account.
    pub alt_both: bool,
    /// On a match with a member this server banned (likely ban evasion); unset is `alt_action`.
    #[serde(deserialize_with = "unset_or")]
    pub alt_ban_action: Option<AltAction>,
}

/// A choice the dashboard left empty ("" or null) is unset; anything else must be a valid choice.
fn unset_or<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    if v.is_null() || v == "" {
        return Ok(None);
    }
    serde_json::from_value(v)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// The alt account finder's action on a match. Timeout uses the Join Gate's timeout length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AltAction {
    #[default]
    Log,
    /// No roles until staff let the member in with /verify (the new account only).
    Hold,
    Timeout,
    Kick,
    Ban,
}

impl AltAction {
    pub const NAMES: [&str; 5] = ["Log", "Hold", "Timeout", "Kick", "Ban"];

    /// The Join Gate action that carries it out; None for Log and Hold, which punish no one.
    pub fn punish(self) -> Option<Action> {
        match self {
            Self::Log | Self::Hold => None,
            Self::Timeout => Some(Action::Timeout(0)),
            Self::Kick => Some(Action::Kick),
            Self::Ban => Some(Action::Ban),
        }
    }
}

/// Web verification only works with action Nothing and at least one verified/main role (roles fall back to
/// the lockdown main roles). A missing action is the default, Kick. Takes the whole guild config; Some is
/// the refusal text.
pub fn web_mode_error(cfg: &serde_json::Value) -> Option<&'static str> {
    let v = &cfg["verification"];
    if v["enabled"] != true || v["mode"] != "Web" {
        return None;
    }
    if v["on_fail"].as_str() != Some("Nothing") {
        return Some("Web verification requires the Action to be set to Nothing.");
    }
    verify_roles_of(cfg)
        .is_empty()
        .then_some("Web verification requires at least one verified or main role.")
}

/// The roles verification gives: its own list, else the lockdown main roles. The one rule for the
/// bot, the settings save and the web verification page.
pub fn verify_roles<'a, T>(own: &'a [T], main: &'a [T]) -> &'a [T] {
    if own.is_empty() {
        main
    } else {
        own
    }
}

/// [`verify_roles`] of a whole stored guild config.
pub fn verify_roles_of(cfg: &serde_json::Value) -> &[serde_json::Value] {
    fn list(v: &serde_json::Value) -> &[serde_json::Value] {
        v.as_array().map_or(&[], Vec::as_slice)
    }
    verify_roles(
        list(&cfg["verification"]["roles"]),
        list(&cfg["lockdown"]["main_roles"]),
    )
}

/// The image captcha's look.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptchaCfg {
    pub width: u32,
    pub height: u32,
    /// Pixels; 40 is the image library's own size, others scale the text.
    pub font_size: u32,
    /// `#rrggbb`.
    pub font_color: String,
    pub length: u32,
    /// A line in the font colour traced through the characters, left to right.
    pub trace: bool,
    /// A decoy character behind each answer character.
    pub mixed: bool,
    /// Small decoy characters spread around to trick scripts.
    pub spread: bool,
    /// `#rrggbb` of the noise and dots.
    pub decoy_color: String,
    /// Which characters the answer uses.
    pub charset: Charset,
}

/// Captcha answer characters, stored as the names the dashboard shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Charset {
    #[default]
    #[serde(rename = "AZ")]
    Upper,
    #[serde(rename = "az")]
    Lower,
    #[serde(rename = "az09")]
    LowerDigits,
    #[serde(rename = "azAZ09")]
    Mixed,
    #[serde(rename = "az09!$#.:;")]
    LowerDigitsSymbols,
}

impl Charset {
    pub const NAMES: [&str; 5] = ["AZ", "az", "az09", "azAZ09", "az09!$#.:;"];

    pub fn allows(self, c: char) -> bool {
        match self {
            Self::Upper => c.is_ascii_uppercase(),
            Self::Lower => c.is_ascii_lowercase(),
            Self::LowerDigits => c.is_ascii_lowercase() || c.is_ascii_digit(),
            Self::Mixed => c.is_ascii_alphanumeric(),
            Self::LowerDigitsSymbols => {
                c.is_ascii_lowercase() || c.is_ascii_digit() || "!$#.:;".contains(c)
            }
        }
    }
}

impl Default for CaptchaCfg {
    fn default() -> Self {
        Self {
            width: 300,
            height: 100,
            font_size: 40,
            font_color: "#32cf7e".into(),
            length: 6,
            trace: true,
            mixed: true,
            spread: true,
            decoy_color: "#646566".into(),
            charset: Charset::Upper,
        }
    }
}

impl Default for VerifyCfg {
    fn default() -> Self {
        Self {
            mode: VerifyMode::Captcha,
            target: VerifyTarget::Everyone,
            time_limit_ms: 120_000,
            on_fail: FailAction::Kick,
            quarantine_on_join: false,
            replace_roles: false,
            show_notes: true,
            regen_ms: None,
            captcha: CaptchaCfg::default(),
            audit_reason: true,
            block_vpn: false,
            block_hosting: true,
            alt_finder: false,
            alt_browser: true,
            alt_action: AltAction::Log,
            alt_both: false,
            alt_ban_action: None,
        }
    }
}

/// Button mode is upgraded to captcha while a raid is active.
pub fn effective_mode(cfg: &VerifyCfg, raid_active: bool) -> VerifyMode {
    if raid_active && cfg.mode == VerifyMode::Button {
        VerifyMode::Captcha
    } else {
        cfg.mode
    }
}

/// Members who already hold a main role count as verified.
pub fn must_verify(cfg: &VerifyCfg, suspicious: bool, has_main_role: bool) -> bool {
    !has_main_role && (cfg.target == VerifyTarget::Everyone || suspicious)
}

#[cfg(test)]
mod tests {

    /// The alt finder's settings: Log only by default, an empty ban-evasion choice is unset, and
    /// an unknown choice does not pass silently.
    #[test]
    fn alt_actions_read_from_the_dashboard() {
        let v: VerifyCfg = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(
            (v.alt_action, v.alt_both, v.alt_ban_action),
            (AltAction::Log, false, None)
        );
        let v: VerifyCfg = serde_json::from_value(
            serde_json::json!({"alt_action": "Kick", "alt_both": true, "alt_ban_action": ""}),
        )
        .unwrap();
        assert_eq!(
            (v.alt_action, v.alt_both, v.alt_ban_action),
            (AltAction::Kick, true, None)
        );
        let v: VerifyCfg =
            serde_json::from_value(serde_json::json!({"alt_ban_action": "Ban"})).unwrap();
        assert_eq!(v.alt_ban_action, Some(AltAction::Ban));
        assert!(
            serde_json::from_value::<VerifyCfg>(serde_json::json!({"alt_ban_action": "Nope"}))
                .is_err()
        );
        assert_eq!(AltAction::Timeout.punish(), Some(Action::Timeout(0)));
        assert_eq!(AltAction::Hold.punish(), None);
    }

    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    /// Snowflake for an account created `age_ms` before NOW (+ `salt` as worker bits).
    fn id_aged(age_ms: i64, salt: u64) -> u64 {
        (((NOW - age_ms - DISCORD_EPOCH_MS) as u64) << 22) | salt
    }

    fn joiner(id: u64, name: &str, has_avatar: bool) -> Joiner<'_> {
        Joiner {
            id,
            name,
            has_avatar,
            ..Default::default()
        }
    }

    #[test]
    fn account_age_from_snowflake() {
        assert_eq!(account_created_ms(id_aged(5 * DAY_MS, 7)), NOW - 5 * DAY_MS);
    }

    #[test]
    fn wildcard_terms() {
        assert!(term_matches("free*nitro", "FREE gift NITRO"));
        assert!(term_matches("spam", "xxSPAMxx"));
        assert!(!term_matches("a*b*c", "acb"));
        assert!(!term_matches("ab*ba", "aba"));
    }

    #[test]
    fn gate_picks_harshest_and_age_timeout_is_remaining() {
        let cfg = GateCfg {
            enabled: true,
            no_avatar: GateFilter::on(Action::Log),
            account_age: GateFilter::on(Action::Timeout(0)),
            min_age_days: 1,
            username_filter: GateFilter::on(Action::Ban),
            username_terms: vec!["nitro*".into()],
            ..Default::default()
        };
        let j = joiner(id_aged(DAY_MS / 2, 0), "clean", true);
        let hits = gate(&j, &cfg, NOW);
        assert_eq!(
            hits,
            vec![(Filter::AccountAge, Action::Timeout(DAY_MS / 2))]
        );
        let j = joiner(id_aged(DAY_MS / 2, 0), "nitro giveaway", false);
        assert_eq!(harshest(&gate(&j, &cfg, NOW)), Some(Action::Ban));
    }

    #[test]
    fn a_stored_time_limit_outside_its_range_is_pulled_in() {
        let limit = |v: i64| {
            serde_json::from_value::<VerifyCfg>(serde_json::json!({ "time_limit_ms": v }))
                .unwrap()
                .time_limit_ms
        };
        assert_eq!(limit(0), VERIFY_TIME_LIMIT_MS.0);
        assert_eq!(limit(-5), VERIFY_TIME_LIMIT_MS.0);
        assert_eq!(limit(i64::MAX), VERIFY_TIME_LIMIT_MS.1);
        assert_eq!(limit(120_000), 120_000);
    }

    #[test]
    fn rename_is_mild_and_only_for_the_username_filter() {
        let hits = [
            (Filter::UsernameFilter, Action::Rename),
            (Filter::NoAvatar, Action::Kick),
        ];
        assert_eq!(harshest(&hits), Some(Action::Kick));
        assert!(Action::Log < Action::Rename && Action::Rename < Action::Warn);
        let json = serde_json::to_string(&Action::Rename).unwrap();
        assert_eq!(json, r#""Rename""#);
        assert_eq!(
            serde_json::from_str::<Action>(&json).unwrap(),
            Action::Rename
        );
        let ok: GateCfg = serde_json::from_value(
            serde_json::json!({"username_filter": {"enabled": true, "action": "Rename"}}),
        )
        .unwrap();
        assert_eq!(ok.username_filter.action, Some(Action::Rename));
        for f in [
            "no_avatar",
            "account_age",
            "unauthorized_bot",
            "unverified_bot",
            "invite_in_name",
            "suspicious",
            "spammer",
        ] {
            let v = serde_json::json!({ f: {"enabled": true, "action": "Rename"} });
            assert!(serde_json::from_value::<GateCfg>(v).is_err(), "{f}");
            let v = serde_json::json!({ f: {"enabled": true, "action": "Kick"} });
            assert!(serde_json::from_value::<GateCfg>(v).is_ok(), "{f}");
        }
        assert!(
            serde_json::from_value::<RaidCfg>(serde_json::json!({"action": "Rename"})).is_err()
        );
        assert_eq!(
            serde_json::from_value::<RaidCfg>(serde_json::json!({}))
                .unwrap()
                .action,
            Action::Ban
        );
    }

    #[test]
    fn actions_from_the_dashboard_select_and_strict_names() {
        let a: Vec<Action> =
            serde_json::from_str(r#"["Warn", "Timeout", {"Timeout": 5}, "Ban"]"#).unwrap();
        assert_eq!(
            a,
            [
                Action::Warn,
                Action::Timeout(0),
                Action::Timeout(5),
                Action::Ban
            ]
        );
        // Written back the way it was read.
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"["Warn","Timeout",{"Timeout":5},"Ban"]"#
        );
        let cfg = GateCfg {
            enabled: true,
            username_filter: GateFilter::on(Action::Kick),
            username_strict: vec!["Admin".into()],
            ..Default::default()
        };
        assert_eq!(
            gate(&joiner(id_aged(9 * DAY_MS, 0), "admin", true), &cfg, NOW).len(),
            1
        );
        assert!(gate(&joiner(id_aged(9 * DAY_MS, 0), "admins", true), &cfg, NOW).is_empty());
        // The display name on the second line counts too.
        let both = joiner(id_aged(9 * DAY_MS, 0), "abc123\nadmin", true);
        assert_eq!(gate(&both, &cfg, NOW).len(), 1);
    }

    #[test]
    fn disabled_gate_matches_nothing() {
        let cfg = GateCfg {
            enabled: false,
            no_avatar: GateFilter::on(Action::Ban),
            ..Default::default()
        };
        assert!(gate(&joiner(id_aged(1000, 0), "a", false), &cfg, NOW).is_empty());
        assert!(
            !serde_json::from_str::<GateCfg>("{\"username_terms\":[],\"require_all\":false}")
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn gate_cards_have_a_switch_and_default_actions() {
        let cfg: GateCfg = serde_json::from_value(serde_json::json!({
            "no_avatar": "Ban",
            "account_age": null,
            "username_filter": {"enabled": true},
            "invite_in_name": {"enabled": false, "action": "Kick"},
        }))
        .unwrap();
        assert_eq!(cfg.no_avatar.get(Action::Kick), Some(Action::Ban));
        assert_eq!(cfg.account_age.get(Action::Kick), None);
        assert_eq!(
            cfg.username_filter
                .get(Filter::UsernameFilter.default_action()),
            Some(Action::Ban)
        );
        assert_eq!(cfg.invite_in_name.get(Action::Timeout(0)), None);
    }

    #[test]
    fn require_all_needs_every_filter() {
        let mut cfg = GateCfg {
            enabled: true,
            no_avatar: GateFilter::on(Action::Kick),
            account_age: GateFilter::on(Action::Kick),
            min_age_days: 1,
            require_all: true,
            ..Default::default()
        };
        assert!(gate(&joiner(id_aged(10 * DAY_MS, 0), "a", false), &cfg, NOW).is_empty());
        assert_eq!(
            gate(&joiner(id_aged(1000, 0), "a", false), &cfg, NOW).len(),
            2
        );
        cfg.require_all = false;
        assert_eq!(
            gate(&joiner(id_aged(10 * DAY_MS, 0), "a", false), &cfg, NOW).len(),
            1
        );
    }

    #[test]
    fn require_all_counts_only_filters_that_apply_to_the_joiner() {
        // The recommended setup turns both bot filters on: a person never matches them, so
        // "require all" must not count them for a person.
        let cfg = GateCfg {
            enabled: true,
            no_avatar: GateFilter::on(Action::Kick),
            unauthorized_bot: GateFilter::on(Action::Kick),
            unverified_bot: GateFilter::on(Action::Kick),
            require_all: true,
            ..Default::default()
        };
        assert_eq!(
            gate(&joiner(id_aged(10 * DAY_MS, 0), "a", false), &cfg, NOW),
            [(Filter::NoAvatar, Action::Kick)]
        );
        assert!(gate(&joiner(id_aged(10 * DAY_MS, 0), "a", true), &cfg, NOW).is_empty());
        // A bot must still match every filter that applies to it.
        let bot = Joiner {
            is_bot: true,
            added_by_authorized: false,
            bot_verified: true,
            ..joiner(id_aged(10 * DAY_MS, 0), "a", false)
        };
        assert!(gate(&bot, &cfg, NOW).is_empty());
        let bot = Joiner {
            bot_verified: false,
            ..bot
        };
        assert_eq!(gate(&bot, &cfg, NOW).len(), 3);
    }

    #[test]
    fn spammer_flag_card() {
        let mut cfg = GateCfg {
            enabled: true,
            ..Default::default()
        };
        let flagged = Joiner {
            spammer: true,
            ..joiner(id_aged(10 * DAY_MS, 0), "a", true)
        };
        let names =
            |j: &Joiner, c: &GateCfg| gate(j, c, NOW).iter().map(|h| h.0).collect::<Vec<_>>();
        // Card off: no hit.
        assert!(names(&flagged, &cfg).is_empty());
        cfg.spammer = GateFilter {
            enabled: true,
            action: None,
        };
        assert_eq!(
            gate(&flagged, &cfg, NOW),
            [(Filter::SuspectedSpammer, Action::Kick)]
        );
        assert!(names(&joiner(id_aged(10 * DAY_MS, 0), "a", true), &cfg).is_empty());
        // Counts as suspicious.
        cfg.suspicious = GateFilter::on(Action::Ban);
        assert_eq!(
            names(&flagged, &cfg),
            [Filter::Suspicious, Filter::SuspectedSpammer]
        );
        // Trusted-bot exception.
        cfg.exclude_trusted_bots = true;
        let bot = Joiner {
            is_bot: true,
            added_by_owner: true,
            ..flagged.clone()
        };
        assert!(names(&bot, &cfg).is_empty());
        // require_all with spammer as one of two enabled cards.
        let cfg = GateCfg {
            enabled: true,
            require_all: true,
            no_avatar: GateFilter::on(Action::Kick),
            spammer: GateFilter::on(Action::Ban),
            ..Default::default()
        };
        assert!(gate(&flagged, &cfg, NOW).is_empty());
        let both = Joiner {
            has_avatar: false,
            ..flagged.clone()
        };
        assert_eq!(harshest(&gate(&both, &cfg, NOW)), Some(Action::Ban));
    }

    #[test]
    fn old_configs_load_with_the_spammer_switches_off() {
        let g: GateCfg = serde_json::from_str(r#"{"enabled":true,"no_avatar":"Kick"}"#).unwrap();
        assert_eq!(g.spammer, GateFilter::default());
        let r: RaidCfg = serde_json::from_str(r#"{"enabled":true,"count":3}"#).unwrap();
        assert!(!r.flag_spammer);
    }

    #[test]
    fn bots_and_invite_names() {
        let cfg = GateCfg {
            enabled: true,
            unauthorized_bot: GateFilter::on(Action::Kick),
            invite_in_name: GateFilter::on(Action::Ban),
            ..Default::default()
        };
        let bot = Joiner {
            id: id_aged(DAY_MS, 0),
            name: "bot",
            is_bot: true,
            has_avatar: true,
            ..Default::default()
        };
        assert_eq!(harshest(&gate(&bot, &cfg, NOW)), Some(Action::Kick));
        let j = joiner(id_aged(DAY_MS, 0), "join discord.gg/abc", true);
        assert_eq!(harshest(&gate(&j, &cfg, NOW)), Some(Action::Ban));
    }

    #[test]
    fn owner_bots_skip_account_filters_only_when_asked() {
        let mut cfg = GateCfg {
            enabled: true,
            no_avatar: GateFilter::on(Action::Kick),
            suspicious: GateFilter::on(Action::Kick),
            ..Default::default()
        };
        let bot = Joiner {
            id: id_aged(10 * DAY_MS, 0),
            name: "helper",
            is_bot: true,
            added_by_authorized: true,
            added_by_owner: true,
            ..Default::default()
        };
        let names =
            |j: &Joiner, c: &GateCfg| gate(j, c, NOW).iter().map(|h| h.0).collect::<Vec<_>>();
        // Off (the default): every bot meets the account filters.
        assert_eq!(names(&bot, &cfg), [Filter::NoAvatar, Filter::Suspicious]);
        cfg.exclude_trusted_bots = true;
        assert!(names(&bot, &cfg).is_empty());
        // The bot filters still apply.
        cfg.unverified_bot = GateFilter::on(Action::Kick);
        assert_eq!(names(&bot, &cfg), [Filter::UnverifiedBot]);
        // Not vouched for (a Trusted Admin, an admin or no audit entry): caught.
        let other = Joiner {
            added_by_owner: false,
            ..bot.clone()
        };
        assert_eq!(
            names(&other, &cfg),
            [Filter::NoAvatar, Filter::UnverifiedBot, Filter::Suspicious]
        );
        // Humans never skip.
        let human = Joiner {
            is_bot: false,
            ..bot
        };
        assert_eq!(names(&human, &cfg), [Filter::NoAvatar, Filter::Suspicious]);
    }

    #[test]
    fn pattern_operators() {
        let pats = Patterns::read(&["=bob", "$_bot", "'raid", "!safe"].map(String::from));
        assert!(pats.flag("bob"));
        assert!(!pats.flag("bobby"));
        assert!(pats.flag("user_bot"));
        assert!(pats.flag("xraidx"));
        assert!(!pats.flag("safe raid"));
    }

    #[test]
    fn the_id_flag_switch_decides_and_old_configs_keep_their_state() {
        use serde_json::{json, Value};
        let r = |v: Value| serde_json::from_value::<RaidCfg>(v).unwrap().id_min();
        // Never saved, or saved before the switch: as before (left out is 4, saved empty is off).
        assert_eq!(r(json!({})), Some(4));
        assert_eq!(r(json!({"id_flag_min": null})), None);
        assert_eq!(r(json!({"id_flag_min": 6})), Some(6));
        // With the switch: off is off whatever the number; on with an empty number is 4.
        assert_eq!(r(json!({"id_flag": false, "id_flag_min": 6})), None);
        assert_eq!(r(json!({"id_flag": true, "id_flag_min": null})), Some(4));
        assert_eq!(r(json!({"id_flag": true, "id_flag_min": 7})), Some(7));
    }

    #[test]
    fn id_flag_defaults_to_four_even_for_old_configs() {
        assert_eq!(RaidCfg::default().id_flag_min, Some(4));
        let old: RaidCfg = serde_json::from_str(r#"{"count":3,"span_ms":1,"suspicious_only":false,"active_ms":1,"string_patterns":[],"flag_younger_than_ms":null,"flag_no_avatar":false}"#).unwrap();
        assert_eq!(old.id_flag_min, Some(4));
    }

    fn raid_cfg() -> RaidCfg {
        RaidCfg {
            count: 3,
            span_ms: 60_000,
            active_ms: 600_000,
            ..Default::default()
        }
    }

    #[test]
    fn static_trigger_flags_whole_window() {
        // Ids 1-4 are all made at the Discord epoch: the ID rule is off so only the avatar flag counts.
        let cfg = RaidCfg {
            flag_no_avatar: true,
            id_flag_min: None,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        assert_eq!(
            d.on_join(&joiner(1, "a", false), false, &cfg, NOW),
            RaidOutcome::default()
        );
        d.on_join(&joiner(2, "b", true), false, &cfg, NOW + 1000);
        let out = d.on_join(&joiner(3, "c", false), false, &cfg, NOW + 2000);
        assert!(out.triggered);
        assert_eq!(out.flagged, vec![1, 3]);
        assert!(d.active(NOW + 3000));
        // while active each account is returned once
        let out = d.on_join(&joiner(4, "d", false), false, &cfg, NOW + 4000);
        assert_eq!((out.triggered, out.flagged), (false, vec![4]));
        assert!(!d.active(NOW + 700_000));
    }

    /// Name patterns saved while the window is open count for the names in it too.
    #[test]
    fn a_new_name_pattern_finds_the_names_of_the_window() {
        let mut cfg = RaidCfg {
            id_flag_min: None,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        d.on_join(&joiner(1, "Raider 1", true), false, &cfg, NOW);
        d.on_join(&joiner(2, "bob", true), false, &cfg, NOW + 1);
        cfg.string_patterns = vec!["'raider".into()];
        let out = d.on_join(&joiner(3, "raider 3", true), false, &cfg, NOW + 2);
        assert_eq!((out.triggered, out.flagged), (true, vec![1, 3]));
    }

    /// A raid at the edge of a gap (Brim was offline or not connected) is one raid: the joins seen
    /// live before and after the gap count with the ones in it, each account is returned once, and
    /// the live detector goes on with the raid.
    #[test]
    fn a_raid_over_the_edge_of_a_gap_is_found() {
        let cfg = RaidCfg {
            flag_no_avatar: true,
            id_flag_min: None,
            ..raid_cfg()
        };
        let bad = |d: &mut RaidDetector, id: u64, at: i64| {
            d.on_join(&joiner(id, "a", false), false, &cfg, NOW + at)
        };
        // One before the gap, two in it.
        let mut live = RaidDetector::default();
        bad(&mut live, 1, 0);
        let mut gap = live.for_gap(NOW + 500);
        // Joins long after the gap push the old ones out of the live window.
        let out = bad(&mut live, 9, 100_000);
        gap.seen_live(&live, 9, out.triggered, &out.flagged);
        assert!(!bad(&mut gap, 2, 1_000).triggered);
        let out = bad(&mut gap, 3, 2_000);
        assert_eq!((out.triggered, &out.flagged[..]), (true, &[1, 2, 3][..]));
        live.learn(&gap, &[3], &out.flagged);
        assert!(live.active(NOW + 100_001), "the raid goes on");
        let out = bad(&mut live, 10, 100_001);
        assert_eq!((out.triggered, out.flagged), (false, vec![9, 10]));
        // Two in the gap, and one after it that came before the check of the gap began.
        let mut live = RaidDetector::default();
        bad(&mut live, 7, 50_000);
        let mut gap = live.for_gap(NOW + 40_000);
        for (id, at) in [(5, 30_000), (6, 31_000)] {
            let out = bad(&mut gap, id, at);
            assert!(!out.triggered);
            live.learn(&gap, &[id], &out.flagged);
        }
        let out = gap.catch_up(&cfg, i64::MAX);
        assert_eq!((out.triggered, &out.flagged[..]), (true, &[5, 6, 7][..]));
        live.learn(&gap, &[], &out.flagged);
        assert_eq!(bad(&mut live, 8, 51_000).flagged, [8]);
    }

    /// The joins of a gap belong to the raid the live detector knows, from its start: who came long
    /// before it does not.
    #[test]
    fn a_gap_in_a_raid_belongs_to_that_raid() {
        let cfg = RaidCfg {
            flag_no_avatar: true,
            id_flag_min: None,
            ..raid_cfg()
        };
        let known = RaidDetector::restored(NOW, NOW + 600_000, "code".into());
        let mut gap = known.for_gap(NOW + 1_000);
        let join = |d: &mut RaidDetector, id: u64, at: i64| {
            d.on_join(&joiner(id, "a", false), false, &cfg, NOW + at)
        };
        assert!(join(&mut gap, 1, -500_000).flagged.is_empty());
        let out = join(&mut gap, 2, 2_000);
        assert_eq!((out.triggered, out.flagged), (false, vec![2]));
        assert_eq!((gap.started, gap.code.as_str()), (NOW, "code"));
        // Enough joins just before its start are its first ones, and no second raid.
        let mut gap = known.for_gap(NOW - 60_000);
        join(&mut gap, 1, -30_000);
        join(&mut gap, 2, -29_000);
        let out = join(&mut gap, 3, -28_000);
        assert_eq!((out.triggered, out.flagged), (false, vec![1, 2, 3]));
        assert_eq!(gap.code, "code");
    }

    #[test]
    fn an_ended_raid_does_not_start_again_from_its_own_joins() {
        let cfg = RaidCfg {
            flag_no_avatar: true,
            id_flag_min: None,
            span_ms: 3 * 60 * 60_000,
            active_ms: 60_000,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        for (i, t) in [(1, 0), (2, 1), (3, 2)] {
            d.on_join(&joiner(i, "a", false), false, &cfg, NOW + t);
        }
        assert!(d.active(NOW + 2));
        // After the end, one real member joins: the old joins are still in the span, but they
        // belong to the raid that ended.
        let out = d.on_join(&joiner(9, "z", true), false, &cfg, NOW + 120_000);
        assert_eq!(out, RaidOutcome::default());
        // New joins after the end can start a new raid.
        d.on_join(&joiner(10, "y", false), false, &cfg, NOW + 120_001);
        let out = d.on_join(&joiner(11, "x", false), false, &cfg, NOW + 120_002);
        assert!(out.triggered);
        assert_eq!(out.flagged, vec![10, 11]);
    }

    #[test]
    fn notes_mark_listed_joiners_and_late_invites() {
        let cfg = RaidCfg {
            flag_no_avatar: true,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        d.on_join(&joiner(1, "a", false), false, &cfg, NOW);
        d.note(1, true, None);
        d.note(1, false, Some("abc"));
        assert!(d.listed(1) && !d.listed(2));
        assert_eq!(d.invite_of(1), Some("abc"));
        // A listed joiner still counts towards the trigger.
        d.on_join(&joiner(2, "b", false), false, &cfg, NOW + 1);
        let out = d.on_join(&joiner(3, "c", false), false, &cfg, NOW + 2);
        assert!(out.triggered);
        assert_eq!(out.flagged, vec![1, 2, 3]);
    }

    #[test]
    fn restored_raid_keeps_flagging_new_joiners() {
        let cfg = RaidCfg {
            flag_no_avatar: true,
            ..raid_cfg()
        };
        let mut d = RaidDetector::restored(NOW - 1000, NOW + 5000, String::new());
        let out = d.on_join(&joiner(9, "z", false), false, &cfg, NOW);
        assert_eq!((out.triggered, out.flagged), (false, vec![9]));
        assert!(!d.active(NOW + 5000));
    }

    #[test]
    fn flag_spammer_flags_only_flagged_joiners() {
        let mut cfg = RaidCfg {
            flag_spammer: true,
            id_flag_min: None,
            ..raid_cfg()
        };
        let spam = |id| Joiner {
            spammer: true,
            ..joiner(id, "a", true)
        };
        let mut d = RaidDetector::default();
        d.on_join(&spam(1), false, &cfg, NOW);
        d.on_join(&joiner(2, "b", true), false, &cfg, NOW + 1);
        let out = d.on_join(&spam(3), false, &cfg, NOW + 2);
        assert!(out.triggered);
        assert_eq!(out.flagged, vec![1, 3]);
        cfg.flag_spammer = false;
        let mut d = RaidDetector::default();
        d.on_join(&spam(1), false, &cfg, NOW);
        d.on_join(&spam(2), false, &cfg, NOW + 1);
        let out = d.on_join(&spam(3), false, &cfg, NOW + 2);
        assert!(out.triggered && out.flagged.is_empty());
    }

    /// The recommended values: friends who come in together start nothing, a batch of accounts made
    /// close together does, though none of them looks suspicious.
    #[test]
    fn a_batch_counts_as_suspicious_and_friends_do_not() {
        let cfg = RaidCfg {
            suspicious_only: true,
            ..Default::default()
        };
        let joins = |cfg: &RaidCfg, ages: &dyn Fn(i64) -> i64| {
            let mut d = RaidDetector::default();
            (0..10)
                .map(|i| {
                    let id = id_aged(ages(i), i as u64);
                    d.on_join(&joiner(id, "a", true), false, cfg, NOW + i * 60_000)
                })
                .last()
                .unwrap()
        };
        let friends = |i: i64| (90 + i * 170) * DAY_MS;
        let batch = |i: i64| 400 * DAY_MS + i * 60_000;
        assert_eq!(joins(&cfg, &friends), RaidOutcome::default());
        let out = joins(&cfg, &batch);
        assert!(out.triggered && out.flagged.len() == 10, "{out:?}");
        // The ID flag's own switch is off: only suspicious accounts count.
        let off = RaidCfg {
            id_flag: Some(false),
            ..cfg.clone()
        };
        assert!(!joins(&off, &batch).triggered);
        let all = RaidCfg {
            suspicious_only: false,
            ..cfg
        };
        assert!(joins(&all, &friends).triggered);
    }

    /// Three days of ordinary joins on a server of this size: a fifth has no avatar, `young` percent
    /// of the accounts are 5 to 90 days old, the others up to 7 years. Seeded, so it repeats.
    fn honest(per_day: i64, young: u64, seed: u64) -> Vec<(i64, u64, bool)> {
        let mut x = seed;
        let mut roll = |n: i64| {
            // splitmix64
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) % n as u64) as i64
        };
        let mut l: Vec<_> = (0..per_day * 3)
            .map(|i| {
                let age = match roll(100) < young as i64 {
                    true => 5 * DAY_MS + roll(85 * DAY_MS),
                    false => 90 * DAY_MS + roll(2_465 * DAY_MS),
                };
                let at = NOW + roll(3 * DAY_MS);
                (at, id_aged(age - (at - NOW), i as u64 & 0xfff), roll(5) > 0)
            })
            .collect();
        l.sort_unstable();
        l
    }

    /// The recommended values on a busy server: its own new members are no raid and nobody is
    /// punished, and twelve accounts made on one day among a hundred of them are caught.
    #[test]
    fn a_busy_server_has_no_raid_and_a_small_batch_is_caught() {
        let cfg = RaidCfg {
            suspicious_only: true,
            ..Default::default()
        };
        let run = |l: &[(i64, u64, bool)]| {
            let mut d = RaidDetector::default();
            let mut hit = std::collections::HashSet::new();
            for &(at, id, avatar) in l {
                hit.extend(
                    d.on_join(&joiner(id, "a", avatar), !avatar, &cfg, at)
                        .flagged,
                );
            }
            hit
        };
        // (joins a day, percent of young accounts, servers). Where most accounts are under 90 days
        // old, chance alone makes such a group about once in two years; a share of 5% finds three on
        // these 16 servers.
        for (per_day, young, seeds) in [(400, 60, 5), (800, 25, 5), (800, 60, 16), (8_000, 60, 1)] {
            for seed in 1..=seeds {
                let mut l = honest(per_day, young, seed);
                l.truncate(8_000);
                let hit = run(&l);
                assert!(
                    hit.is_empty(),
                    "{per_day} a day, {young}% young, {seed}: {hit:?}"
                );
            }
        }
        for young in [25, 60] {
            for seed in 1..=40 {
                // The first hundred, and the twelve in the ten minutes after them.
                let mut l = honest(800, young, seed);
                l.truncate(100);
                let last = l[99].0;
                let raid: Vec<u64> = (0..12)
                    .map(|i| id_aged(30 * DAY_MS + i * 100 * 60_000, 0xa00 + i as u64))
                    .collect();
                l.extend(
                    raid.iter()
                        .map(|&id| (last + (id & 0xf) as i64 * 50_000, id, true)),
                );
                l.sort_unstable();
                let hit = run(&l);
                assert!(
                    raid.iter().all(|r| hit.contains(r)),
                    "{young}% young, seed {seed}"
                );
            }
        }
    }

    /// splitmix64: a number under `n`, the same row for the same seed.
    fn roll(x: &mut u64, n: i64) -> i64 {
        *x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = (*x ^ (*x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as i64
    }

    /// Runs joins (time, id) through one detector: the raids and everyone they found.
    fn run_joins(l: &[(i64, u64)]) -> (usize, std::collections::HashSet<u64>) {
        let cfg = RaidCfg {
            suspicious_only: true,
            ..Default::default()
        };
        let mut d = RaidDetector::default();
        let (mut raids, mut hit) = (0, std::collections::HashSet::new());
        for &(at, id) in l {
            let out = d.on_join(&joiner(id, "a", true), false, &cfg, at);
            raids += usize::from(out.triggered);
            hit.extend(out.flagged);
        }
        (raids, hit)
    }

    /// Percent of a raid's accounts that are found on a quiet server (two members of its own in the
    /// same three hours), when the accounts were made over `hours` hours a month ago and join
    /// within 20 minutes in any order. Also the honest accounts found.
    fn found(size: u64, hours: i64) -> (usize, usize) {
        let (mut all, mut wrong) = (0, 0);
        for seed in 1..=100 {
            let mut x = seed * 7_919;
            let mut l: Vec<(i64, u64)> = (0..2)
                .map(|i| {
                    let age = 5 * DAY_MS + roll(&mut x, 2_000 * DAY_MS);
                    (NOW + roll(&mut x, 2 * HOUR_MS), id_aged(age, i))
                })
                .collect();
            let start = roll(&mut x, DAY_MS);
            let raid: Vec<u64> = (0..size)
                .map(|i| {
                    let made = start + roll(&mut x, hours * HOUR_MS);
                    id_aged(30 * DAY_MS + made, 0x100 + i)
                })
                .collect();
            l.extend(
                raid.iter()
                    .map(|&id| (NOW + 2 * HOUR_MS + roll(&mut x, 20 * 60_000), id)),
            );
            l.sort_unstable();
            let (_, hit) = run_joins(&l);
            all += raid.iter().filter(|r| hit.contains(r)).count();
            wrong += hit.iter().filter(|h| !raid.contains(h)).count();
        }
        (all / size as usize, wrong)
    }

    /// Accounts made on one day are found, however many hours that took.
    #[test]
    fn accounts_made_over_a_day_are_found() {
        let mut rows = vec![];
        for size in [10, 20, 30] {
            for hours in [1, 6, 12, 24] {
                let (share, wrong) = found(size, hours);
                println!(
                    "{size} accounts over {hours} h: {share}% found, {wrong} honest in 100 raids"
                );
                rows.push((size, hours, share, wrong));
            }
        }
        for (size, hours, share, wrong) in rows {
            assert!(share >= 95, "{size} accounts over {hours} h: {share}%");
            assert!(
                wrong <= 20,
                "{size} accounts over {hours} h: {wrong} honest"
            );
        }
    }

    /// One account that comes back again and again is one account.
    #[test]
    fn an_account_that_joins_ten_times_is_no_raid() {
        let id = id_aged(400 * DAY_MS, 1);
        let l: Vec<_> = (0..10).map(|i| (NOW + i * 600_000, id)).collect();
        assert_eq!(run_joins(&l), (0, Default::default()));
        // What the Raider List did stays noted, and a raid names the account once.
        let cfg = RaidCfg {
            flag_no_avatar: true,
            id_flag_min: None,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        d.on_join(&joiner(1, "a", false), false, &cfg, NOW);
        d.note(1, true, None);
        d.on_join(&joiner(1, "a", false), false, &cfg, NOW + 1);
        assert!(d.listed(1));
        let out = d.on_join(&joiner(2, "b", false), false, &cfg, NOW + 2);
        assert!(!out.triggered);
        let out = d.on_join(&joiner(3, "c", false), false, &cfg, NOW + 3);
        assert!(out.triggered);
        assert_eq!(out.flagged, [1, 2, 3]);
        // Kicked by the raid, it comes back: found again.
        let out = d.on_join(&joiner(2, "b", false), false, &cfg, NOW + 4);
        assert_eq!(out.flagged, [2]);
    }

    /// A second batch in the same raid: its first accounts are found once the batch shows.
    #[test]
    fn a_raid_finds_the_first_accounts_of_a_new_batch() {
        let batch = |days: i64, n: u64| -> Vec<u64> {
            (0..n)
                .map(|i| id_aged(days * DAY_MS + i as i64 * 60_000, i))
                .collect()
        };
        let (first, second) = (batch(400, 10), batch(100, 10));
        let all = [first, second].concat();
        let cfg = RaidCfg {
            suspicious_only: true,
            ..Default::default()
        };
        let mut d = RaidDetector::default();
        let mut found = vec![];
        for (i, id) in all.iter().enumerate() {
            let j = joiner(*id, "a", true);
            found.extend(d.on_join(&j, false, &cfg, NOW + i as i64 * 1_000).flagged);
        }
        found.sort_unstable();
        let mut want = all;
        want.sort_unstable();
        assert_eq!(found, want, "each one, and once");
    }

    /// Raids that honest new accounts start in 300 days on a server with this many people a day, of
    /// whom `new` percent have an account of 0 to 3 days. The Join Gate kicks those; with two
    /// `tries` they come back within ten minutes.
    fn new_account_raids(per_day: i64, new: i64, tries: i64) -> usize {
        let mut raids = 0;
        for seed in 1..=10 {
            let mut x = seed * 104_729;
            let mut l = vec![];
            for i in 0..per_day * 30 {
                let at = NOW + roll(&mut x, 30 * DAY_MS);
                let young = roll(&mut x, 100) < new;
                let age = match young {
                    true => roll(&mut x, 3 * DAY_MS),
                    false => 5 * DAY_MS + roll(&mut x, 2_000 * DAY_MS),
                };
                let id = id_aged(age - (at - NOW), i as u64 & 0x3f_ffff);
                l.push((at, id));
                if young && tries == 2 {
                    l.push((at + 60_000 + roll(&mut x, 9 * 60_000), id));
                }
            }
            l.sort_unstable();
            raids += run_joins(&l).0;
        }
        raids
    }

    /// The table for the choice of the values, not a check: `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn how_often_new_accounts_look_like_a_raid() {
        for tries in [1, 2] {
            for per_day in [200, 400, 800] {
                for new in [5, 10, 20] {
                    let n = new_account_raids(per_day, new, tries);
                    println!("{per_day} a day, {new}% new, {tries} tries: {n} raids in 300 days");
                }
            }
        }
    }

    /// A join counts by the flags that decide who is punished: a raid that would punish nobody and
    /// lock nothing does not start.
    #[test]
    fn a_raid_counts_who_it_can_act_on() {
        let base = RaidCfg {
            suspicious_only: true,
            ..Default::default()
        };
        let joins = |cfg: &RaidCfg| {
            let mut d = RaidDetector::default();
            (0..60)
                .map(|i: i64| {
                    let id = id_aged((90 + i * 40) * DAY_MS, i as u64);
                    d.on_join(&joiner(id, "a", false), true, cfg, NOW + i * 60_000)
                })
                .find(|o| o.triggered)
        };
        assert_eq!(joins(&base), None, "60 joins, nobody to punish");
        let avatar = RaidCfg {
            flag_no_avatar: true,
            ..base.clone()
        };
        assert_eq!(joins(&avatar).unwrap().flagged.len(), 10);
        // The raid lock acts without a flag, and with no flag on the raid is an alarm for staff.
        let lock = RaidCfg {
            lock_on: true,
            ..base.clone()
        };
        assert!(joins(&lock).is_some());
        let alarm = RaidCfg {
            id_flag: Some(false),
            ..base
        };
        assert!(joins(&alarm).is_some());
    }

    #[test]
    fn suspicious_only_counting() {
        let cfg = RaidCfg {
            suspicious_only: true,
            // Ids 1 to 12 are all made at the Discord epoch: one batch.
            id_flag: Some(false),
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        for i in 0..5 {
            assert!(
                !d.on_join(&joiner(i, "a", true), false, &cfg, NOW + i as i64)
                    .triggered
            );
        }
        d.on_join(&joiner(10, "a", true), true, &cfg, NOW + 10);
        d.on_join(&joiner(11, "a", true), true, &cfg, NOW + 11);
        assert!(
            d.on_join(&joiner(12, "a", true), true, &cfg, NOW + 12)
                .triggered
        );
    }

    #[test]
    fn id_flag_catches_bot_farm_and_leaves_an_unrelated_joiner() {
        // Four joins trigger, so the unrelated account (first) is in the window when it does.
        let cfg = RaidCfg {
            id_flag_min: Some(3),
            count: 4,
            ..raid_cfg()
        };
        let mut d = RaidDetector::default();
        // three accounts made within an hour on one old day, one unrelated account
        let farm = [
            id_aged(50 * DAY_MS, 1),
            id_aged(50 * DAY_MS - 60_000, 2),
            id_aged(50 * DAY_MS - 120_000, 3),
        ];
        let other = id_aged(200 * DAY_MS, 4);
        for (i, id) in [&other].into_iter().chain(farm.iter()).enumerate() {
            let out = d.on_join(&joiner(*id, "x", true), false, &cfg, NOW + i as i64);
            if out.triggered {
                let mut f = out.flagged.clone();
                f.sort();
                let mut want = farm.to_vec();
                want.sort();
                assert_eq!(f, want);
                return;
            }
        }
        panic!("raid never triggered");
    }

    #[test]
    fn id_flag_granularity_and_margin() {
        let ids = [id_aged(50 * DAY_MS, 1), id_aged(49 * DAY_MS, 2)];
        let mut d = RaidDetector::default();
        for (i, id) in ids.iter().enumerate() {
            d.on_join(&joiner(*id, "x", true), false, &raid_cfg(), NOW + i as i64);
        }
        assert!(d.farm_ids(2, IdGranularity::Day, 0).is_empty());
        assert_eq!(d.farm_ids(2, IdGranularity::Day, DAY_MS).len(), 2);
        assert!(d.farm_ids(2, IdGranularity::Hour, 0).is_empty());
        assert_eq!(d.name_of(ids[0]), Some("x"));
    }

    #[test]
    fn id_flag_margin_counts_only_near_buckets() {
        // Two neighbours on days 50 and 49, and spread accounts: only the buckets within the
        // margin count, whatever its size.
        let days = [50, 49, 100, 200, 300, 400];
        let mut d = RaidDetector::default();
        for (i, day) in days.iter().enumerate() {
            let id = id_aged(day * DAY_MS, i as u64 + 1);
            d.on_join(&joiner(id, "x", true), false, &raid_cfg(), NOW + i as i64);
        }
        let farm = d.farm_ids(2, IdGranularity::Day, DAY_MS);
        let want: std::collections::HashSet<u64> =
            [id_aged(50 * DAY_MS, 1), id_aged(49 * DAY_MS, 2)].into();
        assert_eq!(farm, want);
        // A margin of years takes every account in, and stays linear.
        assert_eq!(d.farm_ids(2, IdGranularity::Hour, 3650 * DAY_MS).len(), 6);
        assert!(d.farm_ids(7, IdGranularity::Hour, 3650 * DAY_MS).is_empty());
    }

    #[test]
    fn the_raid_lock_has_its_own_switch() {
        let r: RaidCfg = serde_json::from_str(r#"{"lock":"Blind"}"#).unwrap();
        assert_eq!(r.lock_kind(), None);
        let r: RaidCfg = serde_json::from_str(r#"{"lock_on":true}"#).unwrap();
        assert_eq!(r.lock_kind(), Some(crate::lockdown::LockKind::Server));
        let r: RaidCfg = serde_json::from_str(r#"{"lock_on":true,"lock":"JoinKick"}"#).unwrap();
        assert_eq!(
            r.lock_kind(),
            Some(crate::lockdown::LockKind::Join(
                crate::lockdown::JoinLock::Kick
            ))
        );
    }

    #[test]
    fn raid_action_defaults_to_ban() {
        let mut v = serde_json::to_value(RaidCfg::default()).unwrap();
        v.as_object_mut().unwrap().remove("action");
        assert_eq!(
            serde_json::from_value::<RaidCfg>(v.clone()).unwrap().action,
            Action::Ban
        );
        v["action"] = serde_json::json!("Kick");
        assert_eq!(
            serde_json::from_value::<RaidCfg>(v).unwrap().action,
            Action::Kick
        );
    }

    #[test]
    fn verification_helpers() {
        let mut cfg = VerifyCfg {
            mode: VerifyMode::Button,
            ..Default::default()
        };
        assert_eq!(effective_mode(&cfg, true), VerifyMode::Captcha);
        assert_eq!(effective_mode(&cfg, false), VerifyMode::Button);
        cfg.mode = VerifyMode::Web;
        assert_eq!(effective_mode(&cfg, true), VerifyMode::Web);
        assert!(!must_verify(&cfg, true, true));
        cfg.target = VerifyTarget::SuspiciousOnly;
        assert!(!must_verify(&cfg, false, false));
        assert!(must_verify(&cfg, true, false));
    }
}

#[cfg(test)]
mod web_tests {
    use super::web_mode_error;
    use serde_json::json;

    #[test]
    fn web_mode_needs_action_nothing_and_a_role() {
        let c = |fail, roles, main| {
            json!({"verification": {"enabled": true, "mode": "Web", "on_fail": fail, "roles": roles},
                   "lockdown": {"main_roles": main}})
        };
        assert!(web_mode_error(&c("Nothing", json!(["1"]), json!([]))).is_none());
        assert!(web_mode_error(&c("Nothing", json!([]), json!(["2"]))).is_none());
        assert!(web_mode_error(&c("Kick", json!(["1"]), json!([]))).is_some());
        assert!(web_mode_error(&c("Nothing", json!([]), json!([]))).is_some());
        assert!(web_mode_error(&json!({"verification": {"mode": "Captcha"}})).is_none());
        // No action saved means the default, Kick.
        let web = json!({"verification": {"enabled": true, "mode": "Web", "roles": ["1"]}});
        assert!(web_mode_error(&web).is_some());
    }
}
