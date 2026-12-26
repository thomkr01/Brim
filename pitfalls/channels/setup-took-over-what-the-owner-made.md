# A setup changed or deleted what the owner made or chose

When: A setup, Fix or cleanup changes, colours, moves or deletes roles and channels.
Do: Touch only the ids that Brim stored as its own (`auto_setup_…`, `made_channel`). Keep a choice the owner made by hand. What stands outside a category on purpose is not a fault (`channel_access::loose_of`).
Why: The setup judged by looks and not by who made it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup.

## Cases

### A channel kept outside a category on purpose must not count as loose.

The loose row and the Auto Setup question counted every channel without a category, also one the owner set there in Channel Setup, so "Move them" would undo the owner's layout. *Avoid:* `channel_access::loose_of` is the one list for the row, its number, the Fix and the question; it leaves out what `kept_loose` names (the saved layout has no category for it, or the waiting draft takes it out of one).

### A colour set by hand must survive Auto Setup.

Auto Setup changed the colour, hoist and permissions of any role it took over by name, also a role the owner made. *Avoid:* Auto Setup, the Member role Fix and voice cleanup change only roles and channels that Brim made (the ids in `auto_setup_runs.made`, the stored role ids and the ids the run wrote, `auto_setup::made`). A role taken over by name keeps its look. Loose channels move only when the owner says yes to the question.

### Channel access waited for every member to have the Member role.

Auto Setup and the Overview Fix skipped locking normal channels while any member had no Member role, so on servers with old members the channels stayed open and the Overview row returned after each Fix. Owner rule: a member who has not verified must not have access.
*Avoid:* no guard on members without the role. The first time verification is turned on (`verify_started`, one row per server, migration 4011), the bot gives the verification roles to every human member who is not quarantined (`verify::on_saved`); later joiners verify as usual. A server where verification was already on is in `verify_started` from the migration, so its members without the role lose the channels: the lock queues `verify_sweep`, which gives each a DM and the normal time limit, then the kick with a DM and a rejoin link (`verify::sweep`, `verify::deadline`). The sweep runs only once the first-time grant finished for every member (`verify_started.granted`; a failed or running grant never counts, so a failed step never removes members who should have had the role). Roles given pass the same filter as a normal verify (`verify::safe_roles`: no permit roles, no dangerous permissions). Left out: bots, quarantined members, anyone with a permit or Owner/Extra Owner/Trusted Admin (also at the deadline), members with a running time limit, servers where only suspicious joiners must verify. Queue the sweep only after the channels really became Member-only.
