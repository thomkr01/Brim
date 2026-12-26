# A check warned about a state that the rules intend

When: A trust rule changes, or an empty list gets a meaning.
Do: Search the security score, the wizard and the Overview for the old rule. Say what an empty list means in the refusal. Auto Setup and its score fixes stay at Trusted Admin unless the owner says otherwise.
Why: The check was made for the older rule.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, permits.

## Cases

### A verify permit could not verify a join-quarantined member by hand.

With quarantine on join, the hold took back every role a held joiner got from someone without the quarantine whitelist, also the verification role a `verify` permit gave, and `verify::given` left it to the hold. *Avoid:* `hold`'s `on_join` branch calls `verify::grant` (the same path as the button: roles set, join quarantine row deleted) when a verification role is among the added roles and `given::may_verify` says yes (a person, not a bot, with `verify` or `quarantine`, or Owner, EO, TA). `given::hold_takes_it` returns false for such an actor on a join quarantine, so the two places agree. Any other role is still taken back.

### An empty list switched an authorization rule off.

"Only owners may hide a channel from staff" compared against the staff roles. A server without roles on the Admins and Moderators permits had none, so nothing counted as hidden and anyone could do it. *Avoid:* decide what an empty list means for the rule (here: every newly limited channel hides it from staff) and say in the refusal how to fix it.

### Auto Setup stays at Trusted Admin level.

It sets `antinuke.quarantine_role`, and `lockdown.main_roles` while Monitor Public Roles is on, which Save puts behind the Owner bar. This is on purpose (owner rule: "if Auto Setup may do it, a Trusted Admin may"). *Avoid:* do not raise Auto Setup or its score fixes to Owner without asking the owner.

### Security checks warned about a state the permit rules intend.

After permits went per Discord user ID, "Staff permit members" still warned when nobody was listed in the Admins or Moderators permit, but people are added only when needed. "Automod whitelist" read only the Whitelist page lists and told the owner to add "staff roles", although staff skip automod through their permit (Owner, EO and TA always; Admins and Moderators by the `automod` whitelist flag Auto Setup gives them). The wizard setup score had the same two points, and its notes said Discord permissions whitelist a member and left out the whitelisted permits. *Avoid:* when a trust rule changes, search the security score (`security.rs`), the wizard score and texts (`wizard.rs`) and the Overview links (`pages.rs`) for checks built on the old rule. A check about staff reads the permits, never the Whitelist page lists or roles.
