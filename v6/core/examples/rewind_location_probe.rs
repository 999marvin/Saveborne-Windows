//! Read-only performance probe. Prints counts/timing, never paths or file bytes.
use std::io::Read;
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 2 {
        eprintln!("Usage: rewind_location_probe <WindowsScanRequest.json>");
        return ExitCode::from(64);
    }
    let read = || -> Result<saveborne_core::WindowsScanRequest, ()> {
        let mut bytes = Vec::new();
        std::fs::File::open(&args[1])
            .map_err(|_| ())?
            .take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if bytes.len() > 1_048_576 {
            return Err(());
        }
        serde_json::from_slice(&bytes).map_err(|_| ())
    };
    let Ok(request) = read() else {
        eprintln!("Invalid or unreadable location request.");
        return ExitCode::from(2);
    };
    let started = Instant::now();
    let files = match saveborne_core::discover_windows_retro_rewind_files(request) {
        Ok(files) => files,
        Err(_) => {
            eprintln!("Configured save locations could not be inspected.");
            return ExitCode::from(3);
        }
    };
    let elapsed = started.elapsed();
    let ratings = files
        .iter()
        .filter(|file| file.role == saveborne_core::RetroRewindFileRole::Rating)
        .count();
    println!("Configured-location lookup only; no recursive system search or save-content reads.");
    println!(
        "Rating files: {ratings}; profile files: {}",
        files.len() - ratings
    );
    println!("Elapsed_ms: {:.3}", elapsed.as_secs_f64() * 1000.0);
    ExitCode::SUCCESS
}
