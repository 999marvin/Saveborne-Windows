//! Reproducible, synthetic Windows directory-metadata benchmark. No live saves.
use std::fs;
use std::io;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn main() -> io::Result<()> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "saveborne-metadata-bench-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&root)?;
    let result = (|| {
        for index in 0..10_000 {
            fs::File::create_new(root.join(format!("fixture-{index}.dat")))?;
        }
        let mut fresh_times = Vec::new();
        let mut cached_times = Vec::new();
        for iteration in 0..6 {
            // Alternate order to avoid giving either method every warm-cache run.
            for cached in if iteration % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let started = Instant::now();
                let mut count = 0;
                for entry in fs::read_dir(&root)? {
                    let entry = entry?;
                    let metadata = if cached {
                        entry.metadata()?
                    } else {
                        fs::symlink_metadata(entry.path())?
                    };
                    if metadata.is_file() {
                        count += 1;
                    }
                }
                assert_eq!(count, 10_000);
                let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
                if cached {
                    cached_times.push(milliseconds);
                } else {
                    fresh_times.push(milliseconds);
                }
            }
        }
        fresh_times.sort_by(f64::total_cmp);
        cached_times.sort_by(f64::total_cmp);
        println!("Synthetic files: 10000; alternating runs per method: 6");
        println!(
            "Fresh path metadata median_ms: {:.3}",
            (fresh_times[2] + fresh_times[3]) / 2.0
        );
        println!(
            "Directory entry metadata median_ms: {:.3}",
            (cached_times[2] + cached_times[3]) / 2.0
        );
        // Exercise the production cursor on this same non-emulator fixture.
        let started = Instant::now();
        let mut search = saveborne_core::LocationSearch::new(vec![root.clone()]);
        loop {
            let progress = search.step(1024);
            assert!(progress.found.is_empty());
            if progress.complete {
                assert_eq!(progress.entries_examined, 10_000);
                assert_eq!(progress.skipped, 0);
                break;
            }
        }
        println!(
            "Production cursor total_ms: {:.3}",
            started.elapsed().as_secs_f64() * 1000.0
        );
        Ok(())
    })();
    // This directory was freshly created by this invocation, with no supplied paths.
    let expected = fs::canonicalize(std::env::temp_dir())?.join(root.file_name().unwrap());
    if fs::canonicalize(&root)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Fixture cleanup path changed",
        ));
    }
    fs::remove_dir_all(&root)?;
    result
}
