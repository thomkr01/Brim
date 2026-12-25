# One closed channel counted as the way in for sure

On a server whose only channel was a room for a few people, setup asked for the role of that room as the main role, and nobody could go on without one. On a server with no channel of its own, the Overview said that the Member role opens no channel, because the notes of the setup named the new Information channels.
*Avoid:* nothing on the server tells the one real channel of a small server from a private room, so setup asks and the person may go on without a role (`channel_access::Other::rooms`). The Overview row for it has a Keep (`way_in::ONE_ROOM`). Never guess that it is private: then new members stay outside and nobody is told. Information is to read and proves nothing about a way in (`shut_out`).
*Check:* `one_closed_channel_is_asked_about` (the role picked, and the setup without it), `a_server_with_no_channels_has_no_row`.
