# The Update page showed no or the wrong changes

When: You change how the Update page lists builds, versions or changes.
Do: Read commits through `update::compare` (all pages). Take the text from the release body. Link a version through `update::version_url`. Show no command to run; name the part of DEPLOY.md. Test with a long gap between two releases.
Why: It was tried with one short, normal release.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, web app.

## Cases

### A version on the Update page linked to its commit, not its release.

The shared link part (`update::version_link`) was copied from the older list rows, which linked each build by its commit, and a reader of a version expects its release. *Avoid:* every version link goes through `update::version_url`: the release page of the tag for a listed release, the commit only for a build that is no release. A link names the thing its label names; the unit test and the e2e step check the target.

### The Update page showed a shell command for the owner to paste into the server.

A hijacked dashboard (or one changed in transit) could swap the command for a harmful one, and the owner would run it with full rights on the server. *Avoid:* the dashboard shows no command to run, in a page, a toast, an API error or a log line. It says what is wrong and names the section of DEPLOY.md in the Brim repository on GitHub, in plain text with no link (a link can be swapped too). The commands live only in DEPLOY.md.

### The Update page showed commit titles where a reader looks for patch notes, and the fix drew the release text in a new look.

Commit titles name build steps (tests, README, CI), not what changed for a user. The first fix drew the whole release text (headings, every area) under every release, a look the page never had. *Avoid:* the release text (the GitHub release body, `update::release_notes`, by tag) feeds the one list of changes the page already has (`changes`: small list, 10 lines, "and N more"), only under the new update and the running version; its bullets are the lines (`note_lines`, escaped, then `md::inline`). A release with no text falls back to its commit lines. New content for an existing part keeps that part's look and place.

### The Update page showed no change lines because it only knew merge commits.

`update::changes` listed a pull request only from a two-parent "Merge pull request #N" commit, but main has used squash merges since #335 ("Title (#N)", one parent), so every list was empty ("Newest" showed a hash only, Install rows had no lines). *Avoid:* `update::commit_change` reads both forms; a build's lines come from one compare of the oldest to the newest build, split at each build's commit (`changes_per_build`), so the list costs one GitHub call per new pair. The oldest listed build has no lines (its base is not in the list). The Running box shows the lines of the running build, not of every build it skipped. Same package: the Servers page takes `banner`, `owner` and `permissions` from Discord's `/users/@me/guilds` (no new scope), lists servers where the person may add the bot (owner, Manage Server or Administrator) as `addable`, and "Add to server" is `/auth/invite?guild_id=<digits>`, the existing invite with that server preselected (same scopes and permissions; a non-numeric id is ignored).

### The Update page showed no change lines once the listed releases spanned more than 250 commits.

GitHub's compare gives at most 250 commits per page. `changes_per_build` and `changes` give nothing for a cut list, so from about 2026-12-10 (the ten kept releases spanned 332 commits) no release had lines, and the Running box lost its changes too. Nothing said so on the page. *Avoid:* every commit compare goes through `update::compare`, which reads all pages (up to 1000 commits). A list still cut gives no lines, never wrong lines. A new GitHub list call reads its paging rules first.
