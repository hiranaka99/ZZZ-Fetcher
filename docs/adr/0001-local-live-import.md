# Connect Zenless Optimizer directly to ZZZ-Fetcher on the same PC

Live Import needs to deliver the starting inventory and subsequent changes throughout play, including upgrades, equipment changes and dismantling. ZZZ-Fetcher hosts a WebSocket on the loopback interface and Zenless Optimizer connects from the browser, keeping account data on the player's PC without a relay. This limits Live Import to the same PC and leaves the existing JSON export and upload workflow available.
