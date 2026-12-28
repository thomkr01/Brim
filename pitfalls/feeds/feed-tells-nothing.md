# A feed did not say that it was refused, or had nothing to test with

When: You add a feed kind, a webhook route or a check of a feed.
Do: Count refusals with their reason. Offer "Send latest". The add form asks for one link and names the source from it. Find the feed file from a page. Show the name from each delivery. Try it with a feed that has nothing new.
Why: It was tried with a feed that worked.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules, web app.

## Cases

### A feed address had to be the feed file itself.

Staff paste a site's normal address, and the add failed with "this is not an RSS or Atom feed". *Avoid:* `feed::find` reads the page and takes the feed its `<link rel="alternate">` names. The found address goes through `check_url` and the same guarded client as a typed one (public names only, https on 443, redirect, time and size limits), one hop only.

### A feed log line showed "Feed: GitHub (``)".

A webhook feed stores no address (GitHub or GitLab calls Brim), and its repository name came only with the first event that posts, after the "Feed Connected" line was queued; `feed_label` printed the empty address in a code span. *Avoid:* take the name from every signed delivery, the ping too (`feedhooks::take`), and from the pasted link when the feed is added (`repo_of`, `gitlab_path`); `label_of` leaves out an empty address, and one equal to the name. The poster name of posts stays GitHub or GitLab. Test: `a_label_never_shows_an_empty_address`.

### A followed GitHub repository that stopped wrote no "Feed Broken" log.

The dashboard reads followed repositories and only marked the feed; the log was in the bot's RSS round, which never sees them. *Avoid:* each place that stops a feed also logs it; the dashboard queues `feed_broken_log` with the change. Tests: `a_followed_repository_that_stops_queues_its_log_once`, `a_stopped_followed_repository_is_logged`.

### Check now said nothing, and a new feed posted nothing to test with.

The first check only remembers items, and Check now on a webhook feed did nothing. *Avoid:* Send latest posts the newest item (website, YouTube) or the newest event of a switched-on kind (GitHub, followed or webhook: the public events list, at most 5 events read), even one posted before, under a new delivery key. One at a time per feed (refused while one waits), not counted as a failed check. GitLab webhook feeds and private repositories say how to test instead (GitLab's Test button, GitHub's Recent Deliveries > Redeliver).

### Nothing showed that GitHub or GitLab called a feed and was refused.

A wrong secret, a paused feed or a deleted feed all answered a bare 404, so a webhook still set at the provider failed without a sign in the dashboard. *Avoid:* `feedhooks::refused` counts each refusal in `feed_refused` (count, reason, time; never the body, a header or the address). A row exists only for an id that is a webhook feed now, or was one: `feeds::delete` leaves a row with `gone` set, and the id is never used again, so that is the only link to the server. A call to any other id writes nothing, so counting ids fills no table. At most 3 writes a minute per id; rows older than 90 days go at the next delete. A signed call, a new secret or "Hide" sets the count to 0. Anyone can call `/hooks/feed/<id>`, so the warning is a hint (it can be false) and shows only a count, the reason and the feed's own name.

### Send latest failed with "Server error" on a feed with nothing waiting.

`feeds::ask` read `asked = 'test'` into a `bool`, but `asked` is null when no request waits, and a comparison with null is null: sqlx failed with "unexpected null" (HTTP 500), so the button failed on nearly every feed. *Avoid:* a boolean made from a nullable column is wrapped in `coalesce(…, false)` or `exists(…)`, or decoded as `Option<bool>`; `ask_row` is tested on a feed with `asked` null. The other tuple-bool reads in the dashboard, bot and core were checked: they use `exists`, `coalesce`, `IS NOT NULL` or NOT NULL columns.

### The add form of a feed asks for one link

**Also:** the add form asks for one link. `guess_kind` (`feeds.rs`) names the source from it (YouTube @handle, channel id or youtube.com page; github.com; gitlab.com; else RSS). YouTube's own `/feeds/` links are RSS. A self-hosted GitLab cannot be told from a website, so "More options" keeps a Source list (Detect from the link, RSS or Atom, YouTube, GitHub, GitLab). The server still gets an explicit `kind`, so no safety rule changed.
