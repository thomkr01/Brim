-- A data deletion keeps a server's newest ticket without the member (`user_id` becomes 0). What the
-- member did in that ticket (opened, closed) goes with them. Events of staff in the ticket stay. The
-- rule is here, not in the code, so it also holds when an older image runs the deletion.
CREATE FUNCTION ticket_forget_person() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM ticket_events
     WHERE guild_id = NEW.guild_id AND number = NEW.number AND actor_id = OLD.user_id;
    RETURN NULL;
END $$;
CREATE TRIGGER ticket_forget_person AFTER UPDATE OF user_id ON tickets FOR EACH ROW
    WHEN (NEW.user_id = 0 AND OLD.user_id <> 0) EXECUTE FUNCTION ticket_forget_person();

-- Tickets a deletion already left without their member: the open and close events of a person whose
-- deletion was done. The ticket no longer says who its member was, so staff events stay.
DELETE FROM ticket_events e USING tickets t, data_requests r
 WHERE t.guild_id = e.guild_id AND t.number = e.number AND t.user_id = 0
   AND e.action IN ('opened', 'closed')
   AND r.kind = 'delete' AND r.status = 'done' AND r.user_id = e.actor_id AND e.at < r.done_at;
