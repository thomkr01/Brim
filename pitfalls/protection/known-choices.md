# Protection that is left out on purpose

When: You think a heat, a count or an exemption in Anti-Nuke or Auto Mod is missing.
Do: Read the cases below first. They are choices, not faults.
Why: The code looks unfinished and is not.
Check: none, because it is a choice and not a mistake.
Seen: Anti-Nuke guards.

## Cases

### Heat lives in memory.

(#111, accepted)
A restart resets running heat. Strikes and timeouts survive. This was left as is on purpose.

### Message deletes and thread updates are not counted on purpose.

Moderators delete messages and archive threads all day, and Discord's audit log groups message deletes, so a count would be wrong and would quarantine staff. *Avoid:* do not add them to `watched` without a plan that keeps normal staff work out.
