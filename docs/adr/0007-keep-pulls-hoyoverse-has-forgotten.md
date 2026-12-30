# Keep pulls HoYoverse has forgotten in the export file

HoYoverse lists about six months of pulls, so an export that only holds the current list slowly loses the player's history. Before a run replaces an export, Fetcher reads its pulls, asks only for newer ones, and writes both. There is no separate archive: the file the player already backs up and uploads stays the only copy, and choosing another file starts a new history.

The file has no UID, so accounts are told apart by when their Agents were obtained, or by a pull that is in both lists. Saved pulls are joined only when nothing can be missing in between: the channel was last read within 150 days, or HoYoverse's list still reaches back to that read. Reading stops at a saved pull only if it is at least six hours older than the last read, because pulls appear in the list about an hour late.

If replacing the file would lose a pull, it is first copied to `<name>-old-pulls.json`. This also covers a run with the option off, a run where Search History was never opened, and a history written by a newer version. A duplicate file is a smaller harm than pulls nobody can get back.

Fetcher reads the destination file again when it saves, because that file can appear or change during a run.
