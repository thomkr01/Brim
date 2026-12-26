# Trust was built on evidence that one person can make

When: You count reports, servers or votes as proof.
Do: Keep where each came from: member count, join time, owner.
Why: A person can own many servers.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### Three throwaway servers are three owners.

Strong evidence from 3 different server owners listed a user by itself. Anyone can make 3 accounts, give each a new server and invite Brim, then get any user listed and banned in every server that enforces the list. Root cause: "different owners" was taken as "independent witnesses" without asking what an owner costs.
*Avoid:* evidence keeps its source server's member count and the time the bot joined it (`Detail.members`, `Detail.bot_joined`); only servers with `RAIDER_MIN_MEMBERS` members that had the bot for `RAIDER_MIN_DAYS` count; a bot account never lists by itself; an automatic listing only alerts until the bot owner verifies it (`UNVERIFIED_ALERT_ONLY`). One owner's raid or spam detection makes no entry until a second owner flagged the user. One person can still own three qualifying servers, so `RAIDER_AUTO_OWNERS` is 5. Other source counts are fine: Ban Sync counts the users a source shares (a rate limit, not a vote), and the dashboard's owner counts only sort the review queue.
