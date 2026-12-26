# A raw request missed a part that Discord needs

When: You write a request to Discord that twilight does not make.
Do: Set a timeout and the `DiscordBot` User-Agent. Match what twilight does not know by its number. Check the answer: a 200 can keep the old image.
Why: The library did these parts in silence.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### Discord answers 200 and keeps the old image.

`PATCH /guilds/{g}/members/@me` with avatar data Discord cannot use (`data:image/png;base64,AAAA`) answers 200 with the old avatar.
*Avoid:* after setting an image, check that the answer carries an image hash; no hash is "rejected" (`profile::apply`). The member object has no `bio` (only the PATCH answer has it), so the dashboard shows the bio from its own last accepted change, unless the bot rejoined since or the last change got no answer.

### Outgoing HTTP needs a timeout.

The raw reqwest client had none, so one hung call could hold a lockdown or rule sync forever. The dashboard's and the MCP server's Discord clients had none either. Ticket attachment copies used a bare `reqwest::get`, so one hung download held the ticket reply.
*Avoid:* every client gets a timeout (15 s in `automod/src/discord_api.rs`, the dashboard's and the MCP's Discord client); ticket attachment copies use the bot's shared client (`Api::client`). The vendored twilight waits for Discord's limits ([discord-api/slowed-down-only-after-a-refusal.md](discord-api/slowed-down-only-after-a-refusal.md)). Never call `reqwest::get` or `Client::new` outside tests.

### Raw requests need a real User-Agent.

Without `User-Agent: DiscordBot (...)` Cloudflare answers 403 / error 1010.
*Avoid:* every reqwest client that talks to Discord (bot, dashboard, MCP) sets `DiscordBot (<repo url>, <version>)`.

### twilight 0.18 has no soundboard audit types.

Types 130-132 arrive as `AuditLogEventType::Unknown(n)`. Matching `Unknown(132)` would silently stop matching once a later twilight names the variant.
*Avoid:* match a type twilight does not name by its number (`t if u16::from(t) == 132`), as `antinuke::watched` does.
