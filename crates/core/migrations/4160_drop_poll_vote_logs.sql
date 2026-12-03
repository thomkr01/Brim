-- Poll votes have no log any more: a vote shows only in the poll's own count. The edited texts of
-- the two vote logs go. A channel saved for them stays in the config and is not read
-- (`lenient::map` drops an unknown event). Running it twice changes nothing.
DELETE FROM bot_messages WHERE key IN ('log.poll.poll_vote_added', 'log.poll.poll_vote_removed');
DELETE FROM bot_messages_undo WHERE key IN ('log.poll.poll_vote_added', 'log.poll.poll_vote_removed');
