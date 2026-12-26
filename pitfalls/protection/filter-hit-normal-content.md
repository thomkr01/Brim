# A filter or a downloaded list hit normal content

When: You add a word, a host, a list or a score that deletes or punishes by itself.
Do: Ask for more than one sign (whole word and bait word and unofficial host). List all official hosts of the brand. Refuse list entries that are too broad. Warn when an enabled list is empty.
Why: One weak sign was enough.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Auto Mod links.

## Cases

### "Loaded" meant any IP list.

`IpLists::loaded` was true with only the Tor list, so VPN and hosting addresses passed silently. *Avoid:* the refresh warns for each enabled list that is still empty.

### A downloaded domain list could hold an entry that hits normal chat.

The phishing and NSFW lists come from a third-party repo with no guard, so an entry like `discord.com` or `co.uk` would act on normal links in every server. *Avoid:* `SiteList::parse` refuses and logs `too_broad` entries: a fixed list of sites chat links to (and their subdomains), bare shared hosting suffixes, and two-label country suffixes.

### The Nitro/Steam word check sent innocent members to the Raider List.

The word check matched "freenitro" inside other words and fed the Raider List as scam proof. *Avoid:* the words count only as whole words, with a bait word and an unofficial host. Only a bad site or a login QR code counts as Raider List proof.

### The scam-link filter hit Discord's own image links.

`is_nitro_steam_scam` did not list `discordapp.net` (`media.discordapp.net`), `discord.gift`, `discord.new` or `discordstatus.com` as official, so the host check ("contains discord, not official") flagged them. Each hit is `malicious` (full heat, not skipped by the automod permit) and counts as Raider List scam evidence. *Avoid:* a brand-host check lists every official domain of that brand. The scam words now count only as whole words, together with a bait word and an unofficial host (see `automod-links.md`).
