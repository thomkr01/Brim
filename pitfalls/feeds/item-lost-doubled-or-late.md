# A feed posted an item twice, late or never

When: You change how a feed is read, what it remembers, or what counts as new.
Do: Give an item without an id one from its link or title. Keep what a feed has read per feed, not per address. Take pushes from the commits, not from GitHub's event list.
Why: Feeds leave out ids, order and times.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A feed item without an id got a new random id at every read.

The feed parser makes a random UUID for an RSS item with no `<guid>`, so the seen list never matched and the item was posted at every check. *Avoid:* `feed::parse` sets its own id (the item's first link, else its title); a test checks that an item with no guid has its link as its id.

### A feed poller lost, doubled and stuck items.

The poller saved the ETag before it handled the feeds, so a failed post was hidden by the next 304; a database write after Discord took the post failed the post, so the item went out again; a 400 from Discord broke the feed and the same item failed at every Check now; Check now on a paused feed posted; a good check never turned a broken feed on; a click during a check was wiped. *Avoid:* save conditional-request headers only when every feed on that address finished; bookkeeping after an outside side effect (a post, a DM) never fails that action; remember (skip) an item Discord refuses with 400 and still break the feed; a paused feed only does a test post; clear a request flag only if it is still the value the run answered; a run that answers no request (the post of a queued event) passes none (`send_latest_of_a_github_feed_posts_with_messages_off`). `is_public` also refuses `::/96`, site-local `fec0::/10`, `64:ff9b:1::/48` and Teredo `2001::/32`. Automod must not trust every message from a Brim webhook (anyone with Manage Webhooks can read its token and post past automod): it skips only the message ids Brim got back from its own sends (`feeds::sent_by_us`, which waits up to 5 s while a send in that channel is under way) and checks every other post and every edit.

### A feed that shared its address with another missed items.

The ETag was kept per address, but each feed is checked at its own time. One feed read a new item and stored the new ETag, and the other sent it, got 304 and posted nothing. *Avoid:* the headers are kept per feed, and `feeds::shared` sends them only when every feed of the check holds the same pair. Test: `feeds_on_one_address_share_headers_only_after_the_same_answer`.

### A followed repository posted old pushes hours or days late, out of order.

GitHub's public list of events adds a `PushEvent` long after the push (seen: up to two days), in no order, and under ids from another range. The reader took each event the first time the list showed it, so a push from two days ago posted as "1 new commit", one at a time. *Avoid:* a followed repository does not post pushes from the list (it only remembers them). `feedfollow::commits` reads the newest commits of the default branch (conditional request) and posts the new ones as one push, oldest first; seen commits are `c:<sha>` rows in `feed_seen`, kept apart from the events in the prune so many events never push them out. The first read only remembers what is there, also for a feed made before this read. A webhook feed gets its pushes by webhook and skips this read.

### A webhook feed posted a line for every branch push.

GitHub and GitLab send a push event for each branch and cannot filter by branch. *Avoid:* `feeds.main_only` (default on) makes `feedhooks::take` call `off_main` before the event is built: it compares the push's branch with the default branch the event itself carries (never a hard-coded name), and passes the event when that name is missing. Only push events and branch create or delete events are dropped; a new event type that carries a branch needs its own case in `off_main`. A test in `feedhooks.rs` checks both providers and the queue (one for GitHub, one for GitLab).

### GitHub's public list of events leaves out most of each event.

A push in `/repos/<repo>/events` has no commits, and a pull request has no title, link or author. *Avoid:* `feedfollow::body` reads each part again from its own `url` (only `https://api.github.com/`), and a push from the compare API, so `feedhooks::github_post` gets the body the webhook sends. The list says `merged` and `created` where the webhook says `closed` and `submitted`. The hourly limit (60 without `GITHUB_TOKEN`) does not count toward stopping a feed. An unchanged answer (304) is free only with `GITHUB_TOKEN`; without it, it counts toward the 60. So the time between checks follows the number of followed repositories (`feedfollow::every`): a fixed 10 minutes used up the 60 at about 5 repositories, and the checks then stalled.

### Send latest and the next check posted one commit twice

Send latest queued the newest commit under its own key and did not remember it, so the check of the same round queued it again.
*Avoid:* every path that posts an item remembers it, but not as the first item of a feed. Test: `a_commit_sent_as_latest_is_not_posted_again`.

### Send latest dropped the events that waited.

It posted one GitHub event and remembered every event of the list, so events newer than the last timed check never posted. *Avoid:* a hand send remembers only what it sent, and does not keep the list's ETag; only a first read takes all. Test: `send_latest_keeps_the_waiting_events`.
