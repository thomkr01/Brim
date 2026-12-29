# One flag meant two things

When: A switch or a status text is changed by a person and also by a timer or a job.
Do: Keep "a person switched it off" apart from "waits". A save resets the same run state as switching on.
Why: One column was there already.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A lasting note and passing errors shared one text.

A trigger rule's `issue` held the note of a deleted channel and also the last answer's error, so the next answer in another channel wiped the note. *Avoid:* a note that only one event may end stays when another writer sets the text (`msgrun::issue` keeps it as the last line). Test: `an_answer_keeps_the_note_of_a_deleted_channel`.

### A restore sent a schedule at once.

Relinking a remade channel set `next_at = now`, which matched no line, so the runner picked any recent "once" line and could send it a second time. *Avoid:* a rule switched back on gets its real next time (`msgsched::next_of`); a "once" run is matched loosely only while marked as waiting out a pause (`waiting_once`).

### A schedule edit kept `waiting_once`.

The dashboard save reset `due_messages` and `issue` but not `waiting_once`, so after a "once" run waited out a pause, the first run of the new schedule was skipped with a wrong reason. *Avoid:* a save resets every run-state column the bot's enable path resets.

### One flag held "staff switched it off" and "waits for its open time".

The open job set `forms.open` on again at `opens_at`, also for a form staff had switched off later. *Avoid:* a job that turns a thing on checks that a person did not turn it off; `forms::update` drops `opens_at` when the form is saved off.
