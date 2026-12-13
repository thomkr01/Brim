-- A GitHub or GitLab webhook feed posts a push only when it goes to the repository's default branch.
-- On for every feed; staff can turn it off per feed.
ALTER TABLE feeds ADD COLUMN main_only BOOLEAN NOT NULL DEFAULT true;
