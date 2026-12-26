# A part of the plan was not built

When: You build a phase of a written plan.
Do: Search the plan's safety part for every route and feature of this phase before you say it is done.
Why: Only the feature list was read.
Check: none, because a plan is a text for people.
Seen: dashboard server.

## Cases

### A phase shipped without the plan's safety rules for it.

PR #229 went up without the plan's 4d.7 and 4d.8 rules (sends during panic, lockdown or a nuke case; no edits in log, ticket, verification or appeal channels; caps and banned categories for "+ New channel"), because the build read the phase line and not the safety sections. *Avoid:* before a phase PR, grep the plan's safety sections (4, 4b, 4c, 4d, 4e) for every route and feature the phase touches, and list each rule as built or deferred in the PR.
