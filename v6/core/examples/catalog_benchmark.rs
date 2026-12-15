//! Synthetic metadata only. Never opens a real profile or discovers saves.
use saveborne_core::{CatalogGame, CatalogSource, GameCatalog, GameIdentity};
use std::{fs, path::PathBuf, time::Instant};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let leaf = self.0.file_name().unwrap();
        assert!(
            leaf.to_string_lossy()
                .starts_with("saveborne-catalog-benchmark-")
        );
        assert_eq!(fs::canonicalize(&self.0).unwrap(), parent.join(leaf));
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn main() {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).unwrap();
    let suffix = random
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let fixture =
        Fixture(std::env::temp_dir().join(format!("saveborne-catalog-benchmark-{suffix}")));
    fs::create_dir(&fixture.0).unwrap();
    let root = fixture.0.join("Catalog-v1");
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(&root).unwrap();
    let mut db = GameCatalog::open(&root, true).unwrap();
    let start = Instant::now();
    let mut generation = 0;
    for batch in 0..10 {
        let rows = (batch * 1000..(batch + 1) * 1000)
            .map(|n| CatalogGame {
                identity: GameIdentity {
                    namespace: "synthetic".into(),
                    platform: "fixture".into(),
                    external_id: format!("{n:08}"),
                },
                title: format!("Game {n:08}"),
                source: CatalogSource::Catalog,
                provenance: "Synthetic benchmark; no real library".into(),
            })
            .collect::<Vec<_>>();
        generation = db.upsert(generation, &rows, &[], &[]).unwrap();
    }
    println!(
        "Synthetic 10,000-game insert (10 durable batches): {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let start = Instant::now();
    let mut cursor = None;
    let mut seen = 0;
    loop {
        let page = db.search("Game ", cursor.as_ref(), 100).unwrap();
        seen += page.games.len();
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, 10_000);
    println!(
        "All 100 indexed pages (100 rows each): {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let start = Instant::now();
    for _ in 0..1000 {
        assert_eq!(
            db.search("Game 000099", None, 100).unwrap().games.len(),
            100
        );
    }
    println!(
        "Mean warm prefix query (100 rows; 1,000 calls): {:.3} ms",
        start.elapsed().as_secs_f64()
    );
    drop(db);
    drop(fixture);
}
