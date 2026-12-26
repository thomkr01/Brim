# A verification click got no answer, a late one, or one to guess

When: You change the verify button, the captcha or its answer check.
Do: Defer first and edit the answer. Map each failure to a text that names the cause. Count wrong answers per code (3). Draw each captcha shape whole.
Why: Slow work and errors stood before the answer.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### A captcha answer could be guessed without limit.

A wrong answer only said "Wrong answer" and kept the code alive until it expired, so a script could try many readings of one image. Also a real font draws `l` as a bar like `I`, and the answer ignores case, so `i`, `l`, `I`, `L`, `O`, `o`, `0` must stay out of the answer set.
*Avoid:* every answer check counts wrong answers per code and drops the code after `verify::MAX_TRIES` (3); the member presses Verify for a new image. When a font changes, check which characters look alike in it before they can be an answer. The image captcha and simple sum share one answer path (`app.captchas`, the code modal), so both get the limit; web verification uses Turnstile.

### A captcha decoy could be drawn cut off at the image edge.

Spread decoys were centred anywhere, so some were cut at an edge, and a test asserting a clear corner failed at random.
*Avoid:* keep every drawn shape whole inside the image (`captcha::glyph` clamps the turned box 1 px inside). A test of random output asserts only what holds for every draw, checked over many draws.

### Verify answered after the grant, and errors left no answer.

Verify Start and the solved captcha ran `self_grant` (reads, a member PATCH in the busy member bucket, logs) before `create_response`, and every `?` went to `events::handle`, which only logs. During a raid, or for a member in another quarantine, Discord showed "This interaction failed". Same hidden reason: a failed ticket close always said "check that the bot can send files", and `note add` with closed DMs said only "Could not DM you" although the note was saved. *Avoid:* slow work after a click runs after a defer and edits the answer; a failure is mapped to text that names the cause (`verify::grant_failed`, the `send` refusal or `http_err::why`). A DM challenge waits at most `DM_WAIT`.
