# Keep the last validated inventory and preserve local optimizer work

An incomplete scan can look like missing gear, and the file export supplies default lock and trash values even when the game values are unknown. Live Import updates verified game data only, preserving saved builds, local plans and flags. If any inventory section is missing or any item fails validation, the optimizer keeps the last good inventory and reports the problem until a complete, validated snapshot arrives.

At first import, the player resolves ambiguous matches before linking the account. Unmatched local gear stays in the database. Only linked gear is eligible for automatic removal, either after confirmed dismantling or when a later complete, validated snapshot shows it is gone. A saved build keeps the missing position empty, even if another item has identical stats.

Concurrent imports and local equipment edits can overwrite each other. Only one tab applies live updates at a time, and actions that would conflict with those updates remain disabled until the player turns off Live Import. Planning and saving builds remain available.
