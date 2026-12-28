# An exemption covered more, or less, than it was for

When: You add, read or move an exemption, a whitelist flag or a skip for some people, bots or channels.
Do: Write who it is for and from what. Check it before anything is counted or deleted, on every path of that filter, and for that filter alone.
Why: One helper or one early skip answered for several checks.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, Auto Mod links.

## Cases

### A category exemption covered anyone who moved a channel there.

Ticket categories and panic's Whitelisted Categories exempted every channel create and delete in them, for any actor, so a nuker moved channels in and deleted them uncounted and never recreated. The panic list was only documented as "left unlocked by panic". Root cause: an exemption meant for one kind of actor (ticket bots) was keyed only on the place.
*Avoid:* an exemption names who it is for: ticket categories exempt only a bot (`antinuke::is_bot`, a failed lookup counts), never a channel that moved in from outside in the last hour (`App::note_category` before the first await of the gateway task, `moved_in`), and panic's list is panic-only. No other module reads `whitelisted_categories`.

### A thread name skipped per-filter permits.

*Avoid:* `thread_refused` asks each filter that hits (`name_hits`) on its own; an exemption from one filter does not let another filter's hit pass.

### A Trusted Admin could give a quarantined nuker their roles back.

The quarantine hold exempted every level that `whitelisted("quarantine")` accepts, and Owner, Extra Owner and Trusted Admin accept every flag. `unquarantine` let any immune level release a member whose saved roles hold a permit or dangerous permissions. *Avoid:* the hold asks `hold_exempt`: Owner, Extra Owner, a permit with the `quarantine` flag or the quarantine whitelist; a Trusted Admin only for a join quarantine (an unverified joiner). Their change is undone; they stay immune to punishment (the nuke run logs them). `unquarantine` of staff needs Owner or Extra Owner. A level-wide `whitelisted` is never the right check for a bar narrower than "immune". No dashboard or MCP route releases a quarantine.

### An exemption checked after the count, or not on every path.

Native AutoMod scopes counted a whitelisted member's hits and checked the whitelist only when acting, so their hits filled a server scope for the next member. A bad emoji name in a reaction, and a bad thread name, timed out an automod-permit holder, while the same word in a message is exempt. *Avoid:* check the exemption before anything is counted or deleted, and use the same exemption on every path of one filter (`activity::words_exempt` = words or automod whitelist, as messages get). The mention lockdown counted whitelisted members' pings in full the same way (h4): it now counts only pings the mention, @everyone and automod whitelists do not cover.

### An exemption that covered more than it was for.

The automod permit (which Auto Setup gives staff) and a webhook whose bot owner is on the anti-nuke whitelist (PluralKit, Tupperbox) returned before every filter, so a hacked mod or a relayed post could send a scam link, an NSFW link or image, or an invite untouched. The catch channel let any permit holder write. Root cause: an exemption meant for spam heat sat in front of the whole punishment path.
*Avoid:* say what an exemption is for and cut there, and check which levels a helper covers: `App::whitelisted` is true for Owner, Extra Owners and Trusted Admins too, and the first fix punished them; they stay exempt (`Level::immune`). A custom permit keeps only the scam, malicious and NSFW parts (`automod::UNEXEMPT`), acted on whatever their heat weight, and its exempt spam takes no punishment claim (the claim comes after the permit check); an exempt webhook still has any instant-filter hit (`INSTANT`) deleted and logged; the catch channel exempts only Owner, Extra Owners and Trusted Admins (`Level::immune`). Native rule hits and reaction/thread names keep the permit exemption (word and spam filters).

### Another bot's role was judged per call, and only by its id.

A bot giving two verification roles in two calls made each look like proof the member was verified already, and a bot role with View Channel on the verified-only channels skipped verification just the same. *Avoid:* note a bot's grants, wait 1.5 s, and judge one member at a time (`verify::given`); take back any added role that opens what a verification role opens and @everyone lacks (View Channel, or Send Messages where @everyone only reads, by base permission or overwrite) or holds Administrator. Check base permissions too, not only overwrites: the usual setup (@everyone without View at server level, the verified role with it) let any "Member" autorole verify. A bot's member overwrite opening such a channel is removed, and GuildCreate reads the audit log for grants made while Brim was down (`given::catch_up`). Every role change used to cost a user and a member read in the member bucket: a per-guild candidate set (60 s), a cached bot flag and a remembered verified member now come first. A cache that skips a security check must be cleared by the events that change its answer, and must not be fed by the actor it guards against. The candidate set is dropped in `invalidate_guild` and on role and channel audit events; a member counts as verified only from a verification role no bot gave just now (`on_overwrite` noted any role, so a bot giving the role and an overwrite together made its later grants skip for 10 minutes), and an un-verify forgets them. `catch_up` reads removals too (Brim's own take-back costs no member read), skips a member that fails, waits out a raid or lock and retries a failed audit read in a heavy job (`verify_catch_up`), and logs when it hits its 500-entry cap. A human was exempt for being human, so Discord's Manage Roles alone could verify anyone; exemptions come only from permits and Owner/EO/TA, so a verification role given by a human without a verify or quarantine permit is taken back too, logged, nobody punished, live and in `catch_up` for grants made while Brim was down. A cache filled by slow reads must not outlive an invalidation that landed during the reads (a per-guild generation in `GATES`; a gate read across a forget is not stored); Brim's own lock edits only shorten the gate to 3 s and its own slowmode keeps it, so a lock over every channel does not rebuild it per joiner, while another actor's edit still drops it at once. A permit-less human cannot give an unverified member a channel-opening role either, and a failed permit lookup takes the role back (fail closed, staff told). `catch_up` retries a run that skipped an actor or member, takes a per-guild lock, runs beside the heavy worker (spawned, like `requarantine_missed`, so neither holds back `panic_start` or `nuke_revert`), and tells staff about its 500-entry cap only after a downtime it may have cut (`bot_seen`, written every minute). A gateway event names no actor, so softening every one let an attacker's edit live 3 s on the old gate; `invalidate_guild` forgets again; only a gateway event about a role or channel Brim marked just before editing it softens (`given::mark_own(gid, id)` in lock, unlock and panic; scoped to the object since a guild-wide mark let anyone open the window by triggering auto slowmode, which needs no mark), and the audit arm drops the gate before anti-nuke runs. A read across a soften is stored with the short life. During a channel lock the gate judges the lock snapshot's saved overwrites (`lockdown::unlocked_channels`), so the Send gate holds while the lock lasts; panic's saved @everyone overwrites are put back the same way (`panic::unexempted`). A self-retrying job counts its failed tries in the payload and gives up after 5 with a staff log; a spawned job's row is finished only on Ok, so the lease and attempt limit apply to errors. A failed lookup or removal is tried once more, then staff hear of it. The hold steps aside only where it acts (a join quarantine, or Quarantine Hold on); a Quarantine Whitelist actor is judged here. Not covered: a channel opened only by two roles together, a member overwrite given while Brim was down, grants older than the newest 500 role changes.

### Another bot's thread gave it heat.

Messages and reactions of other bots got no heat, but `on_thread` only skipped Brim, so one refused thread name timed out a ticket bot. *Avoid:* each heat source skips other bots itself (`verify::given::is_bot`), and keeps the delete and log. Test: `another_bot_s_thread_gets_no_heat`.

### Exemptions that were too wide or too narrow.

Whitelisted channels and roles still got base message heat, other bots' slash-command replies counted as webhook spam, and saying "gg" twice in a quiet channel gave a timeout. *Avoid:* every new heat source checks the whitelist, and quiet-channel heat counts once per user. Add a test with both spammers and normal chatters in one channel.

### New webhooks of a verified bot were trusted.

`delete_new_webhooks` trusted any verified bot. *Avoid:* only the "automod" whitelist flag exempts a webhook maker. Verified is a Discord flag, not a permit.

### The Automod Immunity permit and other bots skipped the scam check.

The permit skipped every Auto Mod part, and messages of other bots and of webhooks with "monitor webhooks" off were never read. A taken-over bot or webhook could post scam links. *Avoid:* the permit covers spam heat only (owner decision). Scam and bad-site checks run for other bots and every webhook, as delete-and-log, with no heat (`Pass::OtherBot`, `delete_only`). Another bot's edit with new text is checked again, so a harmless post cannot turn into a scam later.
