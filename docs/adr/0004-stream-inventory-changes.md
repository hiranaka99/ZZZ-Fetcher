# Send a full inventory followed by verified changes

The existing ZOD file omits Drive Disc identifiers, so two identical discs cannot reliably be distinguished across upgrades or removals. Live Import uses stable item identifiers within each verified account and leaves the ZOD file format unchanged.

Fetcher sends a complete, validated inventory snapshot as soon as both the connection and the inventory are ready. It then sends verified changes during play. If the browser reconnects or misses an update, a fresh snapshot brings it up to date without replaying every change.

If Fetcher itself misses game data and cannot reconstruct the inventory, reconnecting the browser would only repeat stale data. Mark the inventory out of date and suspend updates until Fetcher can verify a complete snapshot, requesting a fresh login when necessary.
