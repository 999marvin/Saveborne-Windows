# Build Saveborne for Windows

Use Windows 11 x64, Visual Studio 2022 C++ tools, a Windows SDK, CMake 3.24 or newer and the Rust MSVC toolchain supporting the 2024 edition. Install the x64 Windows App Runtime 1.8 and WebView2 runtime.

Restore the pinned packages in [winapp.yaml](v6/windows/winapp.yaml) with the Windows App Development CLI in `v6/windows`. Use the resulting projection directory containing `include`, `lib/x64` and `bin/x64`. Open a Visual Studio x64 developer shell with `makepri.exe` on PATH. From the repository root, replace the three paths below with the files on your machine.

```powershell
cmake -S v6/windows -B build/windows -G "Visual Studio 17 2022" -A x64 `
  "-DSAVEBORNE_WINUI_SDK_DIR=<restored .winapp directory>" `
  "-DSAVEBORNE_WINUI_CONTROLS_PRI=<full path to Microsoft.UI.Xaml.Controls.pri>" `
  "-DSAVEBORNE_WEBVIEW2_CORE_DLL=<full path to runtimes/win-x64/native_uap/Microsoft.Web.WebView2.Core.dll>" `
  -DSAVEBORNE_ENABLE_UI_PROBES=OFF
cmake --build build/windows --config Release --target SaveborneWinUI --parallel 1
```

Open `build/windows/fluent/Release/Saveborne.exe` with its launchers, resources and DLLs beside it. The app uses the current Windows user’s Saveborne profile. Use a separate Windows account for isolated testing if you already have saves managed by Saveborne.

## Focused console tests

```powershell
cargo test --locked --manifest-path v6/core/Cargo.toml --lib --features experimental-restore,experimental-steam-publication -- game_catalog:: updates:: launch_discovery:: --test-threads=1
```

These tests exercise synthetic discovery, catalog and update cases. They do not prove that Steam or Google Drive work on your machine.

## Google Drive

Local backup does not require Google. For Drive, configure your own Google Cloud project with the Drive API enabled and a desktop OAuth client. Use the same application registration on both devices. The app requests the `drive.file` scope.

Create `%LOCALAPPDATA%\Saveborne\GoogleApp\Saveborne.Google.json` outside the repository. Copy the desktop client's `client_id` and `client_secret` fields into a flat JSON object. Leave out the surrounding `installed` object and all other fields. Never include your account tokens or commit this file.

Restart Saveborne and sign in from **Cloud**. An existing vault may be unavailable to a different OAuth application. Verify access before relying on recovery.

## Optional title catalogs

After the app has created its local `Catalog-v1` directory, close Saveborne and use the import utility with your own metadata. Replace the first path with your existing catalog folder.

```powershell
cargo run --locked --manifest-path v6/core/Cargo.toml --bin catalog_import -- "C:\path\to\Catalog-v1" wiitdb "C:\path\to\wiitdb.txt" "Local Wii titles"
```

PlayStation modes include `playstation:psp`, `playstation:ps3`, `playstation:vita`, `playstation:ps4` and `playstation:ps5`. Provide a JSON array with `namespace`, `platform`, `external_id` and `title` for each game. Use `sony-disc` for PSP and `sony-title` for the other platforms.

## Distribution

Before distributing Windows binaries, review third-party redistribution terms, ship required notices, and verify installation and upgrade behavior. Public packages must exclude Google registration files, account data, keys and saves.
