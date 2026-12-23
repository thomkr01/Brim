# The setup message was lost when Discord failed

The bot marked the server as greeted and then sent the owner the message with the setup button. A Discord error or a restart between the two lost the message for good, because the mark said it was sent.

*Avoid:* a message that must arrive is a job. The mark and the job are written in one transaction (`welcome::greet`), and the queue tries again until Discord took it (`greet_job`).

*Check:* the tests of `welcome.rs`.
