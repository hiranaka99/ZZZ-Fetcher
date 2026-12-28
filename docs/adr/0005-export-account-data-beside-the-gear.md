# Send account data beside the gear, in the JSON file and Live Import

Pull and farming features in Zenless Optimizer need items, Bangboo and signal channels, which the game sends at login along with the gear. The ZOD file carries them in one extra `accountData` block, which other importers ignore. Live Import sends the same block in its own `account_data` message.

Account data uses the game's IDs instead of optimizer keys, so new game content is passed on before either app knows it. It never affects whether a capture is complete or an inventory is valid, and it stays out of the `snapshot` and `delta` order. A game update that hides part of it must not cost players their gear.

Live Import v1 closes the connection on messages it doesn't know, in both apps. Raising the protocol version would force everyone to update both at once. Instead, Fetcher lists `account-data` in the build metadata of `serverVersion`, which older optimizers treat as plain text, and only sends it to a tab that asks. The block itself is open: readers ignore fields they don't know, so new parts need no further negotiation.
