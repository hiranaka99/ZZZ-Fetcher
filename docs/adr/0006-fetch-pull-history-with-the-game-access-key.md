# Fetch pull history from HoYoverse with the game's own access key

The game shows Search History on a web page, so reading game traffic cannot give the pulls. It does show the temporary access key the game receives for that page. When the player opts in, Fetcher uses the key for the same requests the page makes. This is the first time the app contacts a server, so it is off by default, says so in the setting, and starts only when the player opens Search History.

The other trackers copy the page's address from the game's browser cache. We take the key from the captured connection instead: it is certain to belong to the account being captured, needs no search for the game's folder, and cannot be an old one.

The key stands for the player's account, so it stays in memory, goes only to HoYoverse, and never appears in logs or errors. Pulls are saved per channel only when a channel was read to its end or to the pulls already saved ([ADR 0007](0007-keep-pulls-hoyoverse-has-forgotten.md)), because a tracker cannot tell a gap from a streak without pulls.
