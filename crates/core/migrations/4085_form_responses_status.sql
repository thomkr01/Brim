-- The Forms page counts the open responses of each form and lists them by status, newest first.
CREATE INDEX form_responses_status ON form_responses (form_id, status, number);
