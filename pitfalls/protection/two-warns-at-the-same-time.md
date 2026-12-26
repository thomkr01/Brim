# Two punishments for one member ran at the same time

When: A step reads a count or state of a member and then acts on it.
Do: Hold the lock of that server and member (`WARNS`) from the read to the write.
Why: Two messages of one member are handled at the same time.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod links.

## Cases

### Two warns at the same time read the same count.

Auto Mod and Discord AutoMod warns read and wrote the warn count without a lock, so a burst skipped a warn action. *Avoid:* every warn path holds `WARNS` (one lock per server and member): Auto Mod, Discord AutoMod, Join Gate and `?warn`.
