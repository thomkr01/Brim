# A list, a download or a pattern had no upper limit

When: A list, a file, a body, a wait or a pattern comes from people or from outside.
Do: Give it a cap per item and a total per server or process, and say "and N more". Read bodies through `sites::read_capped`. Do heavy work outside shared locks and off the async threads.
Why: The usual size was small, so nobody asked about the largest.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, CI and release, joins and verification, restore and undo.

## Cases

### A download without a size cap could fill the bot's memory.

Ticket and modmail relays copied attachments with `.bytes` then `to_vec` (twice the size in memory). `Sites::fetch` read the whole body when Content-Length was missing. The phishing/NSFW list refresh read any size and took an empty or garbled 200 as the new list, switching those filters off for 12 hours. Only the IP list reader capped and refused a shrunk list. An out-of-memory restart wipes in-memory protection state.
*Avoid:* read outside bodies through `sites::read_capped` (Content-Length and running total), with a cap above the real source size (NSFW list about 18 MB: domain lists 64 MB, IP lists 20 MB). A failed first load is logged as an error (the filter is off). Refuse a refreshed list that lost over half its entries unless the next refresh brings a non-empty count within 10% of it (`sites::ShrinkGuard`, shared with IP lists). A list that is on but empty is retried after 1, 5 and 15 minutes, not 12 hours (`sites::next_refresh`). Ticket files are copied up to Discord's 25 MB per message in total; the rest is linked, and the staff message holding it is kept. The NSFW scan fetch goes through `Sites::fetch`.

### A re-invite list had no length cap.

The anti-nuke breach log and `/revert` reply listed every kicked member; a large nuke passed Discord's embed or message limit and was refused.
*Avoid:* lists of users in a log or reply go through `antinuke::capped` (10, then "and N more"). The nuke report and owner DM already use it.

### A total cap let one file past Discord's limit

Ticket copies were capped at 25 MiB for a whole message, but Discord takes at most 20 MiB per file without a boost. One large file failed the upload, and with it the whole message.
*Avoid:* check the limit for one item as well as the total, against Discord's "Uploading Files".
*Check:* `a_file_past_the_upload_limit_is_linked` (crates/bot/src/tickets/mod.rs).

### Hourly log files had no size cap.

A storm of errors could grow one hour's file to gigabytes on the volume Postgres shares. *Avoid:* `log::Capped` stops each hourly file at 100 MB with one notice line (stdout, capped by Docker, still has every line); 24 files keep the total bounded.

### Image decoding had a per-message limit but no global one.

The QR check read up to 3 images per message on blocking threads with no cap across messages, so a flood could run hundreds of 128 MB decodes at once. *Avoid:* a global semaphore (`qr::DECODE`, 2 slots) taken after the download (a slow host holds up no other server) and moved into the blocking task. A flood in one server can still slow QR checks in others; that is the heat system's job, and skipping the check when busy would be a bypass. A deleted message must not keep its place in the queue: MessageDelete, bulk deletes and channel or thread deletes mark it (`qr::deleted`, before any await in `events::run`), and no download or decode starts for it; a decode already running finishes and its codes still count, so a scam deleted at once is still acted on. The profile image decode already has a limit; the NSFW scan runs in a fixed set of workers.

### One shared queue let one server starve the others.

The NSFW scan's lanes were FIFO across all servers, and a full backlog dropped the oldest job of any server. *Avoid:* a queue shared by servers takes turns per server (`Scanner::take` serves the server served longest ago) and drops or moves from the server with the most jobs (`most_jobs`, for a full backlog and a full live lane alike). The per-member cap (4 live images) was already in.

### Regex cost had no per-server total.

Each pattern had a size cap, but 50 rules of 10 patterns and 50 words, kept compiled for every server, let one server load the shared bot. *Avoid:* one `RegexSet` per rule with `size_limit` and `dfa_size_limit`, and a server total (30 patterns, 300 words) checked at save under the server lock.

### The NSFW live lane had no per-member cap.

One member's flood filled the shared live lane. *Avoid:* at most 4 images per member wait live (`PER_MEMBER_LIVE`). The rest go to the backlog.
