# Link a game account to a specific optimizer database slot

Zenless Optimizer has four database slots, and a new login can change the game account during a run. After the player reviews and approves the first import, the optimizer remembers the account link. Automatic updates pause unless Fetcher verifies the account ID and the linked slot is active.

An unrecognized account needs its own review. If Fetcher cannot verify the account ID, the player can turn off Live Import and import a JSON file manually.

Each account links to one slot per optimizer site. Reassignment requires an explicit **Unlink**, which preserves the inventory and saved builds. Clearing a slot also clears its account link.
