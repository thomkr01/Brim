# A page was open while its save was refused, or a page was open to too many

When: You set who may open a page or see a link.
Do: Take page access, grey state, note and save from one rule (`access::page`). A page behind a permit perm gets its own check. An owner feature uses `Level::Owner`, which includes Extra Owners, with 2FA for writes.
Why: The page and the route had their own rule.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: permits.

## Cases

### A page looked open, but the save was refused.

An Editor saw Auto Mod and Logging as normal pages with live switches. Below Trusted Admin a protection may only be turned on (`bars::only_turns_on`), so turning one off or changing any other value was refused only after the save. The read-only note also named no level. *Avoid:* the page access, the greyed link and the note come from one rule: `access::page` (Read for a protection with nothing that can be turned on, `NO_ON_SWITCH`), `access::need` (who may change a read-only page) and `access::weaker` (who may turn a protection off). The UI greys a switch by the saved value, never by the draft, so an unsaved turn-on can still be undone. The same rule greys every other field of that protection (numbers, + and -, lists, other switches), in the one `Field` component, so nothing looks live and is then refused. The check: `access::tests` (`need` gives Full at the level it names; `NO_ON_SWITCH` matches the schema's `enabled` fields).

### An Admin-only check let every trusted admin through a permit-gated page.

`api::staff` and `access::page`'s `has` treat Admin as holding every permit, which is wrong for a permit meant to be owner-granted (View Staff Activity). *Avoid:* such a permit gets its own check (`access::mod_stats`) placed before `has`. `page_access` fetches permit perms for trusted admins too, and `keep_exemptions` stops non-owners from changing who holds it on save, rollback and import.

### An Extra Owner was asked about as if it were less than the owner.

Rule: an Extra Owner is the same as the physical owner and can do all the owner can, and is fully immune, except two things: only the physical owner adds or removes Extra Owners, and only the physical owner holds the rescue key. *Avoid:* a new owner feature uses `Level::Owner` (owner or Extra Owner) with 2FA for writes; use `api::is_discord_owner` only for the Extra Owner list, the rescue key and the other physical-owner things that already use it (handover Keep, purge). Ask owner decision only for a new physical-owner-only case.
