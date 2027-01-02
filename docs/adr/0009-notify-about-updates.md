# Notify about updates instead of installing them

The window asks GitHub for the latest release when it opens, and once a day while it stays open. A newer version is announced in a band the player can dismiss. **Download** opens the executable's address in their browser, and they replace the file themselves. Automatic checks are on by default and can be turned off. The command line never checks.

Fetcher runs as administrator, so an update it installed itself would get those rights too. The published checksum is in the same release as the executable and proves nothing if that release was tampered with. Installing updates safely needs a signing key kept away from GitHub, plus our own code to replace, restart and roll back a portable executable. Without a Windows code signing certificate, Smart App Control could still block the new file after the old one is gone.

For the same reason, no address from GitHub's answer is ever opened. Links are built from the version, which must be three plain numbers. A release without `ZZZ-Fetcher.exe` is not announced, so deleting that file is enough to withdraw one.
