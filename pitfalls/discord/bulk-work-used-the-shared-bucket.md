# Bulk work used up the rate limit that punishments need

When: A job edits many members, roles or messages.
Do: Cap it per server and minute and queue the rest. Wait as long as Discord asks, within a total limit. All dashboard calls go through `Discord::send`.
Why: Member edits share one bucket.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A 429 retry waited too short and too long at once.

`Discord::send` clamped each Retry-After to 10 s and tried 3 times, so a longer limit failed after 30 s anyway, and the Overview reload after a Fix hung, then showed a 500 with the old list. *Avoid:* a retry waits the time Discord asks for, within a total budget (15 s); a longer wait returns the 429 at once, so the page says "try again in a minute". A best effort step (role order, catch channel) puts its failure in the step result, not only in the log, and keeps Discord's own reason for statuses that do not say it (a 400).

### Bulk delete takes at most 100 messages.

More than 100 gave a 400, nothing was deleted, and the error was swallowed.
*Avoid:* split with `reply::batches` (100 per call, 14-day cutoff, plain delete for one message).

### Each spam message was deleted in a call of its own

A wave of 50 messages in one channel took 50 calls of the limit for single deletes, and the last ones stayed for many seconds.
*Avoid:* a rule that deletes a message calls `deletes::delete`. The first one goes at once, and the ones that come meanwhile go together. Discord sends another event for messages deleted together (`MessageDeleteBulk`), so `Deletes::ours` tells the log that it must look like single deletes.
*Check:* `a_spam_wave_is_deleted_in_few_calls_with_the_same_logs`, `a_bulk_delete_of_brim_is_logged_as_single_deletes`.

### Member edits share one rate-limit bucket.

Nick changes, role adds, timeouts and kicks all use Discord's member bucket, so a burst of automatic renames or role restores slows the punishments of a raid.
*Avoid:* bulk automatic member edits are capped per guild (`dehoist::rename`, 10 a minute through `RateLimiter`) and auto-dehoist is off during a join raid or lockdown.

### Member role adds share Discord's rate-limit bucket with punishments.

A mass rejoin giving every member's roles back would fill the per-guild member bucket that timeouts, kicks and bans need right then.
*Avoid:* bulk role or nickname work on members gets a per-guild cap (`sticky::take`, 20 adds a minute) and queues the rest as a job instead of dropping it.

### The dashboard showed "Discord is limiting requests" on normal page loads and after "Fix all".

One page load starts several handlers at once (`/score`, `/score/fix`, `/discord`, `/lockdown/check`), and each fetched `GET /guilds/{id}/channels` and `/roles` fresh, so the same requests went out side by side. On a 429 they all waited the same Retry-After and retried together, hit the limit again and ran out of tries. Discord's `X-RateLimit-Remaining: 0` was ignored, and the 30 s memo (`memo_get`) and a few raw calls skipped the 429 handling. *Avoid:* every bot request goes through `Discord::send`, which waits when Discord said a path's bucket is used up or sent a 429 (shared per "METHOD /path" and for a global limit, 15 s in all). GETs through `call`, `get_json` and `memo_get` share one request when asked at once (`shared_get`) and reuse an answer for 2 s. Every write clears all reused answers and stops a GET under way from storing its answer, so data read after a fix is fresh. Tests: `discord::tests::parallel_gets_share_one_request_and_a_write_clears_them`, `a_used_up_bucket_makes_the_next_request_wait`. Not live tested. The same message came back on a settings save (the owner's server, 2026-12-13, Temporary voice): `api::check_ids` read the channel and role lists fresh to check a new id, and a 429 on that read failed the save, although Brim had the list already. *Avoid:* a check or a view reads with `Discord::known` (the answer now, or the last answer of the last 10 minutes at once when Discord holds the read back); only a read that a write acts on reads fresh and waits. Check: `api::g3_handler_tests::save_checks_read_discord_only_through_known` fails when a settings-save check reads Discord another way; tests `a_save_goes_through_when_discord_holds_the_channel_read_back`, `discord::tests::a_held_read_gives_the_last_known_answer_at_once`.

### Work that had to wait read the member first

After a mass rejoin each member has a job for their Sticky roles, and 20 roles go out per minute. Each job read its member before it saw that the minute was full, so 500 jobs made hundreds of reads every minute for nothing.
*Avoid:* look at the cap before the first call, and give the job back for the next minute without a counted try.
*Check:* `a_full_minute_of_sticky_roles_reads_nothing`.
