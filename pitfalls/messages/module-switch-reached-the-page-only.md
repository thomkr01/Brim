# A module switch did not stop every part

When: You add a part, a runner step or a queue to a module.
Do: Read the module's switch just before the act, in the bot too.
Why: Only the page or only the first step read it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder, other modules.

## Cases

### A module switch must reach every reader of its parts

- The `modules` section holds the master switches of Server Joins, Messages and Logging (a missing switch is on). `GuildCfg::parse` applies them: Server Joins off turns Join Gate, Join Raid (with voice raids), Verification and the Raider List off in memory; Logging off makes `LogConfig::target` drop event logs. Stored part settings stay as they are.
- Readers of raw config were missed: the Raider List SQL queries, the dashboard web captcha, the Overview health list, and the standard channel set gate (`config_gate`), which would hide channels from @everyone while no verification ran. A part write that turned the module on also fired on a save of a part that was already on.
- *Avoid:* code that reads a part's `enabled` from raw JSON or SQL also reads `modules.<module>` (`brim_core::sections::module_of`). A write turns the module on only when it turns the part on from off, and then needs the `modules` bar (Trusted Admin with 2FA).

### A module switch was read only by the dashboard.

Stickies, feed rounds, GitHub events and form answers still ran with Messages or Forms off. *Avoid:* every runner of a module's parts reads the switch itself (see "A module switch must reach every reader of its parts"). A Send latest that a person asked for still posts: the event runner once marked its GitHub event done with the rest. Test: `send_latest_of_a_github_feed_posts_with_messages_off`.

### A queued trigger answer or `/tag` post still went out after Messages was turned off.

Schedules and stickies read the switch at send time, the other two only at queue time. *Avoid:* each runner step reads `modules.messages` just before it posts. The bot's runner reads the protection state with `protecting::now` (memory first), never only the database, and the dead-button grey-out skips a server while Brim protects it.
