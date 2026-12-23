-- How many members the pass over the members left out because a join raid caught them: they verify
-- by themselves, and the setup can say how many they are. Additive.
ALTER TABLE verify_started ADD COLUMN pass_raiders INT NOT NULL DEFAULT 0;
