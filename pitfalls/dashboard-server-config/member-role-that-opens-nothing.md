# Setup made a Member role that opened none of the channels

On a server where each channel is closed to everyone and open to a role of its own ("Verified"), setup made a Member role, left the closed channels closed, and said that all is well. New members saw only Information. The check asked if @everyone may see channels on the server and not in the channels. It also took Connect on a text channel for a way in, and it asked the notes of a finished setup, which a first setup does not have. A role with only Mention @everyone was left out as dangerous, though many servers have that on the role for all members.

*Avoid:* ask the planned end of the setup what a verified member can do: write in a text channel, connect to a voice channel, and only in channels that Brim did not make. When only another role opens the channels, ask for that role before the first change.

*Check:* the tests `a_role_that_opens_each_channel_is_asked_for` and `a_server_to_read_is_set_up`.
