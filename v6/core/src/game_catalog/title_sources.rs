//! Names/IDs only: catalog records never grant save destination authority.
use super::*;
use scraper::{Html,Selector,ElementRef};
use serde::Deserialize;

fn source(platform:&str)->Option<&'static str>{match platform{
    "switch"=>Some("https://switchbrew.org/wiki/Title_list/Games"),
    "switch-2"=>Some("https://switch2brew.org/wiki/Title_list/Games"),
    _=>None,
}}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TitleRow{namespace:String,platform:String,external_id:String,title:String}

pub(super) fn playstation_identity(platform:&str,raw:&str)->Option<GameIdentity>{
    if !matches!(platform,"ps4"|"ps5"){return None;}
    crate::title_identity::sony(platform,raw,"Title metadata",CatalogSource::Catalog).map(|game|game.identity)
}
fn playstation_url(identity:&GameIdentity)->String{
    format!("https://{}/{}",if identity.platform=="ps4"{"orbispatches.com"}else{"prosperopatches.com"},identity.external_id)
}
fn playstation_loaded(identity:&GameIdentity)->String{format!("titles-loaded:{}:{}",identity.platform,identity.external_id)}
impl GameCatalog{
    /// Validated ID/name metadata only. Preserve existing web, local and user
    /// names; replacing an older copy of this same snapshot remains possible.
    pub fn import_playstation_snapshot(&mut self,platform:&str,bytes:&[u8])->Result<usize,CatalogError>{
        if !matches!(platform,"psp"|"ps3"|"vita"|"ps4"|"ps5"){return Err(CatalogError::InvalidRecord);}
        let provenance="Local PlayStation catalog";
        if bytes.len()>8*1024*1024{return Err(CatalogError::Limit);}
        let mut rows:Vec<TitleRow>=serde_json::from_slice(bytes).map_err(|_|CatalogError::InvalidRecord)?;
        if rows.is_empty() || rows.len()>50_000{return Err(CatalogError::InvalidRecord);}
        for row in &rows{
            let identity=crate::title_identity::sony(platform,&row.external_id,&row.title,CatalogSource::Catalog).ok_or(CatalogError::InvalidRecord)?.identity;
            if row.platform!=platform || row.namespace!=identity.namespace || row.external_id!=identity.external_id || !text(&row.title,512) || row.title.trim().eq_ignore_ascii_case(&row.external_id) || row.title.contains('\u{fffd}') || matches!(row.title.trim(),"-"|"?"|"Unknown"){return Err(CatalogError::InvalidRecord);}
        }
        let namespace=if platform=="psp"{"sony-disc"}else{"sony-title"};
        let protected={let mut query=self.db.prepare("SELECT external_id FROM games WHERE namespace=?1 AND platform=?2 AND priority>=40 AND provenance<>?3").map_err(sql)?;
            query.query_map(rusqlite::params![namespace,platform,provenance],|row|row.get::<_,String>(0)).map_err(sql)?.collect::<Result<std::collections::BTreeSet<_>,_>>().map_err(sql)?};
        rows.retain(|row|!protected.contains(&row.external_id));
        if rows.is_empty(){return Ok(0);}
        self.import_title_rows(rows,provenance,CatalogSource::Catalog)
    }
    /// Exact ID/name metadata only. Page links never become download/save paths.
    pub fn import_playstation_title_page(&mut self,platform:&str,raw:&str,bytes:&[u8])->Result<usize,CatalogError>{
        if bytes.len()>2*1024*1024{return Err(CatalogError::Limit);}
        let identity=playstation_identity(platform,raw).ok_or(CatalogError::InvalidRecord)?;
        let input=std::str::from_utf8(bytes).map_err(|_|CatalogError::InvalidRecord)?;
        let html=Html::parse_document(input);
        let selector=Selector::parse("meta[property='og:title']").map_err(|_|CatalogError::InvalidRecord)?;
        let mut values=html.select(&selector);
        let value=values.next().and_then(|node|node.value().attr("content")).ok_or(CatalogError::InvalidRecord)?;
        if values.next().is_some(){return Err(CatalogError::InvalidRecord);}
        let prefix=format!("{}:",identity.external_id);
        let title=value.strip_prefix(&prefix).ok_or(CatalogError::InvalidRecord)?.split_whitespace().collect::<Vec<_>>().join(" ");
        let heading=Selector::parse("h1").map_err(|_|CatalogError::InvalidRecord)?;
        if !text(&title,512) || title.eq_ignore_ascii_case("unknown") || !html.select(&heading).any(|node|node.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")==title){return Err(CatalogError::InvalidRecord);}
        let loaded=playstation_loaded(&identity);let provenance=playstation_url(&identity);
        let count=self.import_title_rows(vec![TitleRow{namespace:identity.namespace,platform:identity.platform,external_id:identity.external_id,title}],&provenance,CatalogSource::Catalog)?;
        self.media_put(&loaded,&media::now().to_string()).map_err(|_|CatalogError::Access)?;
        Ok(count)
    }
    /// Bound optional name lookups; cached/failing IDs do not consume the next batch.
    pub(crate) fn refresh_playstation_titles(&mut self,identities:&[GameIdentity],force:bool)->Result<usize,u32>{
        if identities.len()>5000{return Err(102);}
        let mut seen=std::collections::BTreeSet::new();let mut requested=Vec::new();
        for identity in identities{
            let canonical=playstation_identity(&identity.platform,&identity.external_id).filter(|_|identity.namespace=="sony-title").ok_or(102u32)?;
            if seen.insert((canonical.platform.clone(),canonical.external_id.clone())){requested.push(canonical);}
        }
        let start=std::time::Instant::now();let mut fetched=0;let mut imported=0;let mut failure=None;let mut client=None;
        for identity in requested{
            // A known offline name needs no network round trip. Explicit refresh
            // still updates observed/requested IDs from the selected websites.
            if !force && self.title_for(&identity)?.is_some(){continue;}
            let loaded=playstation_loaded(&identity);let attempt=format!("titles-attempt:{}:{}",identity.platform,identity.external_id);
            let fresh=|value:Option<String>,limit:u64|value.and_then(|v|v.parse::<u64>().ok()).and_then(|t|media::now().checked_sub(t)).is_some_and(|age|age<limit);
            if !force && (fresh(self.media_get(&loaded)?,7*86400) || fresh(self.media_get(&attempt)?,600)){continue;}
            if fetched>=(if force{32}else{8}) || start.elapsed()>=Duration::from_secs(if force{8}else{3}){break;}
            fetched+=1;self.media_put(&attempt,&media::now().to_string())?;
            if client.is_none(){client=Some(media::client()?);}
            let url=playstation_url(&identity);
            let result=(||{
                let response=client.as_ref().unwrap().get(&url).timeout(Duration::from_secs(3)).send().map_err(|_|101u32)?;
                if response.url().as_str()!=url{return Err(102);}
                let bytes=media::body(response,2*1024*1024)?;
                self.import_playstation_title_page(&identity.platform,&identity.external_id,&bytes).map_err(|_|102u32)
            })();
            match result{Ok(count)=>imported+=count,Err(code)=>{failure.get_or_insert(code);}}
        }
        match failure{Some(code)=>Err(code),None=>Ok(imported)}
    }
    fn refresh_known_playstation_titles(&mut self,platform:&str,force:bool)->Result<usize,u32>{
        let identities={
            let mut query=self.db.prepare("SELECT g.external_id FROM games g LEFT JOIN catalog_media m ON m.key='titles-loaded:'||g.platform||':'||g.external_id WHERE g.namespace='sony-title' AND g.platform=?1 AND (m.value IS NOT NULL OR EXISTS(SELECT 1 FROM catalog_media a WHERE a.key='titles-attempt:'||g.platform||':'||g.external_id) OR EXISTS(SELECT 1 FROM instances i WHERE i.game_id=g.game_id)) ORDER BY COALESCE(CAST(m.value AS INTEGER),0),g.external_id LIMIT 5000").map_err(|_|104u32)?;
            let rows=query.query_map([platform],|row|row.get::<_,String>(0)).map_err(|_|104u32)?;
            rows.collect::<Result<Vec<_>,_>>().map_err(|_|104u32)?.into_iter().filter_map(|raw|playstation_identity(platform,&raw)).collect::<Vec<_>>()
        };
        self.refresh_playstation_titles(&identities,force)?;
        let count:i64=self.db.query_row("SELECT count(*) FROM games WHERE namespace='sony-title' AND platform=?1 AND priority>=40",[platform],|row|row.get(0)).map_err(|_|104u32)?;
        usize::try_from(count).map_err(|_|104u32)
    }
    /// GameTDB's text format contains Wii AND GameCube IDs without a platform
    /// column. Keep this as lookup metadata; the local adapter establishes the
    /// actual platform. Only unambiguous four-character aliases are generated.
    pub fn import_wiitdb_titles(&mut self,bytes:&[u8])->Result<usize,CatalogError>{
        if bytes.len()>8*1024*1024{return Err(CatalogError::Limit);}
        let input=std::str::from_utf8(bytes).map_err(|_|CatalogError::InvalidRecord)?.trim_start_matches('\u{feff}');let mut lines=input.lines();
        let header=lines.next().ok_or(CatalogError::InvalidRecord)?;
        if !header.starts_with("TITLES = https://www.gametdb.com (type: Wii ") || !text(header,512){return Err(CatalogError::InvalidRecord);}
        let mut rows=Vec::new();
        for line in lines{if line.trim().is_empty(){continue;}let(raw,title)=line.split_once(" = ").ok_or(CatalogError::InvalidRecord)?;
            if !matches!(raw.len(),4|6) || !raw.bytes().all(|c|c.is_ascii_alphanumeric()) || !text(title,512){return Err(CatalogError::InvalidRecord);}
            rows.push(TitleRow{namespace:"gametdb-id".into(),platform:"wii-gamecube".into(),external_id:raw.to_ascii_uppercase(),title:title.into()});if rows.len()>25_000{return Err(CatalogError::Limit);}
        }
        let entries=rows.len();
        self.import_title_rows(rows,header,CatalogSource::Catalog)?;
        self.media_put("wiitdb-bundled-hash",&format!("{:x}",Sha256::digest(bytes))).map_err(|_|CatalogError::Access)?;Ok(entries)
    }
    pub(super) fn wiitdb_title(&self,identity:&GameIdentity)->Result<Option<String>,u32>{
        if !matches!(identity.platform.as_str(),"wii"|"gamecube"){return Ok(None);}
        let raw=identity.external_id.to_ascii_uppercase();let(id,prefix)=if matches!(raw.len(),4|6) && raw.bytes().all(|c|c.is_ascii_uppercase() || c.is_ascii_digit()){
            (raw,false)
        }else if identity.platform=="wii" && identity.namespace=="nintendo-title" && raw.len()==16 && raw.bytes().all(|c|c.is_ascii_hexdigit()) && matches!(&raw[..8],"00010000"|"00010001"|"00010002"|"00010004"){
            let Ok(value)=u32::from_str_radix(&raw[8..],16)else{return Ok(None);};let bytes=value.to_be_bytes();if !bytes.iter().all(|c|c.is_ascii_uppercase() || c.is_ascii_digit()){return Ok(None);}(String::from_utf8(bytes.to_vec()).map_err(|_|102u32)?,true)
        }else{return Ok(None);};
        if prefix{return self.db.query_row("SELECT CASE WHEN count(DISTINCT title)=1 THEN min(title) END FROM games WHERE namespace='gametdb-id' AND platform='wii-gamecube' AND priority>=40 AND (external_id=?1 OR external_id GLOB ?2)",params![id,format!("{id}??")],|row|row.get(0)).map_err(|_|104u32);}
        let key=GameIdentity{namespace:"gametdb-id".into(),platform:"wii-gamecube".into(),external_id:id}.id().map_err(|_|102u32)?;
        self.db.query_row("SELECT title FROM games WHERE game_id=?1 AND priority>=40",[key],|row|row.get(0)).optional().map_err(|_|104u32)
    }
    /// Recovery captions only: a Wii save may share its short ID with mods.
    /// A known maker-01 entry can name that family, never identify the variant
    /// or authorize a restore. Strict title/compatibility lookup stays above.
    pub(super) fn wiitdb_recovery_caption(&self,identity:&GameIdentity)->Result<Option<String>,u32>{
        let raw=identity.external_id.to_ascii_uppercase();
        if identity.platform!="wii" || identity.namespace!="nintendo-title" || raw.len()!=16
            || !raw.bytes().all(|c|c.is_ascii_hexdigit())
            || !matches!(&raw[..8],"00010000"|"00010004"){return Ok(None);}
        let value=u32::from_str_radix(&raw[8..],16).map_err(|_|102u32)?;
        let bytes=value.to_be_bytes();
        if !bytes.iter().all(|c|c.is_ascii_uppercase() || c.is_ascii_digit()){return Ok(None);}
        let disc=format!("{}01",String::from_utf8(bytes.to_vec()).map_err(|_|102u32)?);
        let identity=GameIdentity{namespace:"gametdb-id".into(),platform:"wii-gamecube".into(),external_id:disc};
        let key=identity.id().map_err(|_|102u32)?;
        let title:Option<String>=self.db.query_row("SELECT title FROM games WHERE game_id=?1 AND priority>=40",[key],|row|row.get(0)).optional().map_err(|_|104u32)?;
        Ok(title.filter(|title|text(title,490)).map(|title|format!("{title} · variants")))
    }
    fn import_title_rows(&mut self,rows:Vec<TitleRow>,provenance:&str,origin:CatalogSource)->Result<usize,CatalogError>{
        if rows.is_empty() || rows.len()>50_000 || !text(provenance,512){return Err(CatalogError::InvalidRecord)}
        let mut games=std::collections::BTreeMap::new();
        for row in rows{
            let identity=GameIdentity{namespace:row.namespace,platform:row.platform,external_id:row.external_id};
            let id=identity.id()?;
            if !text(&row.title,512) || matches!(row.title.trim(),"-"|"?"|"Unknown"){return Err(CatalogError::InvalidRecord)}
            let game=CatalogGame{identity,title:row.title,source:origin,provenance:provenance.into()};
            if let Some(old)=games.insert(id,game.clone()){
                if old.title!=game.title{return Err(CatalogError::InvalidRecord)}
            }
        }
        let games=games.into_values().collect::<Vec<_>>();let mut generation=self.generation()?;
        for batch in games.chunks(1000){generation=self.upsert(generation,batch,&[],&[])?;}
        Ok(games.len())
    }
    /// Platform-neutral packs: [{namespace,platform,external_id,title}]. Source
    /// priority is chosen by the trusted caller, never by downloaded records.
    pub fn import_console_title_json(&mut self,bytes:&[u8],provenance:&str,origin:CatalogSource)->Result<usize,CatalogError>{
        if bytes.len()>8*1024*1024{return Err(CatalogError::Limit)}
        let rows:Vec<TitleRow>=serde_json::from_slice(bytes).map_err(|_|CatalogError::InvalidRecord)?;
        self.import_title_rows(rows,provenance,origin)
    }
    /// Import every valid application row from the selected community table.
    pub fn import_switchbrew_titles(&mut self,platform:&str,bytes:&[u8])->Result<usize,CatalogError>{
        let provenance=source(platform).ok_or(CatalogError::InvalidRecord)?;
        if bytes.len()>8*1024*1024{return Err(CatalogError::Limit)}
        let html=Html::parse_document(std::str::from_utf8(bytes).map_err(|_|CatalogError::InvalidRecord)?);
        let selector=Selector::parse("table.wikitable tr").map_err(|_|CatalogError::InvalidRecord)?;
        let mut rows=Vec::new();let mut seen=std::collections::BTreeSet::new();
        for row in html.select(&selector).take(50_001){
            let cells=row.children().filter_map(ElementRef::wrap).filter(|e|e.value().name()=="td").collect::<Vec<_>>();
            if cells.len()<2{continue}
            let raw=cells[0].text().collect::<String>().trim().to_ascii_uppercase();
            let prefix=if platform=="switch"{"010"}else{"040"};
            if raw.len()!=16 || !raw.starts_with(prefix) || !raw.bytes().all(|c|c.is_ascii_hexdigit()){continue}
            let title=cells[1].text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
            if !text(&title,512) || matches!(title.as_str(),"-"|"?") || title.eq_ignore_ascii_case("unknown"){continue}
            // Region/description aliases can repeat an ID. Keep the table's
            // first usable name; downloaded aliases never replace user priority.
            if !seen.insert(raw.clone()){continue}
            rows.push(TitleRow{namespace:"nintendo-title".into(),platform:platform.into(),external_id:raw,title});
        }
        let count=self.import_title_rows(rows,provenance,CatalogSource::Catalog)?;
        self.media_put(&format!("titles-loaded:{platform}"),&media::now().to_string()).map_err(|_|CatalogError::Access)?;
        Ok(count)
    }
    /// Small public metadata downloads, off the UI thread, cached for a week.
    pub fn refresh_console_titles(&mut self,platform:&str,force:bool)->Result<usize,u32>{
        if matches!(platform,"psp"|"ps3"|"vita"){
            let count:i64=self.db.query_row("SELECT count(*) FROM games WHERE platform=?1 AND priority>=40",[platform],|row|row.get(0)).map_err(|_|104u32)?;return usize::try_from(count).map_err(|_|104u32);
        }
        if matches!(platform,"ps4"|"ps5"){return self.refresh_known_playstation_titles(platform,force);}
        let url=source(platform).ok_or(102u32)?;
        let loaded=format!("titles-loaded:{platform}");let attempt=format!("titles-attempt:{platform}");
        let timestamp=|value:Option<String>|value.and_then(|s|s.parse::<u64>().ok()).unwrap_or(0);
        if !force && media::now().saturating_sub(timestamp(self.media_get(&loaded)?))<7*86400{
            let count:i64=self.db.query_row("SELECT count(*) FROM games WHERE platform=?1",[platform],|r|r.get(0)).map_err(|_|104u32)?;
            return usize::try_from(count).map_err(|_|104u32)
        }
        if !force && media::now().saturating_sub(timestamp(self.media_get(&attempt)?))<600{return Ok(0)}
        self.media_put(&attempt,&media::now().to_string())?;
        let bytes=media::body(media::client()?.get(url).send().map_err(|_|101u32)?,8*1024*1024)?;
        let count=self.import_switchbrew_titles(platform,&bytes).map_err(|_|102u32)?;
        self.media_put(&loaded,&media::now().to_string())?;Ok(count)
    }
}

#[cfg(test)]
pub(super) fn synthetic_catalog(platform:&str)->(&'static str,Vec<u8>){
    let id=match platform{"psp"=>"AAPP11042","ps3"=>"BCAS20001","vita"=>"PCSA00001","ps4"=>"CUSA00001","ps5"=>"PPSA01280",_=>panic!("invalid fixture")};
    let ns=if platform=="psp"{"sony-disc"}else{"sony-title"};
    (id,serde_json::to_vec(&serde_json::json!([{"namespace":ns,"platform":platform,"external_id":id,"title":"Sample game"}])).unwrap())
}
#[cfg(test)]
mod tests{
    use super::*;
    struct Fixture(std::path::PathBuf);
    impl Fixture{
        fn new()->Self{let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();let root=std::env::temp_dir().join(format!("saveborne-title-sources-{}-{stamp}",std::process::id()));std::fs::create_dir(&root).unwrap();std::fs::create_dir(root.join("Catalog-v1")).unwrap();Self(root)}
        fn db(&self)->GameCatalog{GameCatalog::open(&self.0.join("Catalog-v1"),true).unwrap()}
    }
    impl Drop for Fixture{fn drop(&mut self){assert_eq!(self.0.parent().unwrap(),std::env::temp_dir());assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-title-sources-"));std::fs::remove_dir_all(&self.0).unwrap();}}
    const SWITCH:&[u8]=br#"<table class="wikitable"><tr><th>ProgramId</th><th>Description</th></tr><tr><td>0100152000022000</td><td>Mario Kart 8 Deluxe</td><td>Game</td></tr><tr><td>0100152000022000</td><td>Regional description alias</td></tr><tr><td>0100000000002000</td><td>Unknown</td></tr><tr><td>0400000000001000</td><td>Wrong platform</td></tr><tr><td>0100000000001000</td><td>A &amp; B</td></tr></table>"#;
    fn ps_page(id:&str,title:&str)->Vec<u8>{format!("<meta property=\"og:title\" content=\"{id}: {title}\"><h1>{title}</h1>").into_bytes()}
    #[test]
    fn local_catalog_loads_all_named_records_without_game_instances(){
        let f=Fixture::new();let mut db=f.db();
        for platform in ["psp","ps3","vita","ps4","ps5"] {
            let (id,pack)=synthetic_catalog(platform);
            assert_eq!(db.import_playstation_snapshot(platform,&pack).unwrap(),1);
            let game=crate::title_identity::sony(platform,id,"Fixture",CatalogSource::Legacy).unwrap();
            assert_eq!(db.title_for(&game.identity).unwrap().as_deref(),Some("Sample game"));
        }
        for table in ["instances","aliases"]{assert_eq!(db.db.query_row(&format!("SELECT count(*) FROM {table}"),[],|row|row.get::<_,i64>(0)).unwrap(),0);}
        assert_eq!(db.db.query_row("SELECT count(*) FROM games WHERE platform='vita'",[],|row|row.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(db.db.query_row("SELECT count(*) FROM games WHERE title=external_id",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    }
    #[test]
    fn playstation_snapshot_preserves_existing_names_and_rejects_bad_batches(){
        let f=Fixture::new();let mut db=f.db();db.import_playstation_title_page("ps4","CUSA12345",&ps_page("CUSA12345","Verified web title")).unwrap();
        let row=|id:&str,title:&str|serde_json::json!({"namespace":"sony-title","platform":"ps4","external_id":id,"title":title});
        db.import_console_title_json(&serde_json::to_vec(&vec![row("CUSA12346","My title")]).unwrap(),"Manual fixture",CatalogSource::User).unwrap();
        let pack=serde_json::to_vec(&vec![row("CUSA12345","Old snapshot title"),row("CUSA12346","Other snapshot title"),row("CUSA12347","Provided title")]).unwrap();assert_eq!(db.import_playstation_snapshot("ps4",&pack).unwrap(),1);
        for(id,title)in[("CUSA12345","Verified web title"),("CUSA12346","My title"),("CUSA12347","Provided title")]{assert_eq!(db.title_for(&playstation_identity("ps4",id).unwrap()).unwrap().as_deref(),Some(title));}
        let before=db.generation().unwrap();for invalid in [row("PPSA12345","Wrong platform"),row("../bad","Unsafe ID"),row("CUSA12348","CUSA12348"),row("CUSA12348","Damaged \u{fffd} name")]{let bytes=serde_json::to_vec(&vec![row("CUSA54321","Never partially imported"),invalid]).unwrap();assert!(db.import_playstation_snapshot("ps4",&bytes).is_err());assert_eq!(db.generation().unwrap(),before);}
        assert!(db.import_playstation_snapshot("vita",&pack).is_err());
        assert_eq!(db.refresh_playstation_titles(&[playstation_identity("ps4","CUSA12347").unwrap()],false),Ok(0));assert_eq!(db.media_get("titles-attempt:ps4:CUSA12347").unwrap(),None);assert_eq!(db.generation().unwrap(),before);
    }
    #[test]
    fn playstation_pages_keep_exact_ids_regions_and_manual_title_priority(){
        let f=Fixture::new();let mut db=f.db();
        for(platform,id)in[("ps4","CUSA12345"),("ps4","CUSA12346"),("ps5","PPSA12345")]{assert_eq!(db.import_playstation_title_page(platform,&id.to_ascii_lowercase(),&ps_page(id,"A &amp; B — 星")).unwrap(),1);}
        let ps4=playstation_identity("ps4","cusa12345").unwrap();let ps5=playstation_identity("ps5","PPSA12345").unwrap();
        assert_ne!(ps4.id().unwrap(),ps5.id().unwrap());assert_eq!(ps4.external_id,"CUSA12345");assert_eq!(db.title_for(&ps4).unwrap().as_deref(),Some("A & B — 星"));
        let provenance:String=db.db.query_row("SELECT provenance FROM games WHERE game_id=?1",[ps4.id().unwrap()],|row|row.get(0)).unwrap();assert_eq!(provenance,"https://orbispatches.com/CUSA12345");
        let count:i64=db.db.query_row("SELECT count(*) FROM games WHERE platform IN ('ps4','ps5')",[],|row|row.get(0)).unwrap();assert_eq!(count,3);
        db.import_console_title_json(br#"[{"namespace":"sony-title","platform":"ps4","external_id":"CUSA12345","title":"My chosen title"}]"#,"User title",CatalogSource::User).unwrap();
        db.import_playstation_title_page("ps4","CUSA12345",&ps_page("CUSA12345","Remote title changed")).unwrap();assert_eq!(db.title_for(&ps4).unwrap().as_deref(),Some("My chosen title"));
        let instances:i64=db.db.query_row("SELECT count(*) FROM instances",[],|row|row.get(0)).unwrap();assert_eq!(instances,0);
    }
    #[test]
    fn playstation_wrong_or_unavailable_pages_keep_existing_metadata_unchanged(){
        let f=Fixture::new();let mut db=f.db();db.import_playstation_title_page("ps4","CUSA12345",&ps_page("CUSA12345","Existing title")).unwrap();let before=db.generation().unwrap();
        let bad=[ps_page("CUSA99999","Wrong ID"),b"<h1>Verify you are human</h1>".to_vec(),b"<meta property='og:title' content='CUSA12345: Other title'><h1>Existing title</h1>".to_vec(),b"<meta property='og:title' content='CUSA12345: Other title'><meta property='og:title' content='CUSA12345: Duplicate'><h1>Other title</h1>".to_vec(),ps_page("CUSA12345","Unknown"),vec![0xff],vec![b'a';2*1024*1024+1]];
        for page in bad{assert!(db.import_playstation_title_page("ps4","CUSA12345",&page).is_err());assert_eq!(db.generation().unwrap(),before);}
        for(platform,id)in[("ps4","PPSA12345"),("ps5","CUSA12345"),("ps3","CUSA12345"),("ps4","../CUSA12345"),("ps4","CUSA1234X"),("ps4","♥USA123")]{assert!(db.import_playstation_title_page(platform,id,&ps_page(id,"Wrong identity")).is_err());assert_eq!(db.generation().unwrap(),before);}
        assert_eq!(db.title_for(&playstation_identity("ps4","CUSA12345").unwrap()).unwrap().as_deref(),Some("Existing title"));
    }
    #[test]
    fn playstation_refresh_uses_cache_cooldown_and_validates_whole_batch_before_network(){
        let f=Fixture::new();let mut db=f.db();let cached=playstation_identity("ps4","CUSA12345").unwrap();let missing=playstation_identity("ps5","PPSA12345").unwrap();
        db.import_playstation_title_page("ps4","CUSA12345",&ps_page("CUSA12345","Cached name")).unwrap();
        db.media_put("titles-attempt:ps5:PPSA12345",&media::now().to_string()).unwrap();let before=db.generation().unwrap();
        assert_eq!(db.refresh_playstation_titles(&[cached.clone(),cached.clone(),missing],false),Ok(0));assert_eq!(db.title_for(&cached).unwrap().as_deref(),Some("Cached name"));assert_eq!(db.generation().unwrap(),before);
        let unrequested=playstation_identity("ps4","CUSA55555").unwrap();let wrong=GameIdentity{namespace:"untrusted".into(),platform:"ps4".into(),external_id:"CUSA12345".into()};
        assert_eq!(db.refresh_playstation_titles(&[unrequested,wrong],false),Err(102));assert_eq!(db.media_get("titles-attempt:ps4:CUSA55555").unwrap(),None);
        assert_eq!(db.refresh_playstation_titles(&[],true),Ok(0));assert_eq!(db.generation().unwrap(),before);
    }
    #[test]
    fn playstation_cached_names_reach_library_and_roms_without_changing_user_names_or_authority(){
        let f=Fixture::new();let mut db=f.db();for id in ["CUSA12345","CUSA12346"]{db.import_playstation_title_page("ps4",id,&ps_page(id,"Catalog name")).unwrap();}
        let profile=f.0.join("profile");let home=f.0.join("home");for path in [&profile,&home,&home.join("one"),&home.join("two")]{std::fs::create_dir(path).unwrap();}
        let key=[b'4';64];let store=crate::ConfigurationStore::open(&profile).unwrap();let mut revision=store.save(&crate::SaveborneConfiguration::fresh().unwrap(),&key,None).unwrap();
        for(name,id,folder)in[("CUSA12345","CUSA12345","one"),("Living room game","CUSA12346","two")]{assert!(crate::edit_profile_target_settings(&profile,&key,&home,&revision,crate::TargetEdit::SaveCustom{id:None,name:name.into(),emulator:"PS4".into(),kind:crate::TargetKind::Dir,path:home.join(folder),title_id:id.into()}).unwrap());revision=store.load(&key).unwrap().unwrap().1;}
        let(config,revision)=store.load(&key).unwrap().unwrap();let backup=config.backup_key().unwrap();let custom=config.discovery_settings().unwrap().custom;
        let mut targets=custom.iter().map(|row|crate::LibraryTarget{display_emulator:None,id:row.id.clone(),title_id:row.title_id.clone(),name:row.name.clone(),emulator:row.emulator.clone(),kind:"DIR".into(),path:row.path.clone().into(),enabled:false,review:String::new(),game:None}).collect::<Vec<_>>();
        db.enrich_discovery_names(&mut targets,&config).unwrap();assert_eq!(targets[0].name,"Catalog name");assert_eq!(targets[1].name,"Living room game");assert!(targets.iter().all(|target|!target.enabled && target.game.as_ref().unwrap().identity.platform=="ps4"));assert_eq!(targets[1].path,home.join("two"));
        assert!(crate::edit_profile_target_settings(&profile,&key,&home,&revision,crate::TargetEdit::Rename{id:targets[0].id.clone(),name:Some("My renamed game".into())}).unwrap());
        let(config,revision)=store.load(&key).unwrap().unwrap();targets[0].name="My renamed game".into();db.enrich_discovery_names(&mut targets,&config).unwrap();assert_eq!(targets[0].name,"My renamed game");
        let mut roms=vec![crate::rom_library::RomGame{id:"rom:ps4-fixture".into(),name:"Old ROM name".into(),emulator:"PS4".into(),display_emulator:None,adapter:"fixture".into(),title_id:"CUSA12345".into(),platform:"ps4".into(),rom_path:home.join("fixture.rom")}];db.enrich_rom_names(&mut roms,&config);assert_eq!(roms[0].name,"Catalog name");assert_eq!(roms[0].rom_path,home.join("fixture.rom"));
        let(saved,after)=store.load(&key).unwrap().unwrap();assert_eq!(after,revision);assert_eq!(saved.backup_key().unwrap(),backup);assert!(!roms[0].rom_path.exists());
    }
    const WII_SAMPLE:&[u8]=b"TITLES = https://www.gametdb.com (type: Wii language: EN version: fixture)\nNACE = Sample channel\nRMCP01 = Sample disc\nGZLE01 = Sample cube\n";
    #[test]
    fn local_wiitdb_resolves_disc_and_nand_names(){
        let f=Fixture::new();let mut db=f.db();
        assert_eq!(db.import_wiitdb_titles(WII_SAMPLE).unwrap(),3);
        let title=|platform:&str,id:&str|db.title_for(&GameIdentity{namespace:if id.len()==16{"nintendo-title"}else{"nintendo-disc"}.into(),platform:platform.into(),external_id:id.into()}).unwrap();
        assert_eq!(title("wii","RMCP01").as_deref(),Some("Sample disc"));
        assert_eq!(title("wii","000100014E414345").as_deref(),Some("Sample channel"));
        assert_eq!(title("gamecube","GZLE01").as_deref(),Some("Sample cube"));
        assert_eq!(title("switch","RMCP01"),None);
    }
    #[test]
    fn wiitdb_ambiguous_short_ids_and_malformed_packs_do_not_guess_or_mutate(){
        let f=Fixture::new();let mut db=f.db();let pack=b"TITLES = https://www.gametdb.com (type: Wii language: EN version: fixture)\nABCE01 = First game\nABCE02 = Other game\n";assert_eq!(db.import_wiitdb_titles(pack).unwrap(),2);let identity=GameIdentity{namespace:"nintendo-title".into(),platform:"wii".into(),external_id:"0001000041424345".into()};assert_eq!(db.title_for(&identity).unwrap(),None);let before=db.generation().unwrap();assert!(db.import_wiitdb_titles(b"TITLES = https://www.gametdb.com (type: Wii language: EN version: fixture)\nGOOD01 = Valid\n../bad = Wrong\n").is_err());assert_eq!(before,db.generation().unwrap());
    }
    #[test]
    fn wiitdb_names_reach_save_rows_and_keep_manual_names_and_save_locations(){
        let f=Fixture::new();let mut db=f.db();db.import_wiitdb_titles(WII_SAMPLE).unwrap();let mut config=crate::SaveborneConfiguration::fresh().unwrap();let id="dolphin-wii:000100014e414345";let mut targets=vec![crate::LibraryTarget{display_emulator:None,id:id.into(),title_id:"000100014e414345".into(),name:"Unknown title".into(),emulator:"Dolphin".into(),kind:"DIR".into(),path:f.0.clone(),enabled:false,review:String::new(),game:crate::title_identity::nintendo("wii","000100014e414345","Unknown title",CatalogSource::Legacy,"Synthetic fixture")}];
        db.enrich_discovery_names(&mut targets,&config).unwrap();assert_eq!(targets[0].name,"Sample channel");assert_eq!(targets[0].path,f.0);assert!(!targets[0].enabled);
        let store=crate::ConfigurationStore::open(&f.0).unwrap();let key=[b'4';64];let revision=store.save(&config,&key,None).unwrap();crate::edit_profile_target_settings(&f.0,&key,&f.0,&revision,crate::TargetEdit::Rename{id:id.into(),name:Some("My kart game".into())}).unwrap();config=store.load(&key).unwrap().unwrap().0;targets[0].name="My kart game".into();db.enrich_discovery_names(&mut targets,&config).unwrap();assert_eq!(targets[0].name,"My kart game");
    }
    #[test]
    fn console_catalogs_parse_tables_and_preserve_explicit_user_names(){
        let f=Fixture::new();let mut db=f.db();assert_eq!(db.import_switchbrew_titles("switch",SWITCH).unwrap(),2);
        assert!(db.import_switchbrew_titles("switch-2",b"<html>Not a games table</html>").is_err());
        let user=br#"[{"namespace":"nintendo-title","platform":"switch","external_id":"0100152000022000","title":"My Mario Kart name"}]"#;
        db.import_console_title_json(user,"User fixture",CatalogSource::User).unwrap();db.import_switchbrew_titles("switch",SWITCH).unwrap();
        let identity=GameIdentity{namespace:"nintendo-title".into(),platform:"switch".into(),external_id:"0100152000022000".into()};
        assert_eq!(db.title_for(&identity).unwrap().as_deref(),Some("My Mario Kart name"));
    }
    #[test]
    fn console_catalog_json_separates_platforms_and_rejects_paths_without_mutation(){
        let f=Fixture::new();let mut db=f.db();let rows=br#"[{"namespace":"nintendo-title","platform":"switch-2","external_id":"0400486024DEC000","title":"The Legend of Zelda: Ocarina of Time"},{"namespace":"sony-disc","platform":"psp","external_id":"ULUS10001","title":"PSP fixture"},{"namespace":"nintendo-product","platform":"n64","external_id":"CZLE","title":"Nintendo 64 fixture"}]"#;
        assert_eq!(db.import_console_title_json(rows,"User fixtures",CatalogSource::User).unwrap(),3);
        let before=db.generation().unwrap();
        assert!(db.import_console_title_json(br#"[{"namespace":"nintendo-title","platform":"switch-2","external_id":"0400486024DEC000","title":"Bad","save_path":"C:/saves"}]"#,"Untrusted",CatalogSource::Catalog).is_err());
        assert_eq!(db.generation().unwrap(),before);
    }
    #[test]
    fn console_catalog_names_reach_lichii_title_instances_without_relabeling_whole_store(){
        let f=Fixture::new();let mut db=f.db();db.import_switchbrew_titles("switch",SWITCH).unwrap();
        db.import_switchbrew_titles("switch-2",br#"<table class="wikitable"><tr><td>0400486024DEC000</td><td>The Legend of Zelda: Ocarina of Time</td></tr></table>"#).unwrap();
        let mut targets=[("custom:oot","0400486024DEC000"),("custom:mk8","0100152000022000"),("lichii:user-save-store","user-save-store")].into_iter().map(|(id,title)|crate::LibraryTarget{display_emulator:None,id:id.into(),title_id:title.into(),name:"Unknown title".into(),emulator:"Lichii".into(),kind:"DIR".into(),path:f.0.clone(),enabled:false,review:String::new(),game:None}).collect::<Vec<_>>();
        db.enrich_discovery_names(&mut targets,&crate::SaveborneConfiguration::fresh().unwrap()).unwrap();
        assert_eq!(targets[0].name,"The Legend of Zelda: Ocarina of Time");assert_eq!(targets[0].game.as_ref().unwrap().identity.platform,"switch-2");
        assert_eq!(targets[1].name,"Mario Kart 8 Deluxe");assert_eq!(targets[1].game.as_ref().unwrap().identity.platform,"switch");assert!(targets[2].game.is_none());
        assert!(targets.iter().all(|t|!t.enabled && t.path==f.0));
    }
}
