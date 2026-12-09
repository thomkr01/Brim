-- A deleted form left its button on panels, and the panel then failed to save or preview. The
-- delete now takes the button off; this takes off the ones deleted before.
UPDATE form_panels p SET forms = (SELECT coalesce(array_agg(f), '{}') FROM unnest(p.forms) f
                                  WHERE EXISTS (SELECT 1 FROM forms WHERE id = f)),
       message = coalesce((SELECT jsonb_agg(b) FROM jsonb_array_elements(p.message) b
                           WHERE EXISTS (SELECT 1 FROM forms WHERE id = (b->>'form')::bigint)), '[]'::jsonb)
WHERE EXISTS (SELECT 1 FROM unnest(p.forms) f WHERE NOT EXISTS (SELECT 1 FROM forms WHERE id = f));
