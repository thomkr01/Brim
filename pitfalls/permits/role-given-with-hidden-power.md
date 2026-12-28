# A role that Brim gives could carry power or belong to Discord

When: A feature gives a role that a person picked, or attaches a role to a permit.
Do: Ask `brim_core::give_role::refusal` at save and at the pick. Refuse managed roles, roles that Discord hands out, roles with any permission, and ids that are not plain numbers. Ask first when members already hold it.
Why: The check was at save only, or knew some cases.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: permits.

## Cases

### A permit role written as "+<id>" passed every permit role check

`permit_roles_ok` compares role ids as text (@everyone, level roles, bot roles, roles Discord gives), but `store::write_permits` parses them, so `"+<id>"` or `"0<id>"` skipped every check and was stored as the real role. Permit sync then gave that role to the permit's members. *Avoid:* `permit_roles_ok` refuses an added role that is not written as a plain id (`plain_id`). A check that compares ids as text first makes sure they are written one way.

### A permit took a role that a setting gives to members

A main, verification or quarantine role could be added to a permit, and the permit sync then took it from every member that the permit did not list. Only the other order was refused, and not for the quarantine role. *Avoid:* refuse the pair from both sides: `permit_roles_ok` reads the settings as they stand after the write, and `check_held_roles` reads the permit roles. *Test:* `a_permit_and_a_given_role_stay_apart`.

### A picked role could carry rights.

Only dangerous permissions were refused, so Move or Mute Members went to every staff member. *Avoid:* `unfit` refuses any permission that @everyone does not have.

### A role rule checked only at save was not checked at the pick (Reaction roles)

The dashboard refused a menu role that a channel overwrite gives Manage Channel, Mention Everyone and so on, but the bot gave it anyway when the overwrite came after the save. *Avoid:* a rule that protects a role grant goes in ONE shared place (`brim_core::reaction_roles::{refusal, CHANNEL_DANGER}`) and the bot runs it live at every grant, with facts read now (the bot reads the channel overwrites at most once a minute). An Overview text that says "Brim stops giving it now" must be true.

### A setting could have Brim give a level role to every member.

The quarantine role, main roles and verification roles took any role, so the Staff, Trusted Admin or Owner role could go to members, and `permit_sync` then took it back: a fight, or staff access for a moment. *Avoid:* `api::given_roles` names the roles a section gives; a save, rollback (also one that brings back a level role) or import that adds a level role there is refused, the bot's settings command refuses it too (`reply.settings.staff_only_role`), and a value saved before shows as the Overview row `level_role_given`. Ids are read as text or number (`api::id_text`), as the bot reads both. A new setting that gives a role goes into `given_roles` and the settings command list.

### An existing role picked as the Staff role goes to every staff member.

A role with Administrator, a main role or one Discord hands out would give that to all staff, or Brim would take a main role from every member. *Avoid:* `staff_role::unfit` refuses @everyone, managed roles, roles at or above Brim's top role, roles with a dangerous permission, roles Discord hands out, and a role another setting uses (`channels::used_by`, the alert and ping lists left out).

### Discord can hand out a permit role by itself.

Onboarding answers, linked roles and server subscription or purchase roles are given by Discord, with no actor in the audit log for the take-back guard to judge. A permit on such a role is a permit for anyone. *Avoid:* `api::permit_roles_ok` refuses newly added permit roles with tags `guild_connections`, `subscription_listing_id` or `available_for_purchase`, or listed in `GET /guilds/{id}/onboarding` prompt options (404 is no Onboarding; any other error refuses). A bot's own role (`bot_id`) stays allowed. At runtime `App::level` drops linked and subscription roles (`GuildInfo::unpermittable`) when the guild info is cached; Onboarding roles are not marked in the role tags, so they are caught at save only.

### Picking an existing role took it from its members with no word.

The next sync takes the Staff role from everyone who is not staff. *Avoid:* the switch asks first with the live count (`GET /staff-role?pick=`, members who hold it and are not staff).

### The verification and quarantine channel pair was refused from one side

Only a change of the quarantine channel was checked. The verification page could pick that same channel.
*Avoid:* `sections::channels_apart` runs on the whole config of a save, a rollback and an import. Test: `the_verification_and_quarantine_channel_stay_apart`.
