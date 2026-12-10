-- The DM and Website ways to answer a form do nothing yet. They were on by default, so a form
-- showed two ways that did not work. Both are off now; each comes back when it is built. The
-- pop-up keeps its own setting.
UPDATE forms SET body = jsonb_set(jsonb_set(body, '{ways,dm}', 'false'), '{ways,web}', 'false')
WHERE body ? 'ways';
-- A template keeps the form under its own "body" key.
UPDATE form_templates SET body = jsonb_set(jsonb_set(body, '{body,ways,dm}', 'false'), '{body,ways,web}', 'false')
WHERE body->'body' ? 'ways';
