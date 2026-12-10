-- The DM and Website ways to answer a form do nothing yet. They were on by default, so a form
-- showed two ways that did not work. Both are off now and the pop-up is on, the one way that works
-- (a form with only DM or Website on could not be answered). Each way comes back when it is built.
UPDATE forms SET body = jsonb_set(body, '{ways}', '{"popup": true, "dm": false, "web": false}')
WHERE body ? 'ways';
-- A template keeps the form under its own "body" key.
UPDATE form_templates SET body = jsonb_set(body, '{body,ways}', '{"popup": true, "dm": false, "web": false}')
WHERE body->'body' ? 'ways';
