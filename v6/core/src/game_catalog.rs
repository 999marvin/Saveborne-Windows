//! Indexed noncredential game identities. A catalog label/path never authorizes
//! save access. Hosts must pin an owned private Catalog-v1 directory before use.
use crate::discovery_fs::{checked_local_path, checked_metadata};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior, config::DbConfig, limits::Limit,
    params,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::Duration,
};
use unicode_casefold::UnicodeCaseFold;
const APPLICATION: i64 = 0x53424743;
const VERSION: i64 = 3;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogError {
    UnsafePath,
    Access,
    ForeignDatabase,
    UnsupportedSchema,
    Corrupt,
    Busy,
    InvalidRecord,
    Changed,
    Limit,
}
fn sql(error: rusqlite::Error) -> CatalogError {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            CatalogError::Busy
        }
        Some(rusqlite::ErrorCode::ConstraintViolation) => CatalogError::Changed,
        _ => CatalogError::Corrupt,
    }
}
fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}
fn token(value: &str) -> bool {
    text(value, 64)
        && value.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_' | b'.')
        })
}
fn digest(domain: &[u8], values: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(domain);
    for value in values {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}
fn id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameIdentity {
    pub namespace: String,
    pub platform: String,
    pub external_id: String,
}
impl GameIdentity {
    pub fn id(&self) -> Result<String, CatalogError> {
        if !token(&self.namespace) || !token(&self.platform) || !text(&self.external_id, 256) {
            return Err(CatalogError::InvalidRecord);
        }
        Ok(format!(
            "game-v1:{}",
            digest(
                b"saveborne-game-v1\0",
                &[&self.namespace, &self.platform, &self.external_id]
            )
        ))
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSource {
    Legacy,
    Catalog,
    Adapter,
    User,
}
impl CatalogSource {
    fn priority(self) -> i64 {
        match self {
            Self::Legacy => 20,
            Self::Catalog => 40,
            Self::Adapter => 60,
            Self::User => 100,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogGame {
    pub identity: GameIdentity,
    pub title: String,
    pub source: CatalogSource,
    pub provenance: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogInstance {
    pub device_id: String,
    pub adapter: String,
    /// Opaque stable host evidence/registration key, never a display title.
    pub installation_key: String,
    pub game_id: Option<String>,
    pub runtime: String,
    pub label: String,
    /// Display/discovery metadata only. Every save operation revalidates its own
    /// mapping independently of this catalog, including user path overrides.
    pub location: String,
}
impl CatalogInstance {
    pub fn id(&self) -> Result<String, CatalogError> {
        if !text(&self.device_id, 128)
            || !token(&self.adapter)
            || !text(&self.installation_key, 1024)
        {
            return Err(CatalogError::InvalidRecord);
        }
        Ok(format!(
            "instance-v1:{}",
            digest(
                b"saveborne-instance-v1\0",
                &[&self.device_id, &self.adapter, &self.installation_key]
            )
        ))
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogAlias {
    pub device_id: String,
    pub adapter: String,
    pub legacy_target_id: String,
    pub instance_id: String,
}
#[derive(Serialize)]
pub struct CatalogGameRow {
    pub id: String,
    pub namespace: String,
    pub platform: String,
    pub external_id: String,
    pub title: String,
    pub provenance: String,
    pub priority: i64,
    pub sort_key: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogCursor {
    pub sort_key: String,
    pub id: String,
    pub generation: u64,
}
#[derive(Serialize)]
pub struct CatalogPage {
    pub games: Vec<CatalogGameRow>,
    pub next: Option<CatalogCursor>,
    pub generation: u64,
}
#[derive(Debug, PartialEq, Eq)]
pub enum AliasResolution {
    Missing,
    Unique(String),
    Ambiguous,
}
pub struct GameCatalog {
    db: Connection,
    _directory: PathBuf,
}
const SCHEMA: &str = r#"
CREATE TABLE catalog_meta(singleton INTEGER PRIMARY KEY CHECK(singleton=1),generation INTEGER NOT NULL CHECK(generation>=0)) STRICT;
INSERT INTO catalog_meta VALUES(1,0);
CREATE TABLE games(game_id TEXT PRIMARY KEY,namespace TEXT NOT NULL,platform TEXT NOT NULL,external_id TEXT NOT NULL,title TEXT NOT NULL,title_sort TEXT NOT NULL,priority INTEGER NOT NULL,provenance TEXT NOT NULL,UNIQUE(namespace,platform,external_id)) STRICT;
CREATE INDEX games_by_title ON games(title_sort,game_id);
CREATE TABLE instances(instance_id TEXT PRIMARY KEY,device_id TEXT NOT NULL,adapter TEXT NOT NULL,installation_key TEXT NOT NULL,game_id TEXT REFERENCES games(game_id),runtime TEXT NOT NULL,label TEXT NOT NULL,location TEXT NOT NULL,UNIQUE(device_id,adapter,installation_key),UNIQUE(instance_id,device_id,adapter)) STRICT;
CREATE INDEX instances_by_game ON instances(game_id,instance_id);
CREATE TABLE aliases(device_id TEXT NOT NULL,adapter TEXT NOT NULL,target_id TEXT NOT NULL,instance_id TEXT NOT NULL,PRIMARY KEY(device_id,adapter,target_id,instance_id),FOREIGN KEY(instance_id,device_id,adapter) REFERENCES instances(instance_id,device_id,adapter)) STRICT,WITHOUT ROWID;
"#;
const IDENTITY_SCHEMA: &str = "CREATE TABLE catalog_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1),device_id TEXT NOT NULL CHECK(length(device_id)=64)) STRICT;";
const MEDIA_SCHEMA: &str =
    "CREATE TABLE catalog_media(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;";
fn configure(db: &Connection) -> Result<(), CatalogError> {
    db.busy_timeout(Duration::from_millis(750)).map_err(sql)?;
    db.set_prepared_statement_cache_capacity(16);
    for (setting, value) in [
        (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true),
        (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true),
        (DbConfig::SQLITE_DBCONFIG_DQS_DML, false),
        (DbConfig::SQLITE_DBCONFIG_DQS_DDL, false),
    ] {
        db.set_db_config(setting, value).map_err(sql)?;
    }
    for (setting, value) in [
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
        (Limit::SQLITE_LIMIT_LENGTH, 1024 * 1024),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, 65536),
        (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
    ] {
        db.set_limit(setting, value).map_err(sql)?;
    }
    db.execute_batch("PRAGMA cache_size=-4096;PRAGMA mmap_size=0;PRAGMA temp_store=MEMORY;")
        .map_err(sql)
}
fn validate(db: &Connection) -> Result<i64, CatalogError> {
    let app: i64 = db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(sql)?;
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(sql)?;
    if app != APPLICATION {
        return Err(CatalogError::ForeignDatabase);
    }
    if !(1..=VERSION).contains(&version) {
        return Err(CatalogError::UnsupportedSchema);
    }
    let dangerous: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type IN ('view','trigger')",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if dangerous != 0 {
        return Err(CatalogError::Corrupt);
    }
    let tables:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('catalog_meta','games','instances','aliases')",[],|r|r.get(0)).map_err(sql)?;
    if tables != 4 {
        return Err(CatalogError::Corrupt);
    }
    let normalize = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase()
    };
    let expected_schema = if version == 1 {
        SCHEMA.to_owned()
    } else if version == 2 {
        format!("{SCHEMA}{IDENTITY_SCHEMA}")
    } else {
        format!("{SCHEMA}{IDENTITY_SCHEMA}{MEDIA_SCHEMA}")
    };
    let expected = expected_schema
        .split(';')
        .map(str::trim)
        .filter(|s| s.starts_with("CREATE "))
        .map(normalize)
        .collect::<BTreeSet<_>>();
    let mut statement = db
        .prepare("SELECT sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'")
        .map_err(sql)?;
    let actual = statement
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(sql)?
        .map(|s| s.map(|s| normalize(&s)))
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(sql)?;
    if actual != expected {
        return Err(CatalogError::Corrupt);
    }
    Ok(version)
}
fn single_link(path: &Path, metadata: &std::fs::Metadata) -> Result<(), CatalogError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(CatalogError::UnsafePath);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        #[repr(C)]
        struct Info {
            attributes: u32,
            created: [u32; 2],
            accessed: [u32; 2],
            written: [u32; 2],
            volume: u32,
            size_high: u32,
            size_low: u32,
            links: u32,
            index_high: u32,
            index_low: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFileInformationByHandle(file: *mut std::ffi::c_void, info: *mut Info) -> i32;
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(7)
            .custom_flags(0x00200000)
            .open(path)
            .map_err(|_| CatalogError::Access)?;
        let mut info = Info {
            attributes: 0,
            created: [0; 2],
            accessed: [0; 2],
            written: [0; 2],
            volume: 0,
            size_high: 0,
            size_low: 0,
            links: 0,
            index_high: 0,
            index_low: 0,
        };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(CatalogError::Access);
        }
        if info.links != 1 || info.attributes & (0x10 | 0x400) != 0 {
            return Err(CatalogError::UnsafePath);
        }
        let _ = metadata;
    }
    #[cfg(not(any(windows, unix)))]
    let _ = (path, metadata);
    #[cfg(unix)]
    let _ = path;
    Ok(())
}
fn paths(root: &Path) -> Result<PathBuf, CatalogError> {
    checked_local_path(root).map_err(|_| CatalogError::UnsafePath)?;
    if root.file_name().is_none_or(|n| n != "Catalog-v1")
        || !checked_metadata(root)
            .map_err(|_| CatalogError::UnsafePath)?
            .is_some_and(|m| m.is_dir())
    {
        return Err(CatalogError::UnsafePath);
    }
    for leaf in [
        "games.db",
        "games.db-wal",
        "games.db-shm",
        "games.db-journal",
    ] {
        let path = root.join(leaf);
        checked_local_path(&path).map_err(|_| CatalogError::UnsafePath)?;
        if let Some(metadata) = checked_metadata(&path).map_err(|_| CatalogError::UnsafePath)? {
            if !metadata.is_file() {
                return Err(CatalogError::UnsafePath);
            }
            if metadata.len() > MAX_BYTES {
                return Err(CatalogError::Limit);
            }
            single_link(&path, &metadata)?;
        }
    }
    Ok(root.join("games.db"))
}
impl GameCatalog {
    /// The caller supplies an existing private root. No save/config/key file is
    /// opened. Foreign, damaged, newer or interrupted stores are held, not erased.
    pub fn open(root: &Path, create: bool) -> Result<Self, CatalogError> {
        let path = paths(root)?;
        let flags = OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
        let exists = checked_metadata(&path)
            .map_err(|_| CatalogError::UnsafePath)?
            .is_some();
        if exists {
            let probe =
                Connection::open_with_flags(&path, flags | OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(sql)?;
            configure(&probe)?;
            validate(&probe)?;
        } else {
            if !create {
                return Err(CatalogError::Access);
            }
            let mut options = OpenOptions::new();
            options.create_new(true).read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&path).map_err(|_| CatalogError::Access)?;
        }
        let mut db = Connection::open_with_flags(&path, flags | OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(sql)?;
        configure(&db)?;
        if !exists {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            tx.execute_batch(SCHEMA).map_err(sql)?;
            tx.pragma_update(None, "application_id", APPLICATION)
                .map_err(sql)?;
            tx.pragma_update(None, "user_version", 1).map_err(sql)?;
            tx.commit().map_err(sql)?;
        }
        let version = validate(&db)?;
        if version == 1 {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            // Recheck after obtaining the writer lease: another connection may
            // have completed this migration while we waited.
            if validate(&tx)? == 1 {
                let mut random = [0; 32];
                getrandom::getrandom(&mut random).map_err(|_| CatalogError::Access)?;
                let device = random
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                tx.execute_batch(IDENTITY_SCHEMA).map_err(sql)?;
                tx.execute("INSERT INTO catalog_identity VALUES(1,?1)", [device])
                    .map_err(sql)?;
                tx.pragma_update(None, "user_version", 2).map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        if validate(&db)? == 2 {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            if validate(&tx)? == 2 {
                tx.execute_batch(MEDIA_SCHEMA).map_err(sql)?;
                tx.pragma_update(None, "user_version", VERSION)
                    .map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        validate(&db)?;
        db.pragma_update(None, "journal_mode", "WAL").map_err(sql)?;
        db.execute_batch("PRAGMA synchronous=FULL;PRAGMA max_page_count=131072;")
            .map_err(sql)?;
        Ok(Self {
            db,
            _directory: root.into(),
        })
    }
    /// Local metadata identity, unrelated to cloud attribution or credentials.
    /// It survives profile moves because it is stored in this catalog.
    pub fn local_device_id(&self) -> Result<String, CatalogError> {
        let value: String = self
            .db
            .query_row(
                "SELECT device_id FROM catalog_identity WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(CatalogError::Corrupt);
        }
        Ok(value)
    }
    pub fn generation(&self) -> Result<u64, CatalogError> {
        let value: i64 = self
            .db
            .query_row(
                "SELECT generation FROM catalog_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(sql)?;
        u64::try_from(value).map_err(|_| CatalogError::Corrupt)
    }
    pub fn upsert(
        &mut self,
        expected: u64,
        games: &[CatalogGame],
        instances: &[CatalogInstance],
        aliases: &[CatalogAlias],
    ) -> Result<u64, CatalogError> {
        if games.len() + instances.len() + aliases.len() > 2000 {
            return Err(CatalogError::Limit);
        }
        for game in games {
            game.identity.id()?;
            if !text(&game.title, 512) || !text(&game.provenance, 512) {
                return Err(CatalogError::InvalidRecord);
            }
        }
        for item in instances {
            item.id()?;
            if item.game_id.as_ref().is_some_and(|s| !id(s, "game-v1:"))
                || !text(&item.runtime, 128)
                || !text(&item.label, 512)
                || !text(&item.location, 32767)
            {
                return Err(CatalogError::InvalidRecord);
            }
        }
        for alias in aliases {
            if !text(&alias.device_id, 128)
                || !token(&alias.adapter)
                || !text(&alias.legacy_target_id, 1024)
                || !id(&alias.instance_id, "instance-v1:")
            {
                return Err(CatalogError::InvalidRecord);
            }
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let generation: i64 = tx
            .query_row(
                "SELECT generation FROM catalog_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(sql)?;
        let generation = u64::try_from(generation).map_err(|_| CatalogError::Corrupt)?;
        if generation != expected {
            return Err(CatalogError::Changed);
        }
        let mut changed = 0;
        for game in games {
            let sort = game.title.case_fold().collect::<String>();
            let identity = game.identity.id()?;
            let stored: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT namespace,platform,external_id FROM games WHERE game_id=?1",
                    [&identity],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(sql)?;
            if stored
                .as_ref()
                .is_some_and(|(namespace, platform, external)| {
                    namespace != &game.identity.namespace
                        || platform != &game.identity.platform
                        || external != &game.identity.external_id
                })
            {
                return Err(CatalogError::Corrupt);
            }
            changed+=tx.prepare_cached("INSERT INTO games VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(game_id) DO UPDATE SET title=excluded.title,title_sort=excluded.title_sort,priority=excluded.priority,provenance=excluded.provenance WHERE excluded.priority>=games.priority AND (games.title IS NOT excluded.title OR games.priority IS NOT excluded.priority OR games.provenance IS NOT excluded.provenance)").map_err(sql)?.execute(params![game.identity.id()?,game.identity.namespace,game.identity.platform,game.identity.external_id,game.title,sort,game.source.priority(),game.provenance]).map_err(sql)?;
        }
        for item in instances {
            let instance = item.id()?;
            let stored: Option<Option<String>> = tx
                .query_row(
                    "SELECT game_id FROM instances WHERE instance_id=?1",
                    [&instance],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            if stored
                .as_ref()
                .is_some_and(|old| old.is_some() && old != &item.game_id)
            {
                return Err(CatalogError::Changed);
            }
            changed+=tx.prepare_cached("INSERT INTO instances VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(instance_id) DO UPDATE SET game_id=excluded.game_id,runtime=excluded.runtime,label=excluded.label,location=excluded.location WHERE instances.game_id IS NOT excluded.game_id OR instances.runtime IS NOT excluded.runtime OR instances.label IS NOT excluded.label OR instances.location IS NOT excluded.location").map_err(sql)?.execute(params![instance,item.device_id,item.adapter,item.installation_key,item.game_id,item.runtime,item.label,item.location]).map_err(sql)?;
        }
        for alias in aliases {
            changed += tx
                .prepare_cached("INSERT INTO aliases VALUES(?1,?2,?3,?4) ON CONFLICT DO NOTHING")
                .map_err(sql)?
                .execute(params![
                    alias.device_id,
                    alias.adapter,
                    alias.legacy_target_id,
                    alias.instance_id
                ])
                .map_err(sql)?;
        }
        let next = if changed > 0 {
            let next = generation
                .checked_add(1)
                .filter(|n| *n <= i64::MAX as u64)
                .ok_or(CatalogError::Limit)?;
            tx.execute(
                "UPDATE catalog_meta SET generation=?1 WHERE singleton=1",
                [next as i64],
            )
            .map_err(sql)?;
            next
        } else {
            generation
        };
        tx.commit().map_err(sql)?;
        Ok(next)
    }
    pub fn resolve_alias(
        &self,
        device: &str,
        adapter: &str,
        target: &str,
    ) -> Result<AliasResolution, CatalogError> {
        if !text(device, 128) || !token(adapter) || !text(target, 1024) {
            return Err(CatalogError::InvalidRecord);
        }
        let tx = self.db.unchecked_transaction().map_err(sql)?;
        let mut statement=self.db.prepare_cached("SELECT instance_id FROM aliases WHERE device_id=?1 AND adapter=?2 AND target_id=?3 ORDER BY instance_id LIMIT 2").map_err(sql)?;
        let values = statement
            .query_map(params![device, adapter, target], |r| r.get::<_, String>(0))
            .map_err(sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)?;
        for value in &values {
            let instance = self.instance(value)?.ok_or(CatalogError::Corrupt)?;
            if instance.device_id != device || instance.adapter != adapter {
                return Err(CatalogError::Corrupt);
            }
        }
        let result = match values.as_slice() {
            [] => AliasResolution::Missing,
            [value] => AliasResolution::Unique(value.clone()),
            _ => AliasResolution::Ambiguous,
        };
        drop(statement);
        tx.commit().map_err(sql)?;
        Ok(result)
    }
    pub fn instance(&self, instance_id: &str) -> Result<Option<CatalogInstance>, CatalogError> {
        if !id(instance_id, "instance-v1:") {
            return Err(CatalogError::InvalidRecord);
        }
        let value=self.db.query_row("SELECT device_id,adapter,installation_key,game_id,runtime,label,location FROM instances WHERE instance_id=?1",[instance_id],|r|Ok(CatalogInstance{device_id:r.get(0)?,adapter:r.get(1)?,installation_key:r.get(2)?,game_id:r.get(3)?,runtime:r.get(4)?,label:r.get(5)?,location:r.get(6)?})).optional().map_err(sql)?;
        if value.as_ref().is_some_and(|v| {
            v.id().ok().as_deref() != Some(instance_id)
                || v.game_id.as_ref().is_some_and(|s| !id(s, "game-v1:"))
                || !text(&v.runtime, 128)
                || !text(&v.label, 512)
                || !text(&v.location, 32767)
        }) {
            return Err(CatalogError::Corrupt);
        }
        Ok(value)
    }
    pub fn search(
        &self,
        prefix: &str,
        cursor: Option<&CatalogCursor>,
        limit: usize,
    ) -> Result<CatalogPage, CatalogError> {
        if prefix.len() > 512
            || prefix.chars().any(char::is_control)
            || !(1..=100).contains(&limit)
            || cursor.is_some_and(|c| c.sort_key.len() > 2048 || !id(&c.id, "game-v1:"))
        {
            return Err(CatalogError::InvalidRecord);
        }
        let tx = self.db.unchecked_transaction().map_err(sql)?;
        let generation = self.generation()?;
        if cursor.is_some_and(|c| c.generation != generation) {
            return Err(CatalogError::Changed);
        }
        let prefix = prefix.case_fold().collect::<String>();
        let upper = prefix_end(&prefix);
        let start = cursor.map_or("", |c| c.sort_key.as_str());
        let after = cursor.map_or("", |c| c.id.as_str());
        // Seek to the current page rather than rescan the prefix from its start.
        let lower = prefix.as_str().max(start);
        let mut statement=self.db.prepare_cached("SELECT game_id,namespace,platform,external_id,title,provenance,priority,title_sort FROM games INDEXED BY games_by_title WHERE title_sort>=?1 AND (?2 IS NULL OR title_sort<?2) AND (title_sort,game_id)>(?3,?4) ORDER BY title_sort,game_id LIMIT ?5").map_err(sql)?;
        let mut rows = statement
            .query_map(
                params![lower, upper, start, after, (limit + 1) as i64],
                |r| {
                    Ok(CatalogGameRow {
                        id: r.get(0)?,
                        namespace: r.get(1)?,
                        platform: r.get(2)?,
                        external_id: r.get(3)?,
                        title: r.get(4)?,
                        provenance: r.get(5)?,
                        priority: r.get(6)?,
                        sort_key: r.get(7)?,
                    })
                },
            )
            .map_err(sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)?;
        if rows.iter().any(|r| {
            GameIdentity {
                namespace: r.namespace.clone(),
                platform: r.platform.clone(),
                external_id: r.external_id.clone(),
            }
            .id()
            .ok()
            .as_deref()
                != Some(r.id.as_str())
                || !text(&r.title, 512)
                || !text(&r.provenance, 512)
                || !matches!(r.priority, 20 | 40 | 60 | 100)
                || r.sort_key != r.title.case_fold().collect::<String>()
        }) {
            return Err(CatalogError::Corrupt);
        }
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = if more {
            rows.last().map(|r| CatalogCursor {
                sort_key: r.sort_key.clone(),
                id: r.id.clone(),
                generation,
            })
        } else {
            None
        };
        drop(statement);
        tx.commit().map_err(sql)?;
        Ok(CatalogPage {
            games: rows,
            next,
            generation,
        })
    }
}
fn prefix_end(value: &str) -> Option<String> {
    let mut chars = value.chars().collect::<Vec<_>>();
    while let Some(last) = chars.pop() {
        let mut next = last as u32 + 1;
        while next <= 0x10ffff {
            if let Some(c) = char::from_u32(next) {
                let mut result = chars.iter().collect::<String>();
                result.push(c);
                return Some(result);
            }
            next += 1;
        }
    }
    None
}
mod discovery;
mod title_sources;
pub(crate) mod media;
#[cfg(test)]
mod tests;
pub use discovery::{CatalogDiscoveryBinding, CatalogDiscoveryReport};
