# Third-party software and credits

The MIT license in this repository covers original Saveborne material. Dependencies and third-party notices remain under their respective terms.

- [Rust dependencies](v6/core/Cargo.toml) and [resolved versions](v6/core/Cargo.lock). The bundled SQLite build comes through rusqlite and libsqlite3-sys.
- [Windows dependencies](v6/windows/winapp.yaml), [WebView2 license](v6/windows/assets/WEBVIEW2-LICENSE.txt) and [notices](v6/windows/assets/WEBVIEW2-NOTICE.txt).
- [Pairing dependencies](v6/windows/assets/PAIRING-LICENSES.txt) and [console metadata dependencies](v6/windows/assets/CONSOLE-CATALOG-NOTICES.txt).
- [rclone license](v6/windows/assets/RCLONE-LICENSE.txt) for optional legacy compatibility. No rclone executable is distributed here.

The Windows layout was independently implemented after studying [SCSKiller](https://github.com/BlueHeisenberg/SCSKiller) v1.4.9. Its UI code is not included.

Game and emulator names identify compatible software. Their names and artwork belong to their respective owners. Game files, cover images and third-party game database snapshots are not bundled in this repository.
