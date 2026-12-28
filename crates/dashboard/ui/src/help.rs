//! "How it works" help per page: three short steps, shown in the side panel behind the header's "?".

/// The steps for a sidebar page key, if that page has help.
pub fn steps(page: &str) -> Option<&'static [&'static str]> {
    Some(match page {
        "embeds" => &[
            "Build a message with text, embeds and buttons, and save it under a name.",
            "Post it now, on a schedule, or let staff post it with its tag.",
            "The texts Brim sends by itself are on the Default messages page.",
        ],
        "reaction_roles" => &[
            "Make a post and add its menus: up to 5 button or drop-down menus, or one reaction menu. Pick the roles of each menu.",
            "Members press a button, pick from a menu or react to get or lose a role.",
            "Quarantined and timed-out members cannot pick roles. A member who has to verify picks roles after verifying.",
        ],
        "greetings" => &[
            "Turn greetings on and pick a channel. Empty posts in Discord's System Messages channel.",
            "Change the hello and the goodbye on the Messages tab. Goodbyes have their own switch and are off by default.",
            "A member who has to verify is greeted after verifying. When many members join at once, Brim greets them in one message.",
        ],
        "voice" => &[
            "Pick a channel to join. A member who joins it gets their own voice channel and is moved into it.",
            "The owner of the channel changes it with the control panel in the channel.",
            "Brim removes the channel when it is empty. When the owner leaves, another member can claim it.",
        ],
        "sticky_roles" => &[
            "When a member leaves, Brim keeps a list of their roles.",
            "When they rejoin, Brim gives the roles back. A member who has to verify gets them after verifying.",
            "Roles with dangerous permissions, permit roles, bot roles and roles above Brim are never given back. Add more roles to \"Roles never given back\".",
        ],
        "automod" => &[
            "Turn on the filters you want. Brim checks each message against them.",
            "A message that breaks a filter gets the action of that filter, and heat and strikes add up per member.",
            "Members, roles and channels on the Allow lists are left alone, and so are permits with Automod Immunity.",
        ],
        "whitelist" => &[
            "An allow list names members, roles, channels or webhooks that one feature leaves alone.",
            "Each list belongs to one feature. Add only what you trust.",
            "Immunity for staff is set per permit on the Permits page.",
        ],
        "joinraid" => &[
            "Brim counts the accounts that join in a short time. Set how many, and in how much time.",
            "When the count is reached, joiners get the raid action until the raid ends. With \"Suspicious accounts only\", only suspicious accounts count, and accounts that were made close together.",
            "Voice Raid on this page has its own switch. It looks for many members who join voice channels at once.",
        ],
        "catch" => &[
            "The golden channel is a channel that nobody should write in. Hacked accounts and spam bots often write in every channel.",
            "Anyone who writes there gets the action you pick, except the Owner, Extra Owners, Trusted Admins, members on its allow list and bots.",
            "It has its own switch, and it runs also when Moderation is off.",
        ],
        "revert" => &[
            "Pick a member, type how many hours back, and press Load. Brim lists what they did, such as bans, kicks and deleted channels and roles.",
            "Tick what to undo, then press Revert selected.",
            "To undo a settings change, use History. To bring back the whole server, use Backups.",
        ],
        "joingate" => &[
            "When someone joins, Brim checks them against every filter you turned on: account age, no avatar, username, advertising name, suspicious account, suspected spammer and bots.",
            "One matching filter is enough to stop them, unless \"Act only when every enabled filter matches\" is on.",
            "A stopped member gets that filter's trigger action (for example kick or ban). The Join Gate Log tab shows who was stopped and why.",
        ],
        "antinuke" => &[
            "Brim counts the dangerous actions each account does, such as bans, kicks and deleting channels, roles or webhooks, per minute and per hour.",
            "An account that goes past a limit is stopped: Brim quarantines it and undoes what it can (the Undone column in Rule coverage shows what).",
            "When several accounts are stopped in a short time, Panic Mode starts. Members with an exempt permit are not counted.",
        ],
        "panic" => &[
            "When several accounts are quarantined (Anti Nuke) or punished by Auto Mod in a short time, Brim treats it as an attack.",
            "Panic Mode starts. If \"Lock the server on trigger\" is on, the server is locked for a short time while the attack is contained. A count of 0 turns that trigger off.",
            "Afterwards Brim sends one report of who was contained and what was restored.",
        ],
        "permits" => &[
            "A permit is a set of things a staff member may do with Brim, such as moderating or changing settings.",
            "You give a permit to a person by their Discord user ID, never to a role.",
            "Brim checks the permit, not Discord permissions, so staff need no dangerous Discord rights.",
        ],
        "verification" => &[
            "A new member passes the verification step you choose: a captcha in Discord, in a DM or on the web, or a button.",
            "After a timeout or a quarantine the whole time limit starts again.",
            "If the verification channel is deleted, Brim makes it again and quarantines whoever deleted it. Extra Owners and Trusted Admins get one warning first.",
        ],
        "giveaways" => &[
            "Turn giveaways on, set what a new giveaway starts with, then click Start a giveaway. Brim posts it with an Enter button.",
            "Members press Enter and get a private answer. Brim checks the entry rules at the press and again for each winner at the draw. Quarantined members, Raider List entries and members the Join Gate caught never enter or win.",
            "At the end time Brim draws the winners, posts them and sends each one a DM. Reroll draws all winners again, Redraw replaces one; a past winner never wins the same giveaway again.",
            "Duplicate copies a giveaway into the Start form, and Save as template keeps its settings under a name. A plan starts a giveaway for you on a date or on repeat, and can wait until the last one has ended. Neither keeps an entry code.",
            "Change the look of each message on the Messages tab. Members whose permit has the Manage Giveaways permit perm, and Trusted Admins and up, run giveaways here and with the giveaway command.",
        ],
        "forms" => &[
            "A form asks members questions. Press New form, pick Application (staff accept or deny each response), Form (Brim only collects the answers) or a ready form, then change the questions and press Save.",
            "The preview shows the form on the website, in a Discord pop-up and in a DM. Advanced holds who can answer, how often, the open and close time, and anonymous answers.",
            "Read the responses on the Responses tab. Members whose permit has the Manage Forms permit perm, and Trusted Admins and up, make forms and decide on responses.",
        ],
        "feeds" => &[
            "Paste the address of a website, a YouTube channel, or a GitHub or GitLab repository, and pick the channel to post in. Brim finds a website's feed itself. The first check only remembers what is already there.",
            "A GitHub repository is followed with no setup; its posts can come some minutes late. For each event at once, or for the events of a GitLab project, pick the webhook under More options: you get an address and a secret to paste in the webhook settings. Events then post with the look of GitHub's own Discord webhook; pick which ones with the switches.",
            "Every 10 minutes Brim looks for new items and posts at most 3 per feed, through its webhook with the source's name and picture, as if the source posted them. Links to scam or NSFW sites are not posted.",
            "Change the message with Edit this message. A feed that fails 5 checks in a row stops and shows a warning on Overview: fix the cause, then click Send latest in its menu.",
        ],
        "lockdown" => &[
            "Lock one channel or the whole server, on a timer if you like.",
            "Brim takes the chat permissions away from your main roles (set them under Settings).",
            "Unlock gives back exactly what was locked, and nothing else.",
        ],
        _ => return None,
    })
}
