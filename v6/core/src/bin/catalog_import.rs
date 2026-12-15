//! Explicit metadata-only catalog import. Never opens saves, profiles or keys.
use saveborne_core::{GameCatalog,CatalogSource};
use std::{path::Path,io::Read};
fn main(){
    let args:Vec<_>=std::env::args().skip(1).collect();
    let result=(||->Result<(),String>{
        if args.len()!=4{return Err("Usage: catalog_import <Catalog-v1> <wiitdb|switch|switch-2|json|user-json|playstation:psp|playstation:ps3|playstation:vita|playstation:ps4|playstation:ps5|orbis:CUSA12345|prospero:PPSA12345> <input-file> <source-label>".into())}
        let file=std::fs::File::open(&args[2]).map_err(|_|"Cannot read catalog input")?;let mut bytes=Vec::new();
        file.take(8*1024*1024+1).read_to_end(&mut bytes).map_err(|_|"Cannot read catalog input")?;
        let mut db=GameCatalog::open(Path::new(&args[0]),false).map_err(|_|"Cannot open existing catalog safely")?;
        let count=match args[1].as_str(){
            "wiitdb"=>db.import_wiitdb_titles(&bytes),
            "switch"|"switch-2"=>db.import_switchbrew_titles(&args[1],&bytes),
            "json"|"user-json"=>db.import_console_title_json(&bytes,&args[3],if args[1]=="user-json"{CatalogSource::User}else{CatalogSource::Catalog}),
            format if format.starts_with("playstation:")=>db.import_playstation_snapshot(&format[12..],&bytes),
            format if format.starts_with("orbis:")=>db.import_playstation_title_page("ps4",&format[6..],&bytes),
            format if format.starts_with("prospero:")=>db.import_playstation_title_page("ps5",&format[9..],&bytes),
            _=>return Err("Unknown catalog format".into()),
        }.map_err(|error|format!("Catalog input rejected: {error:?}; existing saves and preferences unchanged"))?;
        println!("Imported {count} catalog entries. No save/profile/key access.");Ok(())
    })();
    if let Err(message)=result{eprintln!("{message}");std::process::exit(1)}
}
