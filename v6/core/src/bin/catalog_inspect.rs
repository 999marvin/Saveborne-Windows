//! Offline, read-only catalog inspection/export. Never opens a profile or key.
use rusqlite::{Connection,OpenFlags};
use std::{fs::OpenOptions,path::Path,time::Duration};

fn inspect(db_path:&Path,csv_path:Option<&Path>)->Result<(),Box<dyn std::error::Error>>{
    let db=Connection::open_with_flags(db_path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN;")?;
    let application:i64=db.pragma_query_value(None,"application_id",|r|r.get(0))?;
    if application!=0x53424743{return Err("This is not a Saveborne game catalog".into())}
    let count:i64=db.query_row("SELECT count(*) FROM games",[],|r|r.get(0))?;
    let instances:i64=db.query_row("SELECT count(*) FROM instances",[],|r|r.get(0))?;
    println!("Catalog: {count} game entries; {instances} discovered save instances.");
    let mut statement=db.prepare("SELECT platform,count(*) FROM games GROUP BY platform ORDER BY platform")?;
    for row in statement.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?{let(platform,count)=row?;println!("{platform}: {count}")}
    if let Some(path)=csv_path{
        let file=OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut writer=csv::Writer::from_writer(file);
        writer.write_record(["Platform","Title ID","Game","Namespace","Source"])?;
        let mut rows=db.prepare("SELECT platform,external_id,title,namespace,provenance FROM games ORDER BY platform,title_sort,external_id")?;
        for row in rows.query_map([],|r|Ok([r.get::<_,String>(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?]))?{
            let mut cells=row?;
            // Catalog labels are remote metadata, never spreadsheet formulas.
            for value in &mut cells{if value.trim_start().starts_with(['=','+','-','@']){value.insert(0,'\'');}}
            writer.write_record(cells)?;
        }
        writer.flush()?;println!("Created a CSV copy of catalog names and IDs. Database unchanged.");
    }
    Ok(())
}
fn main(){
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if !(1..=2).contains(&args.len()){eprintln!("Usage: catalog_inspect <games.db> [new-preview.csv]");std::process::exit(2)}
    if let Err(error)=inspect(Path::new(&args[0]),args.get(1).map(Path::new)){eprintln!("Catalog inspection failed: {error}");std::process::exit(1)}
}
