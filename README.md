# Saveborne

**Game save backups and synchronization for Windows 11 PCs and handhelds.**

Saveborne finds emulator saves, keeps encrypted backup history and launches games through Steam. The Windows app uses WinUI 3 and C++/WinRT with a Rust core.

> [!WARNING]
> **Early preview.** Keep independent copies of your saves. Try recovery with a disposable profile first. A full Steam round trip between a PC and handheld still needs real-device testing.

[Build on Windows](BUILD.md) · [Connect a handheld](#connect-a-handheld) · [Report an issue](https://github.com/999marvin/Saveborne-Windows/issues) · [MIT license](LICENSE)

## Using Saveborne

| Task | Where to start |
| --- | --- |
| Find games | Refresh **Games** or add a save location manually. |
| Back up one game | Open the game’s **…** menu and choose **Back up now**. Review versions in **Backup history**. |
| Sync several games | Use **SmartSync** for eligible saves. Check **Activity** for skipped games and conflicts. |
| Launch through Steam | Review **Launch setup**, then choose **Add to Steam**. Saveborne checks progress before launch and tracks the game for backup after exit. |
| Customize your library | Rename a game, choose artwork or adjust its crop. Online artwork uses your own SteamGridDB API key. |

The library includes adapters for Cemu, Dolphin, Lichii and supported Quiver installations. Some games appear before their first save. A detected ROM alone cannot be backed up.

For RetroRewind, automatic setup looks for the WiiCompiled installation that owns the save. If an old command still opens WheelWizard, check **Launch setup → Use installed RetroRewind.exe**.

## Connect a handheld

1. Set up the same game and compatible emulator or port on both devices. Close the game.
2. On the device with your latest progress, [configure Google Drive](BUILD.md#google-drive) and back up the game to the cloud. Wait for verification.
3. On the same local network, open **Pairing → Connect another device**. Enter the temporary code on the second device during setup.
4. Sign in to the same Drive account on the second device and select the same vault. Review the destination and backup timestamp before applying a save.
5. Check your in-game progress before playing further. Wait for the upload to finish after closing the game before switching devices.

Pairing does not install games, transfer ROMs or sign another device into Google. Automatic restore is limited to supported save layouts. If both copies changed, keep both backups until you have identified the progress you want.

## Public preview

The [0.6.125 Windows preview](https://github.com/999marvin/Saveborne-Windows/releases/tag/v0.6.125-preview) is an unsigned x64 installer. For Google Drive, [supply your own desktop app registration](BUILD.md#google-drive). If you already use a private build, install the private 0.6.125 update and open Saveborne once on each device. Wait for a newer public version before switching installers. The public updater checks [GitHub Releases](https://github.com/999marvin/Saveborne-Windows/releases) without a GitHub token. Only compatible Windows installer assets are offered. Older private builds use a different update feed.

Game covers, WiiTDB and PlayStation catalog snapshots, account details and Google application credentials are excluded. [Local catalog imports](BUILD.md#optional-title-catalogs) are supported.

> [!NOTE]
> **AI development disclosure.** OpenAI Codex wrote the code under the maintainer’s direction. The maintainer chooses features, tests builds on Windows and manages releases.

## Feedback

Include your Windows version, Saveborne version, emulator, steps and expected result. Remove personal paths and identifiers. Keep saves, credentials, pairing codes, recovery keys and crash dumps private.

## License

Original Saveborne code is available under the [MIT License](LICENSE). Third-party components retain their own licenses. See [third-party notices](THIRD_PARTY.md).
