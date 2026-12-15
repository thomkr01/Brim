# Messages

[Back to the README](../README.md)

<p align="center"><img src="images/messages.png" alt="A custom message with a live preview" width="100%"></p>

## Default messages

The Default messages page edits every text that Brim sends. You see a live preview of the Discord message while you type. Empty a message and save it to get Brim's default text back. This also works for feed messages and the reaction role post.

## Custom messages

A custom message has text, up to 10 embeds and buttons. You type straight into the message. Brim posts it and edits the posted copy in place when you change it.

- **Schedules** post a saved message on a timetable, or after a number of member messages.
- **Triggers** answer words in member messages.
- **Sticky messages** stay at the bottom of a channel.
- **Buttons** can do things: open a form, enter a giveaway, or answer in private.
- `/tag` posts a custom message.

The **Automation** tab lists every schedule, trigger, sticky message and tag of the server in one place. Open a row to change it on the Automation tab of its message.

## Commands

Brim answers slash commands and the prefix form, for example `t!help`. See [Commands](commands.md).

## Webhooks

The Webhooks page posts feeds from GitHub, GitLab and other services into a channel. A GitHub or GitLab webhook feed can send one event type, for example Releases, to another channel: open the feed and use Advanced. The address and secret stay the same. Under Advanced, "Only the main branch" is on by default: Brim posts a push only when it goes to the repository's main branch, so pushes to other branches stay out of the channel. Pull requests and the other events are not affected. Turn it off to post every push.

Next: [Community](community.md)
