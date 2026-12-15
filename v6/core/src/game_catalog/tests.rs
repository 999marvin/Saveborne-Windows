use super::*;
use std::fs;
struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).unwrap();
        let key = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let base = std::env::temp_dir().join(format!("saveborne-catalog-{key}"));
        fs::create_dir(&base).unwrap();
        let root = base.join("Catalog-v1");
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&root).unwrap();
        Self { base, root }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::canonicalize(&self.base).unwrap(),
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.base.file_name().unwrap())
        );
        assert!(
            self.base
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saveborne-catalog-")
        );
        fs::remove_dir_all(&self.base).unwrap();
    }
}
fn game(platform: &str, external: &str, title: &str) -> CatalogGame {
    CatalogGame {
        identity: GameIdentity {
            namespace: "nintendo".into(),
            platform: platform.into(),
            external_id: external.into(),
        },
        title: title.into(),
        source: CatalogSource::Adapter,
        provenance: "synthetic adapter fixture".into(),
    }
}
fn instance(game: &CatalogGame, key: &str) -> CatalogInstance {
    CatalogInstance {
        device_id: "synthetic-device".into(),
        adapter: "dolphin".into(),
        installation_key: key.into(),
        game_id: Some(game.identity.id().unwrap()),
        runtime: "Recompilation".into(),
        label: game.title.clone(),
        location: "C:/Synthetic/Saves".into(),
    }
}
fn alias(instance: &CatalogInstance) -> CatalogAlias {
    CatalogAlias {
        device_id: instance.device_id.clone(),
        adapter: instance.adapter.clone(),
        legacy_target_id: "dolphin:retrorewind".into(),
        instance_id: instance.id().unwrap(),
    }
}
#[test]
fn games_are_platform_scoped_and_legacy_aliases_preserve_distinct_installations() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let first = game("switch", "01000000", "Same title");
    let second = game("switch2", "01000000", "Same title");
    assert_ne!(first.identity.id().unwrap(), second.identity.id().unwrap());
    let one = instance(&first, "installation-A");
    let two = instance(&first, "installation-B");
    let a = alias(&one);
    let b = alias(&two);
    assert_eq!(
        db.upsert(0, &[first.clone(), second], &[one.clone()], &[a.clone()])
            .unwrap(),
        1
    );
    assert_eq!(
        db.resolve_alias(&a.device_id, &a.adapter, &a.legacy_target_id)
            .unwrap(),
        AliasResolution::Unique(one.id().unwrap())
    );
    assert_eq!(db.upsert(1, &[], &[two.clone()], &[b]).unwrap(), 2);
    assert_eq!(
        db.resolve_alias(&a.device_id, &a.adapter, &a.legacy_target_id)
            .unwrap(),
        AliasResolution::Ambiguous
    );
    assert_eq!(db.search("same", None, 10).unwrap().games.len(), 2);
    assert_eq!(
        db.instance(&one.id().unwrap()).unwrap().unwrap().runtime,
        "Recompilation"
    );
    drop(db);
    let db = GameCatalog::open(&f.root, false).unwrap();
    assert_eq!(db.generation().unwrap(), 2);
    assert_eq!(
        db.instance(&two.id().unwrap()).unwrap().unwrap().game_id,
        Some(first.identity.id().unwrap())
    );
}
#[test]
fn updates_are_idempotent_stale_writes_hold_and_user_titles_win() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let mut entry = game("wii", "RMCP", "User title");
    entry.source = CatalogSource::User;
    let mut item = instance(&entry, "stable-host-key");
    let original = item.id().unwrap();
    let a = alias(&item);
    let generation = db
        .upsert(0, &[entry.clone()], &[item.clone()], &[a.clone()])
        .unwrap();
    assert_eq!(
        db.upsert(generation, &[entry.clone()], &[item.clone()], &[a])
            .unwrap(),
        generation
    );
    let mut inferior = entry.clone();
    inferior.source = CatalogSource::Catalog;
    inferior.title = "Catalog title".into();
    assert_eq!(
        db.upsert(generation, &[inferior], &[], &[]).unwrap(),
        generation
    );
    assert_eq!(
        db.search("user", None, 10).unwrap().games[0].title,
        "User title"
    );
    item.location = "D:/Moved/Saves".into();
    assert_eq!(item.id().unwrap(), original);
    assert_eq!(
        db.upsert(generation, &[], &[item], &[]).unwrap(),
        generation + 1
    );
    assert_eq!(
        db.upsert(generation, &[entry], &[], &[]),
        Err(CatalogError::Changed)
    );
}
#[test]
fn a_failed_batch_does_not_merge_games_or_leave_partial_metadata() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let first = game("wii", "RMCP", "First");
    let second = game("wii", "OTHER", "Second");
    let item = instance(&first, "stable");
    db.upsert(0, &[first], &[item.clone()], &[]).unwrap();
    let mut wrong = item.clone();
    wrong.game_id = Some(second.identity.id().unwrap());
    assert_eq!(
        db.upsert(1, &[second], &[wrong], &[]),
        Err(CatalogError::Changed)
    );
    assert!(db.search("second", None, 10).unwrap().games.is_empty());
    assert_eq!(db.generation().unwrap(), 1);
    let mut broken = alias(&item);
    broken.device_id = "other-device".into();
    assert_eq!(
        db.upsert(1, &[], &[], &[broken]),
        Err(CatalogError::Changed)
    );
    assert_eq!(db.generation().unwrap(), 1);
}
#[test]
fn indexed_paging_casefold_and_sql_metacharacters_stay_bounded_data() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let mut games = (0..205)
        .map(|n| game("wii", &format!("TITLE{n:04}"), &format!("Game {n:04}")))
        .collect::<Vec<_>>();
    games.push(game("wii", "STRASSE", "Straße"));
    games.push(game("wii", "SQL", "'; DROP TABLE games; --"));
    games.push(game("wii", "MAX", &format!("\u{10ffff}Suffix")));
    db.upsert(0, &games, &[], &[]).unwrap();
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    loop {
        let page = db.search("game", cursor.as_ref(), 50).unwrap();
        assert!(page.games.len() <= 50);
        for row in page.games {
            assert!(seen.insert(row.id));
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 205);
    assert_eq!(
        db.search("STRASS", None, 10).unwrap().games[0].title,
        "Straße"
    );
    assert_eq!(db.search("'; DROP", None, 10).unwrap().games.len(), 1);
    assert_eq!(db.search("\u{10ffff}", None, 10).unwrap().games.len(), 1);
    assert_eq!(db.generation().unwrap(), 1);
    assert!(matches!(
        db.search("", None, 101),
        Err(CatalogError::InvalidRecord)
    ));
    let plan:String=db.db.query_row("EXPLAIN QUERY PLAN SELECT game_id FROM games INDEXED BY games_by_title WHERE title_sort>=?1 ORDER BY title_sort,game_id LIMIT 50",["game"],|r|r.get(3)).unwrap();
    assert!(plan.contains("games_by_title"));
    let page = db.search("game", None, 50).unwrap();
    db.upsert(1, &[game("wii", "ADDED", "Game added")], &[], &[])
        .unwrap();
    assert!(matches!(
        db.search("game", page.next.as_ref(), 50),
        Err(CatalogError::Changed)
    ));
}
#[test]
fn foreign_newer_corrupt_or_unexpected_schemas_are_retained_without_reset() {
    let f = Fixture::new();
    let path = f.root.join("games.db");
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE foreign_data(value TEXT);INSERT INTO foreign_data VALUES('preserve');",
        )
        .unwrap();
    }
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        GameCatalog::open(&f.root, true),
        Err(CatalogError::ForeignDatabase)
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    let f = Fixture::new();
    drop(GameCatalog::open(&f.root, true).unwrap());
    let path = f.root.join("games.db");
    {
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
    }
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        GameCatalog::open(&f.root, true),
        Err(CatalogError::UnsupportedSchema)
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    let f = Fixture::new();
    fs::write(f.root.join("games.db"), b"not sqlite; preserve this file").unwrap();
    assert!(matches!(
        GameCatalog::open(&f.root, true),
        Err(CatalogError::Corrupt)
    ));
    assert_eq!(
        fs::read(f.root.join("games.db")).unwrap(),
        b"not sqlite; preserve this file"
    );
    let f = Fixture::new();
    drop(GameCatalog::open(&f.root, true).unwrap());
    let path = f.root.join("games.db");
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER unexpected AFTER INSERT ON games BEGIN DELETE FROM games;END;",
        )
        .unwrap();
    }
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        GameCatalog::open(&f.root, true),
        Err(CatalogError::Corrupt)
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
}
#[test]
fn hard_links_redirects_and_missing_roots_do_not_open_a_catalog() {
    let f = Fixture::new();
    assert!(GameCatalog::open(&f.base.join("Missing/Catalog-v1"), true).is_err());
    assert!(!f.base.join("Missing").exists());
    drop(GameCatalog::open(&f.root, true).unwrap());
    let path = f.root.join("games.db");
    let alias = f.base.join("linked.db");
    fs::hard_link(&path, &alias).unwrap();
    assert!(matches!(
        GameCatalog::open(&f.root, false),
        Err(CatalogError::UnsafePath)
    ));
    fs::remove_file(alias).unwrap();
    let redirected = f.base.join("Redirect");
    fs::create_dir(&redirected).unwrap();
    let link = redirected.join("Catalog-v1");
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&f.root)
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&f.root, &link).unwrap();
    assert!(matches!(
        GameCatalog::open(&link, false),
        Err(CatalogError::UnsafePath)
    ));
    fs::remove_dir(&link).unwrap_or_else(|_| fs::remove_file(&link).unwrap());
}
#[test]
fn independent_connections_do_not_lose_another_catalog_update() {
    let f = Fixture::new();
    let mut first = GameCatalog::open(&f.root, true).unwrap();
    let mut second = GameCatalog::open(&f.root, false).unwrap();
    first
        .upsert(0, &[game("wii", "A", "First")], &[], &[])
        .unwrap();
    assert_eq!(
        second.upsert(0, &[game("wii", "B", "Second")], &[], &[]),
        Err(CatalogError::Changed)
    );
    assert_eq!(second.search("", None, 10).unwrap().games.len(), 1);
}

#[test]
fn schema_one_upgrades_without_losing_game_alias_or_generation() {
    let f = Fixture::new();
    let game = game("wii", "RMCP01", "Synthetic Mario Kart");
    let item = instance(&game, "fixture-install");
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    db.upsert(0, &[game], &[item.clone()], &[alias(&item)])
        .unwrap();
    // Schema-v1 has exactly the original four tables and no local identity.
    db.db
        .execute_batch(
            "DROP TABLE catalog_media; DROP TABLE catalog_identity; PRAGMA user_version=1;",
        )
        .unwrap();
    drop(db);
    let db = GameCatalog::open(&f.root, false).unwrap();
    assert_eq!(db.generation().unwrap(), 1);
    assert_eq!(db.search("Synthetic", None, 10).unwrap().games.len(), 1);
    assert_eq!(
        db.resolve_alias("synthetic-device", "dolphin", "dolphin:retrorewind")
            .unwrap(),
        AliasResolution::Unique(item.id().unwrap())
    );
    let device = db.local_device_id().unwrap();
    drop(db);
    assert_eq!(
        GameCatalog::open(&f.root, false)
            .unwrap()
            .local_device_id()
            .unwrap(),
        device
    );
}
fn observed(f: &Fixture, id: &str, leaf: &str) -> crate::LibraryTarget {
    crate::LibraryTarget {
        display_emulator: None,
        game: None,
        id: id.into(),
        title_id: "Not canonical evidence".into(),
        name: "Same display name".into(),
        emulator: "Recompilation".into(),
        kind: "FILE".into(),
        path: f.base.join("NoSaveReads").join(leaf),
        enabled: false,
        review: "Synthetic observation".into(),
    }
}
#[test]
fn discovery_records_distinct_locations_without_guessing_games_or_reading_saves() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let targets = [
        observed(&f, "dolphin:retrorewind", "A.sav"),
        observed(&f, "dolphin:retrorewind", "B.sav"),
        observed(&f, "custom:fixture", "C.sav"),
    ];
    let report = db.record_discovery(&targets).unwrap();
    assert_eq!(report.bindings.len(), 3);
    assert_ne!(
        report.bindings[0].instance_id,
        report.bindings[1].instance_id
    );
    assert!(report.bindings.iter().all(|b| b.game_id.is_none()));
    assert!(db.search("", None, 10).unwrap().games.is_empty());
    let local = db.local_device_id().unwrap();
    assert_eq!(
        db.resolve_alias(&local, "dolphin", "dolphin:retrorewind")
            .unwrap(),
        AliasResolution::Ambiguous
    );
    let item = db
        .instance(&report.bindings[0].instance_id)
        .unwrap()
        .unwrap();
    assert_eq!(item.runtime, "Recompilation");
    assert_eq!(
        db.record_discovery(&targets).unwrap().generation,
        report.generation
    );
    drop(db);
    let mut db = GameCatalog::open(&f.root, false).unwrap();
    assert_eq!(
        db.record_discovery(&targets).unwrap().bindings[0].instance_id,
        report.bindings[0].instance_id
    );
    assert!(!f.base.join("NoSaveReads").exists());
}
#[test]
fn discovery_retains_later_canonical_associations_and_prevalidates_large_batches() {
    let f = Fixture::new();
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let mut targets = (0..501)
        .map(|n| observed(&f, &format!("custom:{n}"), &format!("{n}.sav")))
        .collect::<Vec<_>>();
    targets.last_mut().unwrap().kind = "INVALID".into();
    assert!(matches!(
        db.record_discovery(&targets),
        Err(CatalogError::InvalidRecord)
    ));
    assert_eq!(db.generation().unwrap(), 0);
    targets.last_mut().unwrap().kind = "FILE".into();
    let report = db.record_discovery(&targets).unwrap();
    assert_eq!(report.generation, 2); // two bounded metadata transactions
    let game = game("wii", "fixture", "Canonical title");
    let mut item = db
        .instance(&report.bindings[0].instance_id)
        .unwrap()
        .unwrap();
    item.game_id = Some(game.identity.id().unwrap());
    let generation = db
        .upsert(report.generation, &[game], &[item.clone()], &[])
        .unwrap();
    let repeat = db.record_discovery(&targets).unwrap();
    assert_eq!(repeat.generation, generation);
    assert_eq!(repeat.bindings[0].game_id, item.game_id);
    assert!(!f.base.join("NoSaveReads").exists());
}

#[test]
fn adapter_title_evidence_enriches_games_in_batches_without_merging_save_instances() {
    let f = Fixture::new();
    let title = "0004000000123400";
    let mut config = crate::AdapterConfig::default();
    for key in ["azahar", "citra"] {
        let root = f.base.join(key);
        fs::create_dir_all(root.join("Profile/Identity/title/00040000/00123400/data")).unwrap();
        config.roots.insert(key.into(), vec![root]);
    }
    // Deliberately different display names from two runtimes, same platform ID.
    config
        .titles
        .insert(format!("azahar:{title}"), "Zebra title".into());
    config
        .titles
        .insert(format!("citra:{title}"), "Alpha title".into());
    for (key, field, value) in [
        ("ppsspp", "DISC_ID", "ULUS12345"),
        ("rpcs3", "TITLE_ID", "BLUS12345"),
        ("vita3k", "TITLE_ID", "PCSE12345"),
    ] {
        let root = f.base.join(key);
        let save = root.join("Legacy-folder-name-unchanged");
        fs::create_dir_all(&save).unwrap();
        let identifier = format!("{value}\0");
        fs::write(
            save.join("PARAM.SFO"),
            crate::sfo::fixture(&[
                ("TITLE", 0x204, b"Synthetic Sony title\0"),
                (field, 0x204, identifier.as_bytes()),
            ]),
        )
        .unwrap();
        config.roots.insert(key.into(), vec![root]);
    }
    let nand = f.base.join("Dolphin");
    fs::create_dir_all(nand.join("Wii/title/00010000/524d4350/data")).unwrap();
    fs::write(nand.join("Wii/title/00010000/524d4350/data/rksys.dat"), b"fixture").unwrap();
    config.roots.insert("dolphin".into(), vec![nand]);
    let mut targets = crate::discover_adapters(&config).unwrap();
    assert_eq!(targets.len(), 6, "{:?}", targets.iter().map(|t| &t.id).collect::<Vec<_>>());
    assert!(targets.iter().all(|target| target.game.is_some()));
    assert!(
        targets
            .iter()
            .filter(|target| target.id.starts_with("ppsspp:")
                || target.id.starts_with("rpcs3:")
                || target.id.starts_with("vita3k:"))
            .all(|target| target.id.ends_with("Legacy-folder-name-unchanged"))
    );
    let cemu = f.base.join("mlc01");
    fs::create_dir_all(cemu.join("usr/save/00040000/00123400/user")).unwrap();
    targets.extend(crate::discover_cemu_with_options(&cemu, None, true).unwrap());
    assert_eq!(targets.len(), 7);
    let mut db = GameCatalog::open(&f.root, true).unwrap();
    let receipt = db.record_discovery(&targets).unwrap();
    assert_eq!(db.search("", None, 100).unwrap().games.len(), 6);
    assert_eq!(db.search("Alpha", None, 100).unwrap().games.len(), 1);
    assert_eq!(db.search("Zebra", None, 100).unwrap().games.len(), 0);
    let azahar = targets
        .iter()
        .position(|t| t.id.starts_with("azahar:"))
        .unwrap();
    let citra = targets
        .iter()
        .position(|t| t.id.starts_with("citra:"))
        .unwrap();
    assert_eq!(
        receipt.bindings[azahar].game_id,
        receipt.bindings[citra].game_id
    );
    assert_ne!(
        receipt.bindings[azahar].instance_id,
        receipt.bindings[citra].instance_id
    );
    assert_ne!(
        receipt.bindings[azahar].game_id,
        receipt.bindings.last().unwrap().game_id
    );
    assert_eq!(
        db.record_discovery(&targets).unwrap().generation,
        receipt.generation
    );
    targets.reverse();
    assert_eq!(
        db.record_discovery(&targets).unwrap().generation,
        receipt.generation
    );
    // Typed observations cannot replace a known game's identity at the same save.
    let mut changed = targets.pop().unwrap();
    changed.game.as_mut().unwrap().identity.external_id = "OTHER".into();
    assert!(matches!(
        db.record_discovery(&[changed]),
        Err(CatalogError::Changed)
    ));
    assert_eq!(db.generation().unwrap(), receipt.generation);
    // A selected override cannot inherit evidence read from the original root.
    for target in crate::discover_adapters(&config).unwrap() {
        config
            .overrides
            .insert(target.id.clone(), f.base.join("Other selected directory"));
    }
    assert!(
        crate::discover_adapters(&config)
            .unwrap()
            .iter()
            .all(|t| t.game.is_none())
    );
}
