//! Game names and image metadata only. Never authorizes save/snapshot access.
use super::*;
use crate::{ConfigurationStore, LibraryTarget, SaveborneConfiguration};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
const TITLE_URL: &str = "https://raw.githubusercontent.com/Laf111/CEMU-Batch-Framework/master/resources/WiiU-Titles-Library.csv";
const API: &str = "https://www.steamgriddb.com/api/v2/";
const IMAGE_LIMIT: usize = 8 * 1024 * 1024;
const LOCAL_IMAGE_LIMIT: usize = 16 * 1024 * 1024;
fn center()->f64{0.5}
fn profile_status(error: crate::ConfigurationError) -> u32 {
    match error {
        crate::ConfigurationError::Changed => 106,
        crate::ConfigurationError::InvalidKey | crate::ConfigurationError::Authentication => 21,
        crate::ConfigurationError::UnsafePath => 105,
        _ => 104,
    }
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MediaTarget {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub title_id: String,
    #[serde(default)]
    pub platform: String,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArtKind {
    Heroes,
    Grids,
    Logos,
    Icons,
}
impl ArtKind {
    fn endpoint(self) -> &'static str {
        match self {
            Self::Heroes => "heroes",
            Self::Grids => "grids",
            Self::Logos => "logos",
            Self::Icons => "icons",
        }
    }
}
fn secret<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum MediaAction {
    RefreshTitles { #[serde(default)] platforms: Vec<String> },
    /// Offline display labels only, including games absent from local discovery.
    Labels { ids: Vec<String> },
    /// Offline selected-image metadata only. Never resolves or downloads art.
    Cached { target: MediaTarget },
    LocalImage {
        target: MediaTarget,
        path: PathBuf,
        expected_path: String,
        expected_crop: [f64; 2],
        crop_x: f64,
        crop_y: f64,
    },
    /// Fetch Steam roles without changing the inspector image or crop settings.
    SteamAssets { target: MediaTarget },
    Search { target: MediaTarget, query: String },
    Settings,
    SetKey {
        #[serde(deserialize_with = "secret")]
        api_key: Zeroizing<String>,
    },
    Resolve {
        target: MediaTarget,
    },
    Browse {
        target: MediaTarget,
        kind: ArtKind,
        #[serde(default)]
        game_id: Option<u64>,
    },
    Select {
        target: MediaTarget,
        kind: ArtKind,
        game_id: u64,
        asset_id: u64,
        #[serde(default="center")]crop_x:f64,
        #[serde(default="center")]crop_y:f64,
    },
    Reset {
        target: MediaTarget,
    },
}
#[derive(Clone, Serialize, Deserialize)]
struct Asset {
    id: u64,
    url: String,
    thumb: String,
    kind: ArtKind,
    game_id: u64,
}
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub(super) fn client() -> Result<reqwest::blocking::Client, u32> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .user_agent("Saveborne/6")
        .build()
        .map_err(|_| 101)
}
pub(super) fn body(response: reqwest::blocking::Response, limit: usize) -> Result<Vec<u8>, u32> {
    if !response.status().is_success() {
        return Err(if response.status() == 401 || response.status() == 403 {
            100
        } else {
            101
        });
    }
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(102);
    }
    let mut bytes = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| 101u32)?;
    if bytes.len() > limit {
        return Err(102);
    }
    Ok(bytes)
}
fn cdn_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && matches!(
                url.host_str(),
                Some("cdn2.steamgriddb.com" | "cdn.steamgriddb.com")
            )
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}
fn api(client: &reqwest::blocking::Client, key: &str, path: &str) -> Result<Value, u32> {
    if key.is_empty() {
        return Err(100);
    }
    let response = client
        .get(format!("{API}{path}"))
        .bearer_auth(key)
        .send()
        .map_err(|_| 101u32)?;
    let value: Value = serde_json::from_slice(&body(response, 1024 * 1024)?).map_err(|_| 102u32)?;
    if value["success"] != true || !value["data"].is_array() {
        return Err(102);
    }
    Ok(value["data"].clone())
}
fn folded(value: &str) -> String {
    value.case_fold().filter(|c| c.is_alphanumeric()).collect()
}
fn games(client: &reqwest::blocking::Client, key: &str, name: &str) -> Result<Vec<Value>, u32> {
    let mut url = reqwest::Url::parse("https://www.steamgriddb.com/api/v2/search/autocomplete/")
        .map_err(|_| 102u32)?;
    url.path_segments_mut()
        .map_err(|_| 102u32)?
        .pop_if_empty()
        .push(name);
    let path = url.as_str().strip_prefix(API).ok_or(102u32)?;
    let rows = api(client, key, path)?;
    Ok(rows
        .as_array()
        .ok_or(102u32)?
        .iter()
        .take(20)
        .filter_map(|row| {
            let id = row["id"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= u32::MAX as u64)?;
            let name = row["name"].as_str().filter(|s| text(s, 512))?;
            Some(json!({"id":id,"name":name}))
        })
        .collect())
}
fn assets(
    client: &reqwest::blocking::Client,
    key: &str,
    kind: ArtKind,
    game: u64,
) -> Result<Vec<Asset>, u32> {
    assets_dimensions(client,key,kind,game,None)
}
fn assets_dimensions(client:&reqwest::blocking::Client,key:&str,kind:ArtKind,game:u64,dimensions:Option<&str>)->Result<Vec<Asset>,u32>{
    if game == 0 || game > u32::MAX as u64 {
        return Err(102);
    }
    let rows = api(
        client,
        key,
        &format!(
            "{}/game/{game}?types=static&nsfw=false&humor=false{}",
            kind.endpoint(),dimensions.map(|d|format!("&dimensions={d}")).unwrap_or_default()
        ),
    )?;
    Ok(rows
        .as_array()
        .ok_or(102u32)?
        .iter()
        .filter_map(|row| {
            let id = row["id"].as_u64().filter(|n| *n > 0)?;
            let url = row["url"].as_str().filter(|s| cdn_url(s))?;
            if !matches!(row["mime"].as_str(), Some("image/png" | "image/jpeg")) {
                return None;
            }
            let thumb = row["thumb"].as_str().filter(|s| cdn_url(s)).unwrap_or(url);
            Some(Asset {
                id,
                url: url.into(),
                thumb: thumb.into(),
                kind,
                game_id: game,
            })
        })
        .take(24)
        .collect())
}
pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16)? == b"IHDR" {
        return Some((
            u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?),
            u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?),
            "png",
        ));
    }
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut offset = 2;
    while offset + 4 <= bytes.len() {
        if bytes[offset] != 0xff {
            return None;
        }
        while bytes.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *bytes.get(offset)?;
        offset += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let size = u16::from_be_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?) as usize;
        if size < 2 || offset.checked_add(size)? > bytes.len() {
            return None;
        }
        if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
            let h = u16::from_be_bytes(bytes.get(offset + 3..offset + 5)?.try_into().ok()?) as u32;
            let w = u16::from_be_bytes(bytes.get(offset + 5..offset + 7)?.try_into().ok()?) as u32;
            return Some((w, h, "jpg"));
        }
        offset += size;
    }
    None
}
fn existing_image(path: &Path, bytes: &[u8]) -> Result<bool, u32> {
    let Some(metadata) = checked_metadata(path).map_err(|_| 105u32)? else { return Ok(false); };
    single_link(path, &metadata).map_err(|_| 105u32)?;
    if !metadata.is_file() || metadata.len() != bytes.len() as u64 { return Err(104); }
    let existing = std::fs::read(path).map_err(|_| 104u32)?;
    if Sha256::digest(&existing) != Sha256::digest(bytes) { return Err(104); }
    Ok(true)
}
// The host pins the private artwork root. Publish a complete new image without
// replacing a racing writer or any existing file, on either supported platform.
fn publish_image(from: &Path, to: &Path) -> Result<(), u32> {
    checked_local_path(from).map_err(|_| 105u32)?;
    checked_local_path(to).map_err(|_| 105u32)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32; }
        let native = |path: &Path| -> Result<Vec<u16>, u32> {
            let normal: PathBuf = path.components().collect();
            let mut extended = std::ffi::OsString::from(r"\\?\");
            extended.push(normal);
            let text = extended.encode_wide().chain(Some(0)).collect::<Vec<_>>();
            if text.len() > 32767 { return Err(105); }
            Ok(text)
        };
        let from = native(from)?;
        let to = native(to)?;
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 8) } == 0 { return Err(104); }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" { fn renameat2(oldfd: i32, old: *const std::ffi::c_char, newfd: i32, new: *const std::ffi::c_char, flags: u32) -> i32; }
        let from = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| 105u32)?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| 105u32)?;
        if unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) } != 0 { return Err(104); }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    return Err(104);
    #[cfg(unix)]
    std::fs::File::open(to.parent().ok_or(105u32)?).and_then(|f| f.sync_all()).map_err(|_| 104u32)?;
    Ok(())
}
struct PendingImage(PathBuf);
impl Drop for PendingImage {
    fn drop(&mut self) {
        // Only this randomly named, create-new cache staging file is eligible.
        // Never remove the content-addressed image or a linked/redirected file.
        if let Ok(Some(metadata)) = checked_metadata(&self.0) {
            if metadata.is_file() && single_link(&self.0, &metadata).is_ok() { let _ = std::fs::remove_file(&self.0); }
        }
    }
}
fn cache_image(root: &Path, bytes: &[u8]) -> Result<PathBuf, u32> {
    cache_image_with(root, bytes, |file, bytes| file.write_all(bytes))
}
fn cache_image_with(root: &Path, bytes: &[u8], write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>) -> Result<PathBuf, u32> {
    if bytes.len() > LOCAL_IMAGE_LIMIT { return Err(102); }
    let (w, h, extension) = image_dimensions(bytes)
        .filter(|(w, h, _)| {
            *w > 0
                && *h > 0
                && *w <= 8192
                && *h <= 8192
                && (*w as u64) * (*h as u64) <= 32 * 1024 * 1024
        })
        .ok_or(102u32)?;
    let _ = (w, h);
    let name = format!("{:x}.{extension}", Sha256::digest(bytes));
    let mut path = root.join(name);
    checked_local_path(&path).map_err(|_| 105u32)?;
    let occupied = match existing_image(&path, bytes) {
        Ok(true) => return Ok(path),
        Ok(false) => false,
        Err(104) => true,
        Err(code) => return Err(code),
    };
    let mut nonce = [0; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| 104u32)?;
    // Older versions could leave a partial image at the canonical name. Keep
    // that occupied file intact and publish the verified replacement separately.
    if occupied { path = root.join(format!("{:x}-{:032x}.{extension}", Sha256::digest(bytes), u128::from_le_bytes(nonce))); }
    let stage = root.join(format!("image-{:032x}.pending", u128::from_le_bytes(nonce)));
    checked_local_path(&stage).map_err(|_| 105u32)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&stage).map_err(|_| 104u32)?;
    let pending = PendingImage(stage);
    let written = write(&mut file, bytes).and_then(|_| file.sync_all());
    drop(file);
    written.map_err(|_| 104u32)?;
    existing_image(&pending.0, bytes)?.then_some(()).ok_or(104u32)?;
    match publish_image(&pending.0, &path) {
        Ok(()) => {},
        Err(code) => if !existing_image(&path, bytes)? { return Err(code); },
    }
    Ok(path)
}
impl GameCatalog {
    pub(super) fn media_get(&self, key: &str) -> Result<Option<String>, u32> {
        self.db
            .query_row("SELECT value FROM catalog_media WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|_| 104)
    }
    pub(super) fn media_put(&self, key: &str, value: &str) -> Result<(), u32> {
        if key.len() > 256 || value.len() > 16384 {
            return Err(102);
        }
        self.db.execute("INSERT INTO catalog_media VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value]).map_err(|_|104u32)?;
        Ok(())
    }
    fn import_names(&mut self, bytes: &[u8]) -> Result<usize, u32> {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(b';')
            .has_headers(false)
            .flexible(true)
            .from_reader(bytes);
        let mut names = std::collections::BTreeMap::new();
        // The upstream CSV contains Windows-1252 bytes, including in unused
        // notes. Decode only the required fields so notes cannot reject all games.
        for (index, row) in reader.byte_records().enumerate() {
            if index >= 50_000 {
                return Err(102);
            }
            let row = row.map_err(|_| 102u32)?;
            let (Some(raw), Some(title)) = (row.get(0), row.get(1)) else {
                continue;
            };
            let Ok(raw) = std::str::from_utf8(raw) else { continue };
            let raw = raw.trim().trim_matches('\'');
            let title = match std::str::from_utf8(title) {
                Ok(text) => std::borrow::Cow::Borrowed(text),
                Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(title).0,
            };
            let title = title.trim();
            if raw.len() != 16 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) || !text(title, 512) {
                continue;
            }
            names
                .entry(raw.to_ascii_uppercase())
                .or_insert_with(|| title.to_owned());
        }
        if names.is_empty() {
            return Err(102);
        }
        let games = names
            .into_iter()
            .map(|(id, title)| CatalogGame {
                identity: GameIdentity {
                    namespace: "nintendo-title".into(),
                    platform: "wii-u".into(),
                    external_id: id,
                },
                title,
                source: CatalogSource::Catalog,
                provenance: "CEMU Batch Framework Wii U title catalog".into(),
            })
            .collect::<Vec<_>>();
        let mut generation = self.generation().map_err(|_| 104u32)?;
        for batch in games.chunks(1000) {
            generation = self
                .upsert(generation, batch, &[], &[])
                .map_err(|_| 104u32)?;
        }
        self.media_put("wiiu-loaded", &now().to_string())?;
        Ok(games.len())
    }
    fn ensure_names(&mut self) -> Result<(), u32> {
        let loaded = self
            .media_get("wiiu-loaded")?
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if now().saturating_sub(loaded) < 7 * 86400 {
            return Ok(());
        }
        let attempted = self
            .media_get("wiiu-attempt-v2")?
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if now().saturating_sub(attempted) < 600 {
            return Ok(());
        }
        // Do not inherit the previous reader's failure cooldown after upgrading.
        self.media_put("wiiu-attempt-v2", &now().to_string())?;
        let bytes = body(
            client()?.get(TITLE_URL).send().map_err(|_| 101u32)?,
            8 * 1024 * 1024,
        )?;
        self.import_names(&bytes)?;
        Ok(())
    }
    pub(super) fn title_for(&self, identity: &GameIdentity) -> Result<Option<String>, u32> {
        let id = identity.id().map_err(|_| 102u32)?;
        let title: Option<String> = self
            .db
            .query_row(
                "SELECT title FROM games WHERE game_id=?1 AND priority>=40",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| 104u32)?;
        match title.filter(|s|text(s,512)){Some(title)=>Ok(Some(title)),None=>self.wiitdb_title(identity)}
    }
    pub(crate) fn enrich_discovery_names(
        &mut self,
        targets: &mut [LibraryTarget],
        config: &SaveborneConfiguration,
    ) -> Result<(), u32> {
        for target in targets.iter_mut(){
            if target.game.is_none(){
                let raw=target.title_id.to_ascii_uppercase();let platform=if raw.starts_with("CUSA"){Some("ps4")}else if raw.starts_with("PPSA"){Some("ps5")}else{None};
                if let Some(platform)=platform{target.game=crate::title_identity::sony(platform,&raw,&target.name,CatalogSource::Legacy);}
            }
            if target.game.is_none() && ["lichii","yuzu","suyu","ryujinx"].iter().any(|name|target.emulator.eq_ignore_ascii_case(name)){
                let raw=target.title_id.to_ascii_uppercase();
                let platform=if raw.starts_with("040"){Some("switch-2")}else if raw.starts_with("010"){Some("switch")}else{None};
                if let Some(platform)=platform{target.game=crate::title_identity::nintendo(platform,&raw,&target.name,CatalogSource::Legacy,"Emulator title identifier");}
            }
        }
        let mut platforms=targets.iter().filter_map(|t|t.game.as_ref()).map(|g|g.identity.platform.clone()).filter(|p|matches!(p.as_str(),"switch"|"switch-2")).collect::<std::collections::BTreeSet<_>>();
        if targets.iter().any(|t|["lichii:","yuzu:","suyu:","ryujinx:"].iter().any(|prefix|t.id.starts_with(prefix))){platforms.insert("switch".into());platforms.insert("switch-2".into());}
        for platform in platforms{let _=self.refresh_console_titles(&platform,false);}
        let ps=targets.iter().filter(|target|config.target_display_name(&target.id).is_none()).filter_map(|target|target.game.as_ref()).filter(|game|matches!(game.identity.platform.as_str(),"ps4"|"ps5") && matches!(game.source,CatalogSource::Legacy)).map(|game|game.identity.clone()).collect::<Vec<_>>();
        let _=self.refresh_playstation_titles(&ps,false);
        let custom_names=config.discovery_settings().ok().map(|settings|settings.custom.into_iter().filter(|row|!row.name.eq_ignore_ascii_case(&row.title_id)).map(|row|row.id).collect::<std::collections::BTreeSet<_>>()).unwrap_or_default();
        if targets.iter().any(|t| {
            t.game.as_ref().is_some_and(|g| {
                g.identity.platform == "wii-u" && matches!(g.source, CatalogSource::Legacy)
            })
        }) {
            let _ = self.ensure_names();
        }
        for target in targets {
            if config.target_display_name(&target.id).is_some() {
                continue;
            }
            if let Some(game) = &mut target.game {
                if matches!(game.source, CatalogSource::Legacy) {
                    if let Some(title) = self.title_for(&game.identity)? {
                        if !matches!(game.identity.platform.as_str(),"ps4"|"ps5") || !custom_names.contains(&target.id){target.name = title.clone();}
                        game.title = title;
                        game.source = CatalogSource::Catalog;
                        game.provenance = "Cached title catalog".into();
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn enrich_rom_names(&mut self,roms:&mut [crate::rom_library::RomGame],config:&SaveborneConfiguration){
        let ps=roms.iter().filter(|rom|config.target_display_name(&rom.id).is_none()).filter_map(|rom|super::title_sources::playstation_identity(&rom.platform,&rom.title_id)).collect::<Vec<_>>();let _=self.refresh_playstation_titles(&ps,false);
        for platform in roms.iter().filter(|r|!r.title_id.is_empty()).map(|r|r.platform.as_str()).filter(|p|matches!(*p,"switch"|"switch-2")).collect::<std::collections::BTreeSet<_>>(){let _=self.refresh_console_titles(platform,false);}
        if roms.iter().any(|r|r.platform=="wii-u"){let _=self.ensure_names();}
        for rom in roms{
            if let Some(name)=config.target_display_name(&rom.id){rom.name=name.into();continue}
            let namespace=if rom.platform=="psp"{"sony-disc"}else if matches!(rom.platform.as_str(),"ps3"|"vita"|"ps4"|"ps5"){"sony-title"}else if matches!(rom.platform.as_str(),"wii"|"gamecube") && matches!(rom.title_id.len(),4|6){"nintendo-disc"}else{"nintendo-title"};
            let identity=GameIdentity{namespace:namespace.into(),platform:rom.platform.clone(),external_id:rom.title_id.to_ascii_uppercase()};
            if let Ok(Some(title))=self.title_for(&identity){rom.name=title;}
        }
    }
}
fn valid_target(target: &MediaTarget) -> bool {
    text(&target.id, 1024)
        && text(&target.name, 512)
        && target.title_id.len() <= 256
        && target.platform.len() <= 64
}
fn resolved_name(db: &mut GameCatalog, target: &MediaTarget) -> String {
    if target.platform == "wii-u" && target.name.starts_with("Wii U ") {
        let _ = db.ensure_names();
        let identity = GameIdentity {
            namespace: "nintendo-title".into(),
            platform: "wii-u".into(),
            external_id: target.title_id.to_ascii_uppercase(),
        };
        if let Ok(Some(title)) = db.title_for(&identity) {
            return title;
        }
    }
    target.name.clone()
}
// A remote ID can suggest a display-label lookup, never a save destination or
// compatibility decision. Unknown/ambiguous formats retain their exact ID.
fn label_identity(id: &str) -> Option<GameIdentity> {
    let (adapter, raw)=id.split_once(':')?;
    let (namespace,platform)=match adapter {
        "cemu" => ("nintendo-title","wii-u"),
        "dolphin-wii" => ("nintendo-title","wii"),
        "citra" | "azahar" => ("nintendo-title","3ds"),
        "lichii" if raw.starts_with("04") => ("nintendo-title","switch-2"),
        "lichii" | "yuzu" | "suyu" | "ryujinx" if raw.starts_with("01") => ("nintendo-title","switch"),
        "ppsspp" => ("sony-disc","psp"),
        "rpcs3" => ("sony-title","ps3"),
        "vita3k" => ("sony-title","vita"),
        "shadps4" | "ps4" => ("sony-title","ps4"),
        "ps5" => ("sony-title","ps5"),
        _ => return None,
    };
    if matches!(platform,"ps4"|"ps5"){return super::title_sources::playstation_identity(platform,raw);}
    let identity=GameIdentity{namespace:namespace.into(),platform:platform.into(),external_id:raw.to_ascii_uppercase()};
    identity.id().ok()?;Some(identity)
}
pub(crate) fn offline_labels(parent:&Path, config:&SaveborneConfiguration, ids:&[String])->Result<Value,u32>{
    if ids.len()>5000 || ids.iter().any(|id|!text(id,1024)){return Err(102);}
    let db=GameCatalog::open(&parent.join("Catalog-v1"),false).ok();
    let custom=config.discovery_settings().ok().map(|settings|settings.custom).unwrap_or_default();
    let labels=ids.iter().map(|id|{
        let name=config.target_display_name(id).map(str::to_owned)
            .or_else(||custom.iter().find(|row|row.id==*id).map(|row|row.name.clone()).filter(|name|text(name,512)))
            .or_else(||label_identity(id).and_then(|identity|{let db=db.as_ref()?;db.title_for(&identity).ok().flatten().or_else(||db.wiitdb_recovery_caption(&identity).ok().flatten())}))
            .unwrap_or_else(||id.clone());
        json!({"id":id,"name":name})
    }).collect::<Vec<_>>();
    Ok(json!({"labels":labels}))
}
fn resolved_game(
    db: &GameCatalog,
    http: &reqwest::blocking::Client,
    key: &str,
    target: &MediaTarget,
    name: &str,
) -> Result<(Option<u64>, Vec<Value>), u32> {
    let cache = format!("sgdb:{:x}", Sha256::digest(target.id.as_bytes()));
    if let Some(id) = db
        .media_get(&cache)?
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
    {
        return Ok((Some(id), Vec::new()));
    }
    let rows = games(http, key, name)?;
    let exact = rows
        .iter()
        .filter(|r| folded(r["name"].as_str().unwrap_or("")) == folded(name))
        .collect::<Vec<_>>();
    let selected = if exact.len() == 1 {
        exact[0]["id"].as_u64()
    } else {
        None
    };
    if let Some(id) = selected {
        db.media_put(&cache, &id.to_string())?;
    }
    Ok((selected, rows))
}
fn cached_image(path:&Path)->bool{
    checked_local_path(path).is_ok() && checked_metadata(path).ok().flatten().is_some_and(|m|m.is_file() && m.len()>0 && m.len()<=LOCAL_IMAGE_LIMIT as u64) && path.extension().and_then(|s|s.to_str()).is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(),"png"|"jpg"|"jpeg"))
}
fn steam_assets(parent:&Path,config:&SaveborneConfiguration,db:&mut GameCatalog,target:&MediaTarget,name:&str)->Result<Value,u32>{
    let cache=parent.join("Catalog-v1").join("Artwork");let target_hash=format!("{:x}",Sha256::digest(target.id.as_bytes()));let mut result=Vec::new();
    // The user's selected hero takes priority. Its original/crop are never edited.
    if let Some(path)=config.target_artwork(&target.id).filter(|p|cached_image(Path::new(p))){result.push(json!({"kind":"hero","path":path}));}
    let key=config.artwork_api_key().map(|s|Zeroizing::new(s.to_owned()));
    let known=db.media_get(&format!("sgdb:{target_hash}"))?.and_then(|s|s.parse::<u64>().ok()).filter(|n|*n>0 && *n<=u32::MAX as u64);
    let http=if key.is_some(){Some(client()?)}else{None};
    let game=match known{Some(id)=>Some(id),None=>match(&http,&key){(Some(http),Some(key))=>resolved_game(db,http,key,target,name)?.0,_=>None}};
    let Some(game)=game else{return Ok(json!({"assets":result,"status":if key.is_some(){"choose_game"}else{"key_required"},"missing":5-result.len()}));};
    db.media_put(&format!("sgdb:{target_hash}"),&game.to_string())?;let mut failures=0;
    for(role,kind,dimensions)in[("hero",ArtKind::Heroes,None),("portrait",ArtKind::Grids,Some("600x900,660x930")),("wide",ArtKind::Grids,Some("460x215,920x430")),("logo",ArtKind::Logos,None),("icon",ArtKind::Icons,None)]{
        if result.iter().any(|row|row["kind"]==role){continue;}
        let entry=format!("steam-art:{target_hash}:{game}:{role}");
        if let Some(path)=db.media_get(&entry)?.filter(|s|cached_image(Path::new(s))){result.push(json!({"kind":role,"path":path}));continue;}
        let fetched=(||->Result<PathBuf,u32>{let(http,key)=match(&http,&key){(Some(h),Some(k))=>(h,k),_=>return Err(100)};let available=assets_dimensions(http,key,kind,game,dimensions)?;
            let selected=available.first().ok_or(103u32)?;let bytes=body(http.get(&selected.url).send().map_err(|_|101u32)?,IMAGE_LIMIT)?;let(w,h,extension)=image_dimensions(&bytes).ok_or(102u32)?;
            if role=="portrait" && w>=h || role=="wide" && w<=h || role=="icon" && extension!="png"{return Err(102)}cache_image(&cache,&bytes)
        })();
        match fetched{Ok(path)=>{db.media_put(&entry,path.to_str().ok_or(105u32)?)?;result.push(json!({"kind":role,"path":path}));},Err(_)=>failures+=1}
    }
    Ok(json!({"assets":result,"status":if failures==0{"ready"}else{"partial"},"missing":failures}))
}
// Apply only the chosen image/crop to the latest authenticated profile. A cloud
// worker may have committed history or refreshed credentials during the download.
// Never replay its old configuration, or overwrite another choice for this game.
fn commit_artwork(
    store: &ConfigurationStore,
    key: &[u8],
    baseline: &SaveborneConfiguration,
    id: &str,
    path: Option<&Path>,
    crop: (f64, f64),
) -> Result<(), u32> {
    for attempt in 0..5 {
        let (mut current, revision) = match store.load(key) {
            Ok(Some(value)) => value,
            Ok(None) => return Err(21),
            Err(crate::ConfigurationError::Busy) => {
                std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1)));
                continue;
            }
            Err(error) => return Err(profile_status(error)),
        };
        if current.target_artwork(id) != baseline.target_artwork(id)
            || current.artwork_crop(id) != baseline.artwork_crop(id)
            || current.artwork_api_key() != baseline.artwork_api_key()
            || current.backup_key_context().map_err(profile_status)?
                != baseline.backup_key_context().map_err(profile_status)?
        {
            return Err(106);
        }
        current.set_cached_artwork(id, path).map_err(profile_status)?;
        current.set_artwork_crop(id, crop.0, crop.1).map_err(profile_status)?;
        match store.save(&current, key, Some(&revision)) {
            Ok(_) => return Ok(()),
            Err(crate::ConfigurationError::Changed | crate::ConfigurationError::Busy) => {
                std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1)));
            }
            Err(error) => return Err(profile_status(error)),
        }
    }
    Err(106)
}
pub(crate) fn run_profile_media(
    parent: &Path,
    key: &[u8],
    action: MediaAction,
) -> Result<Value, u32> {
    let store = ConfigurationStore::open_existing(parent).map_err(profile_status)?;
    let (mut config, revision) = store.load(key).map_err(profile_status)?.ok_or(21u32)?;
    if let MediaAction::Labels{ids}=&action{return offline_labels(parent,&config,ids);}
    if let MediaAction::RefreshTitles{platforms}=&action{
        if platforms.len()>10 || platforms.iter().any(|p|!matches!(p.as_str(),"wii-u"|"wii"|"gamecube"|"switch"|"switch-2"|"psp"|"ps3"|"vita"|"ps4"|"ps5")){return Err(102);}
        let folder=parent.join("Catalog-v1");
        checked_local_path(&folder).map_err(|_|104u32)?;
        if checked_metadata(&folder).map_err(|_|104u32)?.is_none(){match std::fs::create_dir(&folder){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err(104)}}
        let mut db=GameCatalog::open(&folder,true).map_err(|_|104u32)?;
        let force=platforms.is_empty();
        let requested=if force{vec!["wii-u".into(),"wii".into(),"switch".into(),"switch-2".into(),"psp".into(),"ps3".into(),"vita".into(),"ps4".into(),"ps5".into()]}else{platforms.clone()};
        let reports=requested.into_iter().map(|platform|{
            let result=match platform.as_str(){
                "wii-u"=>db.ensure_names(),
                "wii"|"gamecube"=>Ok(()),
                _=>db.refresh_console_titles(&platform,force).map(|_|()),
            }.and_then(|_|{let stored=if matches!(platform.as_str(),"wii"|"gamecube"){"wii-gamecube"}else{platform.as_str()};db.db.query_row("SELECT count(*) FROM games WHERE platform=?1",[stored],|r|r.get::<_,i64>(0)).map_err(|_|104u32)});
            match result{
            Ok(count)=>json!({"platform":platform,"entries":count,"status":0}),
            Err(code)=>json!({"platform":platform,"entries":0,"status":code}),
        }}).collect::<Vec<_>>();
        return Ok(json!({"sources":reports}));
    }
    if matches!(action, MediaAction::Settings) {
        return Ok(json!({"configured":config.artwork_api_key().is_some()}));
    }
    if let MediaAction::SetKey { api_key } = action {
        config
            .set_artwork_api_key(api_key.trim())
            .map_err(|_| 102u32)?;
        store
            .save(&config, key, Some(&revision))
            .map_err(profile_status)?;
        return Ok(json!({"configured":config.artwork_api_key().is_some()}));
    }
    let target = match &action {
        MediaAction::Resolve { target }
        | MediaAction::Cached { target }
        | MediaAction::LocalImage { target, .. }
        | MediaAction::SteamAssets { target }
        | MediaAction::Search { target, .. }
        | MediaAction::Browse { target, .. }
        | MediaAction::Select { target, .. }
        | MediaAction::Reset { target } => target.clone(),
        _ => return Err(102),
    };
    if !valid_target(&target) {
        return Err(102);
    }
    if let MediaAction::LocalImage { path, expected_path, expected_crop, crop_x, crop_y, .. } = &action {
        // The native picker pins the previewed file until this commit finishes.
        // Do not overwrite another selection made while the preview was open.
        if config.target_artwork(&target.id).unwrap_or("") != expected_path
            || config.artwork_crop(&target.id) != (expected_crop[0], expected_crop[1])
        {
            return Err(106);
        }
        if !(0.0..=1.0).contains(crop_x) || !(0.0..=1.0).contains(crop_y)
            || !path.is_absolute() || !cached_image(path)
        {
            return Err(102);
        }
        let metadata = checked_metadata(path).map_err(|_| 105u32)?.ok_or(105u32)?;
        single_link(path, &metadata).map_err(|_| 105u32)?;
        let mut bytes = Vec::new();
        std::fs::File::open(path).map_err(|_| 105u32)?
            .take(LOCAL_IMAGE_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|_| 105u32)?;
        if bytes.len() as u64 != metadata.len() { return Err(105); }
        let root = parent.join("Catalog-v1").join("Artwork");
        let original = cache_image(&root, &bytes)?;
        commit_artwork(&store, key, &config, &target.id, Some(&original), (*crop_x, *crop_y))?;
        return Ok(json!({"path":original,"crop_x":crop_x,"crop_y":crop_y,"status":"cached"}));
    }
    if matches!(action,MediaAction::Cached{..}) {
        let (x,y)=config.artwork_crop(&target.id);
        return Ok(json!({"path":config.target_artwork(&target.id).unwrap_or(""),"crop_x":x,"crop_y":y,"status":"cached"}));
    }
    if let MediaAction::Search{query,..}=&action {
        if !text(query.trim(),256){return Err(102)}
        let api_key=Zeroizing::new(config.artwork_api_key().ok_or(100u32)?.to_owned());
        return Ok(json!({"status":"choose_game","games":games(&client()?,&api_key,query.trim())?,"assets":[]}));
    }
    let mut db = GameCatalog::open(&parent.join("Catalog-v1"), true).map_err(|_| 104u32)?;
    let name = resolved_name(&mut db, &target);
    if matches!(action,MediaAction::SteamAssets{..}){return steam_assets(parent,&config,&mut db,&target,&name);}
    if let MediaAction::Reset { .. } = action {
        commit_artwork(&store, key, &config, &target.id, None, (0.5, 0.5))?;
        return Ok(json!({"name":name,"path":"","status":"reset"}));
    }
    if matches!(action, MediaAction::Resolve { .. }) {
        if let Some(path) = config.target_artwork(&target.id) {
            if checked_local_path(Path::new(path)).is_ok()
                && checked_metadata(Path::new(path))
                    .ok()
                    .flatten()
                    .is_some_and(|m| m.is_file() && m.len() > 0 && m.len() <= LOCAL_IMAGE_LIMIT as u64)
            {
                let (x,y)=config.artwork_crop(&target.id);return Ok(json!({"name":name,"path":path,"status":"cached","crop_x":x,"crop_y":y}));
            }
        }
        if config.artwork_api_key().is_none() {
            return Ok(json!({"name":name,"path":"","status":"key_required"}));
        }
    }
    let api_key = Zeroizing::new(config.artwork_api_key().ok_or(100u32)?.to_owned());
    let http = client()?;
    // An explicit choice from the picker must not depend on re-resolving the
    // original fallback/incorrect game name before browsing or applying it.
    let (found, choices) = match &action {
        MediaAction::Select{..}|MediaAction::Browse{game_id:Some(_),..}=>(None,Vec::new()),
        _=>resolved_game(&db, &http, &api_key, &target, &name)?,
    };
    let (kind, game) = match &action {
        MediaAction::Browse { kind, game_id, .. } => (*kind, game_id.or(found)),
        MediaAction::Select { kind, game_id, .. } => (*kind, Some(*game_id)),
        _ => (ArtKind::Heroes, found),
    };
    let Some(game) = game else {
        return Ok(
            json!({"name":name,"path":"","status":"choose_game","games":choices,"assets":[]}),
        );
    };
    let available = assets(&http, &api_key, kind, game)?;
    if matches!(action, MediaAction::Browse { .. }) {
        return Ok(
            json!({"name":name,"status":"ready","kind":kind,"game_id":game,"games":choices,"assets":available}),
        );
    }
    let selected = match action {
        MediaAction::Select { asset_id, .. } => available.iter().find(|a| a.id == asset_id),
        _ => available.first(),
    }
    .ok_or(103u32)?;
    let bytes = body(
        http.get(&selected.url).send().map_err(|_| 101u32)?,
        IMAGE_LIMIT,
    )?;
    let cache = parent.join("Catalog-v1").join("Artwork");
    checked_local_path(&cache).map_err(|_| 105u32)?;
    if !checked_metadata(&cache)
        .map_err(|_| 105u32)?
        .is_some_and(|m| m.is_dir())
    {
        return Err(105);
    }
    let path = cache_image(&cache, &bytes)?;
    let (x,y)=match &action{MediaAction::Select{crop_x,crop_y,..}=>(*crop_x,*crop_y),MediaAction::Resolve{..}=>config.artwork_crop(&target.id),_ =>(0.5,0.5)};
    commit_artwork(&store, key, &config, &target.id, Some(&path), (x, y))?;
    db.media_put(
        &format!("sgdb:{:x}", Sha256::digest(target.id.as_bytes())),
        &game.to_string(),
    )?;
    Ok(json!({"name":name,"path":path,"status":"cached","asset_id":selected.id,"game_id":game,"crop_x":x,"crop_y":y}))
}

#[cfg(test)]
mod artwork_tests {
    use super::*;
    #[test]
    fn local_image_survives_source_removal_and_offline_reposition() {
        use base64::Engine as _;
        let f = Fixture::new();
        let key = [b'4'; 64];
        let store = ConfigurationStore::open(&f.0).unwrap();
        let config = SaveborneConfiguration::fresh().unwrap();
        store.save(&config, &key, None).unwrap();
        let root = f.0.join("Catalog-v1").join("Artwork");
        std::fs::create_dir_all(&root).unwrap();
        let path = f.0.join("Hero.PNG");
        let bytes = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap();
        let request = |path: &Path, old: &str, crop: [f64; 2], x: f64| {
            let action = serde_json::from_value(json!({"action":"local_image","path":path,
                "target":{"id":"custom:fixture","name":"Fixture","title_id":"","platform":""},
                "expected_path":old,"expected_crop":crop,"crop_x":x,"crop_y":0.8})).unwrap();
            run_profile_media(&f.0, &key, action)
        };
        std::fs::write(&path, b"invalid").unwrap();
        assert_eq!(request(&path, "", [0.5;2], 0.1), Err(102));
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(request(&path, "", [0.5;2], 1.5), Err(102));
        let result = request(&path, "", [0.5;2], 0.2).unwrap();
        let cached = result["path"].as_str().unwrap();
        assert_eq!(Path::new(cached).parent(), Some(root.as_path()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(request(Path::new(cached), "", [0.5;2], 0.1), Err(106));
        request(Path::new(cached), cached, [0.2,0.8], 0.9).unwrap();
        assert_eq!(request(Path::new(cached), cached, [0.2,0.8], 0.1), Err(106));
        let (saved, _) = ConfigurationStore::open_existing(&f.0).unwrap().load(&key).unwrap().unwrap();
        assert_eq!(saved.target_artwork("custom:fixture"), Some(cached));
        assert_eq!(saved.artwork_crop("custom:fixture"), (0.9,0.8));
        assert_eq!(std::fs::read(cached).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
        assert_eq!(saved.backup_key().unwrap(), config.backup_key().unwrap());
    }
    #[test]
    fn artwork_commit_keeps_concurrent_sync_settings_and_other_game_presentation(){
        let f=Fixture::new();let key=[b'4';64];let baseline=SaveborneConfiguration::fresh().unwrap();
        let store=ConfigurationStore::open(&f.0).unwrap();store.save(&baseline,&key,None).unwrap();
        let (mut current,revision)=store.load(&key).unwrap().unwrap();
        current.set_enabled("custom:other",false).unwrap();
        current.set_game_sessions(&Default::default()).unwrap();
        let other=f.0.join("other.png");std::fs::write(&other,b"other artwork").unwrap();
        current.set_cached_artwork("custom:other",Some(&other)).unwrap();
        let revision=store.save(&current,&key,Some(&revision)).unwrap();
        crate::edit_profile_target_settings(&f.0,&key,&f.0,&revision,crate::TargetEdit::Rename{id:"custom:other".into(),name:Some("Renamed during sync".into())}).unwrap();
        let revision=store.load(&key).unwrap().unwrap().1;
        let image=f.0.join("selected.png");std::fs::write(&image,b"selected artwork").unwrap();
        commit_artwork(&store,&key,&baseline,"custom:fixture",Some(&image),(0.2,0.8)).unwrap();
        let(saved,_)=store.load(&key).unwrap().unwrap();
        assert_eq!(saved.enabled("custom:other"),Some(false));
        assert_eq!(saved.target_display_name("custom:other"),Some("Renamed during sync"));
        assert_eq!(saved.target_artwork("custom:other"),other.to_str());
        assert_eq!(saved.target_artwork("custom:fixture"),image.to_str());
        assert_eq!(saved.artwork_crop("custom:fixture"),(0.2,0.8));
        assert!(store.operation_revision_matches(&key,&revision).unwrap());
        assert_eq!(saved.backup_key_context().unwrap(),baseline.backup_key_context().unwrap());
    }
    #[test]
    fn artwork_commit_holds_same_game_selection_and_changed_key_context(){
        for competing in ["image","crop","api","recovery"]{
            let f=Fixture::new();let key=[b'4';64];let baseline=SaveborneConfiguration::fresh().unwrap();
            let store=ConfigurationStore::open(&f.0).unwrap();store.save(&baseline,&key,None).unwrap();
            let (mut current,revision)=store.load(&key).unwrap().unwrap();
            let image=f.0.join("other.png");std::fs::write(&image,b"other artwork").unwrap();
            match competing {
                "image"=>current.set_cached_artwork("custom:fixture",Some(&image)).unwrap(),
                "crop"=>current.set_artwork_crop("custom:fixture",0.1,0.2).unwrap(),
                "api"=>current.set_artwork_api_key(&"b".repeat(32)).unwrap(),
                _=>current=SaveborneConfiguration::fresh().unwrap(),
            }
            let revision=store.save(&current,&key,Some(&revision)).unwrap();
            assert_eq!(commit_artwork(&store,&key,&baseline,"custom:fixture",None,(0.5,0.5)),Err(106),"{competing}");
            assert_eq!(store.load(&key).unwrap().unwrap().1,revision,"{competing}");
        }
    }
    #[test]
    fn artwork_reset_rebases_without_rolling_back_concurrent_configuration(){
        let f=Fixture::new();let key=[b'4';64];let mut baseline=SaveborneConfiguration::fresh().unwrap();
        let image=f.0.join("original.png");std::fs::write(&image,b"original artwork").unwrap();
        baseline.set_cached_artwork("custom:fixture",Some(&image)).unwrap();baseline.set_artwork_crop("custom:fixture",0.1,0.9).unwrap();
        let store=ConfigurationStore::open(&f.0).unwrap();store.save(&baseline,&key,None).unwrap();
        let(mut current,revision)=store.load(&key).unwrap().unwrap();current.set_enabled("custom:other",true).unwrap();
        let revision=store.save(&current,&key,Some(&revision)).unwrap();
        commit_artwork(&store,&key,&baseline,"custom:fixture",None,(0.5,0.5)).unwrap();
        let(saved,_)=store.load(&key).unwrap().unwrap();assert_eq!(saved.target_artwork("custom:fixture"),None);assert_eq!(saved.artwork_crop("custom:fixture"),(0.5,0.5));
        assert_eq!(saved.enabled("custom:other"),Some(true));assert!(store.operation_revision_matches(&key,&revision).unwrap());assert_eq!(std::fs::read(image).unwrap(),b"original artwork");
    }
    #[test]
    fn playstation_recovery_labels_and_refresh_keep_profile_and_key_unchanged(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let backup=config.backup_key().unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();
        assert!(crate::edit_profile_target_settings(&f.0,&key,&f.0,&revision,crate::TargetEdit::Rename{id:"ps5:PPSA12345".into(),name:Some("My PS5 title".into())}).unwrap());let revision=store.load(&key).unwrap().unwrap().1;
        let folder=f.0.join("Catalog-v1");std::fs::create_dir(&folder).unwrap();let mut db=GameCatalog::open(&folder,true).unwrap();
        db.import_playstation_title_page("ps4","CUSA12345",br#"<meta property="og:title" content="CUSA12345: PS4 fixture"><h1>PS4 fixture</h1>"#).unwrap();db.import_playstation_title_page("ps5","PPSA12345",br#"<meta property="og:title" content="PPSA12345: PS5 fixture"><h1>PS5 fixture</h1>"#).unwrap();let counts=["ps4","ps5"].map(|platform|db.db.query_row("SELECT count(*) FROM games WHERE platform=?1",[platform],|row|row.get::<_,i64>(0)).unwrap());let before=db.generation().unwrap();drop(db);
        let result=run_profile_media(&f.0,&key,MediaAction::RefreshTitles{platforms:vec!["ps4".into(),"ps5".into()]}).unwrap();assert_eq!(result["sources"][0]["status"],0);assert_eq!(result["sources"][0]["entries"],counts[0]);assert_eq!(result["sources"][1]["status"],0);assert_eq!(result["sources"][1]["entries"],counts[1]);
        let ids=["ps4:CUSA12345","shadps4:cusa12345","ps5:PPSA12345","ps4:PPSA12345"];let labels=run_profile_media(&f.0,&key,MediaAction::Labels{ids:ids.iter().map(|id|(*id).into()).collect()}).unwrap();
        assert_eq!(labels["labels"][0]["name"],"PS4 fixture");assert_eq!(labels["labels"][1]["name"],"PS4 fixture");assert_eq!(labels["labels"][2]["name"],"My PS5 title");assert_eq!(labels["labels"][3]["name"],ids[3]);
        let db=GameCatalog::open(&folder,false).unwrap();assert_eq!(db.generation().unwrap(),before);let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,revision);assert_eq!(saved.backup_key().unwrap(),backup);
    }
    #[test]
    fn playstation_recovery_labels_and_refresh_snapshot_preserve_profile_and_keep_catalog_cached(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let backup=config.backup_key().unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let before=store.save(&config,&key,None).unwrap();
        let request=||MediaAction::RefreshTitles{platforms:["psp","ps3","ps4","ps5","vita"].iter().map(|p|(*p).into()).collect()};
        {
            std::fs::create_dir(f.0.join("Catalog-v1")).unwrap();
            let mut catalog=GameCatalog::open(&f.0.join("Catalog-v1"),true).unwrap();
            for platform in ["psp","ps3","ps4","ps5","vita"] {
                let (_,bytes)=crate::game_catalog::title_sources::synthetic_catalog(platform);
                catalog.import_playstation_snapshot(platform,&bytes).unwrap();
            }
        }
        let result=run_profile_media(&f.0,&key,request()).unwrap();for(index,count)in[1;5].into_iter().enumerate(){assert_eq!(result["sources"][index]["status"],0);assert_eq!(result["sources"][index]["entries"],count);}
        let ids=["ppsspp:AAPP11042","rpcs3:BCAS20001","ps4:CUSA00001","ps5:PPSA01280","vita3k:PCSA00001"];let labels=run_profile_media(&f.0,&key,MediaAction::Labels{ids:ids.iter().map(|id|(*id).into()).collect()}).unwrap();for(index,title)in["Sample game";5].into_iter().enumerate(){assert_eq!(labels["labels"][index]["name"],title);}
        let folder=f.0.join("Catalog-v1");let db=GameCatalog::open(&folder,false).unwrap();let generation=db.generation().unwrap();assert_eq!(db.db.query_row("SELECT count(*) FROM instances",[],|row|row.get::<_,i64>(0)).unwrap(),0);drop(db);run_profile_media(&f.0,&key,request()).unwrap();assert_eq!(GameCatalog::open(&folder,false).unwrap().generation().unwrap(),generation);
        let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,before);assert_eq!(saved.backup_key().unwrap(),backup);
    }
    #[test]
    fn recovery_title_refresh_respects_imported_names_without_profile_changes(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let backup=config.backup_key().unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let before=store.save(&config,&key,None).unwrap();
        let action:MediaAction=serde_json::from_str(r#"{"action":"refresh_titles","platforms":["wii"]}"#).unwrap();
        let result=run_profile_media(&f.0,&key,action).unwrap();assert_eq!(result["sources"][0]["status"],0);assert_eq!(result["sources"][0]["entries"],0);
        {
            let mut catalog=GameCatalog::open(&f.0.join("Catalog-v1"),true).unwrap();
            let pack=b"TITLES = https://www.gametdb.com (type: Wii language: EN version: fixture)\nRMGP01 = Disc A\nSF8P01 = Disc B\nSMNP01 = Disc C\nSMNP02 = Alternate C\n";
            assert_eq!(catalog.import_wiitdb_titles(pack).unwrap(),4);
        }
        let labels=run_profile_media(&f.0,&key,MediaAction::Labels{ids:vec!["dolphin-wii:00010000524d4750".into(),"dolphin-wii:0001000053463850".into(),"dolphin-wii:00010000534d4e50".into()]}).unwrap();
        assert_eq!(labels["labels"][0]["name"],"Disc A");assert_eq!(labels["labels"][1]["name"],"Disc B");assert_eq!(labels["labels"][2]["name"],"Disc C · variants");
        let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,before);assert_eq!(saved.backup_key().unwrap(),backup);assert!(!saved.recovery_key_export_recorded().unwrap());
        let rejected=MediaAction::RefreshTitles{platforms:vec!["https://untrusted.invalid".into()]};assert_eq!(run_profile_media(&f.0,&key,rejected),Err(102));
    }
    #[test]
    fn offline_recovery_labels_resolve_console_ids_and_keep_user_names_without_network(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let backup_key=config.backup_key().unwrap();
        let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();
        crate::edit_profile_target_settings(&f.0,&key,&f.0,&revision,crate::TargetEdit::Rename{id:"custom:my-port".into(),name:Some("My handheld game".into())}).unwrap();
        let revision=store.load(&key).unwrap().unwrap().1;
        let folder=f.0.join("Catalog-v1");std::fs::create_dir(&folder).unwrap();let mut db=GameCatalog::open(&folder,true).unwrap();
        db.import_console_title_json(br#"[{"namespace":"nintendo-title","platform":"wii-u","external_id":"000500001F600B00","title":"Wii U fixture"},{"namespace":"nintendo-title","platform":"switch","external_id":"0100152000022000","title":"Switch fixture"},{"namespace":"nintendo-title","platform":"switch-2","external_id":"0400486024DEC000","title":"Switch 2 fixture"},{"namespace":"sony-disc","platform":"psp","external_id":"ULUS10001","title":"PSP fixture"},{"namespace":"sony-title","platform":"ps3","external_id":"BLES00001","title":"PS3 fixture"}]"#,"Synthetic title labels",CatalogSource::Catalog).unwrap();let generation=db.generation().unwrap();drop(db);
        let ids=["cemu:000500001f600b00","lichii:0100152000022000","lichii:0400486024DEC000","ppsspp:ULUS10001","rpcs3:BLES00001","custom:my-port","lichii:user-save-store","custom:unknown"];
        let result=run_profile_media(&f.0,&key,MediaAction::Labels{ids:ids.iter().map(|id|(*id).into()).collect()}).unwrap();
        let expected=["Wii U fixture","Switch fixture","Switch 2 fixture","PSP fixture","PS3 fixture","My handheld game","lichii:user-save-store","custom:unknown"];
        for(index,name)in expected.iter().enumerate(){assert_eq!(result["labels"][index]["name"],*name);assert_eq!(result["labels"][index]["id"],ids[index]);}
        let(saved,current)=store.load(&key).unwrap().unwrap();assert_eq!(current,revision);assert_eq!(saved.backup_key().unwrap(),backup_key);assert!(saved.path_override(ids[0]).is_none());
        assert_eq!(GameCatalog::open(&folder,false).unwrap().generation().unwrap(),generation);
    }
    #[test]
    fn offline_recovery_labels_missing_catalog_and_invalid_input_do_not_create_it(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();
        let id="lichii:0400486024DEC000";assert_eq!(run_profile_media(&f.0,&key,MediaAction::Labels{ids:vec![id.into()]}).unwrap()["labels"][0]["name"],id);
        for ids in [vec![String::new()],vec!["unsafe\nlabel".into()],vec!["a".repeat(1025)],vec!["custom:a".into();5001]]{assert_eq!(run_profile_media(&f.0,&key,MediaAction::Labels{ids}),Err(102));}
        assert!(!f.0.join("Catalog-v1").exists());assert_eq!(store.load(&key).unwrap().unwrap().1,revision);
    }
    #[test]
    fn cached_artwork_existing_manual_image_keeps_original_path_and_crop_without_network(){
        use base64::Engine as _;let f=Fixture::new();std::fs::create_dir(f.0.join("Catalog-v1")).unwrap();let key=[b'4';64];let image=f.0.join("manual.PNG");let bytes=base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap();std::fs::write(&image,&bytes).unwrap();
        let mut config=SaveborneConfiguration::fresh().unwrap();let backup=config.backup_key().unwrap();config.set_cached_artwork("custom:fixture",Some(&image)).unwrap();config.set_artwork_crop("custom:fixture",0.2,0.8).unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();
        let result=run_profile_media(&f.0,&key,MediaAction::Resolve{target:MediaTarget{id:"custom:fixture".into(),name:"Fixture".into(),title_id:String::new(),platform:String::new()}}).unwrap();assert_eq!(result["status"],"cached");assert_eq!(result["path"],image.to_str().unwrap());assert_eq!(result["crop_x"],0.2);assert_eq!(result["crop_y"],0.8);
        let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,revision);assert_eq!(saved.target_artwork("custom:fixture"),image.to_str());assert_eq!(saved.backup_key().unwrap(),backup);assert_eq!(std::fs::read(image).unwrap(),bytes);
    }
    #[test]
    fn cached_artwork_unavailable_files_keep_profile_crop_and_key_without_network(){
        for missing in [false,true]{
            let f=Fixture::new();std::fs::create_dir(f.0.join("Catalog-v1")).unwrap();let key=[b'4';64];let image=f.0.join("unavailable.png");std::fs::write(&image,[]).unwrap();
            let mut config=SaveborneConfiguration::fresh().unwrap();let backup=config.backup_key().unwrap();config.set_cached_artwork("custom:fixture",Some(&image)).unwrap();config.set_artwork_crop("custom:fixture",0.2,0.8).unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();if missing{std::fs::remove_file(&image).unwrap();}
            let result=run_profile_media(&f.0,&key,MediaAction::Resolve{target:MediaTarget{id:"custom:fixture".into(),name:"Fixture".into(),title_id:String::new(),platform:String::new()}}).unwrap();
            assert_eq!(result["status"],"key_required");assert_eq!(result["path"],"");let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,revision);assert_eq!(saved.target_artwork("custom:fixture"),image.to_str());assert_eq!(saved.artwork_crop("custom:fixture"),(0.2,0.8));assert_eq!(saved.backup_key().unwrap(),backup);assert_eq!(image.exists(),!missing);
        }
    }
    #[test]
    fn steam_assets_cached_roles_preserve_inspector_and_profile_without_network(){
        use base64::Engine as _;let f=Fixture::new();let key=[b'4';64];let directory=f.0.join("Catalog-v1").join("Artwork");std::fs::create_dir_all(&directory).unwrap();let image=cache_image(&directory,&base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap()).unwrap();
        let mut config=SaveborneConfiguration::fresh().unwrap();config.set_cached_artwork("custom:fixture",Some(&image)).unwrap();config.set_artwork_crop("custom:fixture",0.2,0.8).unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();let before=std::fs::read(&image).unwrap();
        let db=GameCatalog::open(&f.0.join("Catalog-v1"),true).unwrap();let hash=format!("{:x}",Sha256::digest(b"custom:fixture"));db.media_put(&format!("sgdb:{hash}"),"123").unwrap();for role in ["portrait","wide","logo","icon"]{db.media_put(&format!("steam-art:{hash}:123:{role}"),image.to_str().unwrap()).unwrap();}drop(db);
        let result=run_profile_media(&f.0,&key,MediaAction::SteamAssets{target:MediaTarget{id:"custom:fixture".into(),name:"Fixture".into(),title_id:String::new(),platform:String::new()}}).unwrap();assert_eq!(result["status"],"ready");assert_eq!(result["assets"].as_array().unwrap().len(),5);assert_eq!(result["missing"],0);let(stored,current)=store.load(&key).unwrap().unwrap();assert_eq!(current,revision);assert_eq!(stored.artwork_crop("custom:fixture"),(0.2,0.8));assert_eq!(stored.target_artwork("custom:fixture"),image.to_str());assert_eq!(std::fs::read(image).unwrap(),before);
    }
    #[test]
    fn steam_assets_without_credentials_are_optional_and_do_not_mutate_configuration(){
        let f=Fixture::new();std::fs::create_dir(f.0.join("Catalog-v1")).unwrap();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&key,None).unwrap();let result=run_profile_media(&f.0,&key,MediaAction::SteamAssets{target:MediaTarget{id:"custom:fixture".into(),name:"Fixture".into(),title_id:String::new(),platform:String::new()}}).unwrap();assert_eq!(result["status"],"key_required");assert_eq!(result["missing"],5);assert!(result["assets"].as_array().unwrap().is_empty());assert_eq!(store.load(&key).unwrap().unwrap().1,revision);
    }
    #[test]
    fn picker_search_rejects_empty_query_without_changing_existing_artwork(){
        let f=Fixture::new();let key=[b'4';64];let mut config=SaveborneConfiguration::fresh().unwrap();
        let image=f.0.join("kept.png");std::fs::write(&image,b"fixture unchanged").unwrap();config.set_cached_artwork("custom:fixture",Some(&image)).unwrap();
        let revision=ConfigurationStore::open(&f.0).unwrap().save(&config,&key,None).unwrap();
        let action=MediaAction::Search{target:MediaTarget{id:"custom:fixture".into(),name:"Unknown console game".into(),title_id:String::new(),platform:String::new()},query:"   ".into()};
        assert_eq!(run_profile_media(&f.0,&key,action),Err(102));
        let(stored,after)=ConfigurationStore::open_existing(&f.0).unwrap().load(&key).unwrap().unwrap();
        assert!(after==revision);assert_eq!(stored.target_artwork("custom:fixture"),image.to_str());assert_eq!(std::fs::read(image).unwrap(),b"fixture unchanged");
    }
    #[test]
    fn title_catalog_resolves_discovered_cemu_identity_and_survives_reopen() {
        let f=Fixture::new();let mlc=f.0.join("mlc01");
        std::fs::create_dir_all(mlc.join("usr/save/00050000/1f600b00/user/80000001")).unwrap();
        let folder=f.0.join("Catalog-v1");std::fs::create_dir(&folder).unwrap();let mut db=GameCatalog::open(&folder,true).unwrap();
        // Same columns/quoting as the upstream semicolon-delimited catalog.
        assert_eq!(db.import_names(b"' Title Id;Description;Notes\r\n'000500001F600B00';Paper Mario Color Splash;invalid UTF-8 note \xe9\r\n'0005000010171F00';Pok\xe9mon;\r\n").unwrap(),2);
        assert_eq!(db.title_for(&GameIdentity{namespace:"nintendo-title".into(),platform:"wii-u".into(),external_id:"0005000010171F00".into()}).unwrap().as_deref(),Some("Pokémon"));
        if let Some(path)=std::env::var_os("SAVEBORNE_TEST_PUBLIC_CATALOG") {
            assert!(db.import_names(&std::fs::read(path).unwrap()).unwrap()>1000);
        }
        let config=SaveborneConfiguration::fresh().unwrap();
        let mut targets=crate::discover_cemu_targets(&mlc).unwrap();
        assert_eq!(targets.len(),1);assert!(targets[0].name.starts_with("Wii U "));
        db.enrich_discovery_names(&mut targets,&config).unwrap();
        assert_eq!(targets[0].name,"Paper Mario Color Splash");
        assert_eq!(targets[0].game.as_ref().unwrap().title,targets[0].name);
        assert!(matches!(targets[0].game.as_ref().unwrap().source,CatalogSource::Catalog));
        db.record_discovery(&targets).unwrap();drop(db);
        let mut db=GameCatalog::open(&folder,false).unwrap();let mut rescanned=crate::discover_cemu_targets(&mlc).unwrap();
        db.enrich_discovery_names(&mut rescanned,&config).unwrap();assert_eq!(rescanned[0].name,targets[0].name);
    }
    struct Fixture(PathBuf);
    impl Fixture {fn new()->Self{let n=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();let path=std::env::temp_dir().join(format!("saveborne-artwork-{}-{n}",std::process::id()));std::fs::create_dir(&path).unwrap();Self(path)}}
    impl Drop for Fixture {fn drop(&mut self){assert_eq!(std::fs::canonicalize(&self.0).unwrap(),std::fs::canonicalize(std::env::temp_dir()).unwrap().join(self.0.file_name().unwrap()));assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-artwork-"));std::fs::remove_dir_all(&self.0).unwrap();}}
    #[test]
    fn image_cache_keeps_original_and_rejects_nonimages(){
        use base64::Engine as _;let f=Fixture::new();let bytes=base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap();
        let first=cache_image(&f.0,&bytes).unwrap();assert_eq!(cache_image(&f.0,&bytes).unwrap(),first);assert_eq!(std::fs::read(first).unwrap(),bytes);assert_eq!(cache_image(&f.0,b"not an image"),Err(102));
    }
    fn image_bytes() -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap()
    }
    #[test]
    fn image_cache_failed_write_does_not_publish_or_poison_a_retry() {
        let f = Fixture::new();
        let bytes = image_bytes();
        let path = f.0.join(format!("{:x}.png", Sha256::digest(&bytes)));
        let result = cache_image_with(&f.0, &bytes, |file, content| {
            file.write_all(&content[..8])?;
            assert!(!path.exists(), "partial data must not use the published name");
            Err(std::io::Error::other("synthetic interrupted disk write"))
        });
        assert_eq!(result, Err(104));
        assert!(std::fs::read_dir(&f.0).unwrap().next().is_none());
        assert_eq!(cache_image(&f.0, &bytes).unwrap(), path);
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn image_cache_racing_writer_reuses_only_the_complete_identical_image() {
        let f = Fixture::new();
        let bytes = image_bytes();
        let path = f.0.join(format!("{:x}.png", Sha256::digest(&bytes)));
        let result = cache_image_with(&f.0, &bytes, |file, content| {
            file.write_all(&content[..8])?;
            assert!(!path.exists());
            assert_eq!(cache_image(&f.0, content).unwrap(), path);
            file.write_all(&content[8..])
        }).unwrap();
        assert_eq!(result, path);
        assert_eq!(std::fs::read(&result).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 1);
    }
    #[test]
    fn image_cache_preserves_occupied_names_and_rejects_incomplete_staging() {
        let f = Fixture::new();
        let bytes = image_bytes();
        assert_eq!(cache_image_with(&f.0, &bytes, |file, content| file.write_all(&content[..8])), Err(104));
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 0);
        let path = f.0.join(format!("{:x}.png", Sha256::digest(&bytes)));
        std::fs::write(&path, b"pre-existing unrelated cache entry").unwrap();
        let replacement = cache_image(&f.0, &bytes).unwrap();
        assert_ne!(replacement, path);
        assert_eq!(std::fs::read(replacement).unwrap(), bytes);
        assert_eq!(std::fs::read(&path).unwrap(), b"pre-existing unrelated cache entry");
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 2);
    }
    #[test]
    fn artwork_key_persists_without_being_returned_or_changing_backup_key(){
        let f=Fixture::new();let key=[b'4';64];let config=SaveborneConfiguration::fresh().unwrap();let original=config.backup_key().unwrap();ConfigurationStore::open(&f.0).unwrap().save(&config,&key,None).unwrap();
        let secret="a".repeat(32);let result=run_profile_media(&f.0,&key,MediaAction::SetKey{api_key:Zeroizing::new(secret.clone())}).unwrap();assert_eq!(result,json!({"configured":true}));assert!(!result.to_string().contains(&secret));
        let (stored,_)=ConfigurationStore::open_existing(&f.0).unwrap().load(&key).unwrap().unwrap();assert_eq!(stored.artwork_api_key(),Some(secret.as_str()));assert!(*stored.backup_key().unwrap()==*original);assert_eq!(run_profile_media(&f.0,&key,MediaAction::Settings).unwrap(),result);
    }
    #[test]
    fn crop_persists_separately_and_rejects_invalid_positions(){
        let f=Fixture::new();let key=[b'4';64];let mut config=SaveborneConfiguration::fresh().unwrap();
        let image=f.0.join("original.png");std::fs::write(&image,b"original image bytes; never rewritten by crop metadata").unwrap();let before=std::fs::read(&image).unwrap();
        config.set_cached_artwork("custom:fixture",Some(&image)).unwrap();config.set_artwork_crop("custom:fixture",0.13,0.8).unwrap();
        assert!(config.set_artwork_crop("custom:fixture",f64::NAN,0.0).is_err());assert!(config.set_artwork_crop("custom:fixture",0.0,1.1).is_err());
        ConfigurationStore::open(&f.0).unwrap().save(&config,&key,None).unwrap();let(stored,_)=ConfigurationStore::open_existing(&f.0).unwrap().load(&key).unwrap().unwrap();
        assert_eq!(stored.artwork_crop("custom:fixture"),(0.13,0.8));assert_eq!(stored.artwork_crop("custom:other"),(0.5,0.5));assert_eq!(stored.target_artwork("custom:fixture"),image.to_str());assert_eq!(std::fs::read(image).unwrap(),before);
    }
}
