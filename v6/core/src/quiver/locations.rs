//! Independently interpreted local Quiver save declarations. No Quiver code,
//! cloud account, executable, backup archive or save payload is opened here.
use super::library::{directory, get, json, text};
use crate::discovery_fs::{ScanBudget, checked_local_path, checked_metadata, children, path_key};
use crate::{AdapterConfig, CatalogGame, CatalogSource, GameIdentity, LibraryTarget};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const MAX_PLACES: usize = 16;

pub(super) fn private_part(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(),
        ".ssh"|".gnupg"|".aws"|".azure"|".kube"|".git"|".docker"|
        "startup"|"autostart"|"powershell"|"windowspowershell"|"keychains"|
        "saveborne"|"marvinsavesync"|"com.quiverlauncher.app"|"credentials"|"oauth"|"authorized_keys"|"id_rsa"|"id_ed25519"|"windows"|"program files"|"program files (x86)"|
        "google"|"chromium"|"mozilla"|"microsoft"|"packages"|"programs"|
        "bitwarden"|"1password"|"keepass"|"keepassxc"|"keyrings"|"discord"|
        "signal"|"telegram desktop"|"slack"|"rclone"|"temp"|
        "code-builds"|"code-mods"|"builds"|"build-kits"|"toolchains"|"sdk"|"runtime")
}

pub(super) fn safe_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    let extension = path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    !name.contains("cache") && !name.contains(".so.") && !name.starts_with('.') && !matches!(name.as_str(),"portable.txt"|"ready.json"|"code-mods-active.json") && !matches!(extension.as_str(),
        "exe"|"dll"|"so"|"dylib"|"appimage"|"msi"|"bat"|"cmd"|"ps1"|"sh"|
        "py"|"pyw"|"vbs"|"js"|"lnk"|"url"|"reg"|"desktop"|"service"|"scr"|"com"|
        "pem"|"key"|"pfx"|"p12"|"kdbx"|"zip"|"7z"|"rar"|"iso"|"rvz"|"gcm"|
        "wbfs"|"wad"|"nsp"|"xci"|"nup"|"z64"|"n64"|"v64"|"nds"|"3ds"|"rpx"|
        "otr"|"o2r"|"pak"|"pdb"|"log"|"tmp"|"dmp"|"spv"|"dxil"|"cpp"|"h")
}

fn recorded_save_file(path: &Path) -> bool {
    let name=path.file_stem().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
    let extension=path.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(extension.as_str(),"sav"|"srm"|"gci"|"eep"|"fla"|"sra"|"mcd"|"mcr"|"mpk"|"dat"|"bin"|"rtc"|"nv"|"state")
        || matches!(extension.as_str(),"json"|"yaml"|"yml"|"txt"|"xml"|"db"|"sqlite"|"sqlite3") && ["save","progress","profile"].iter().any(|v|name.contains(v))
}

pub(super) fn safe_store(path: &Path) -> bool {
    if checked_local_path(path).is_err() { return false; }
    let mut examined=0usize;
    let mut pending = vec![(path.to_path_buf(), 0)];
    let mut bytes = 0u64;
    while let Some((entry, depth)) = pending.pop() {
        if depth > 16 { return false; }
        let Ok(Some(metadata)) = checked_metadata(&entry) else { return false; };
        if metadata.is_file() {
            if !safe_file(&entry) { return false; }
            let Some(total) = bytes.checked_add(metadata.len()) else { return false; };
            bytes = total;
            if bytes > 256 * 1024 * 1024 { return false; }
        } else if metadata.is_dir() {
            let Ok(entries) = std::fs::read_dir(&entry) else { return false; };
            for child in entries {
                examined+=1;if examined>4096 {return false;}
                let Ok(child)=child else {return false;};let child=child.path();
                let part = child.file_name().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
                if private_part(&part) || part.contains("cache") || matches!(part.as_str(),"mods"|"assets"|"sdk"|"runtime"|"build"|"logs"|"screenshots") { return false; }
                pending.push((child, depth + 1));
            }
        } else { return false; }
    }
    true
}

fn base<'a>(root: &str, install: &'a Path, config: &'a AdapterConfig) -> Option<&'a Path> {
    if root == "app" { return Some(install); }
    let key = match root {
        "data" => "quiver-data", "config" => "quiver-config", "localData" => "quiver-local-data",
        "documents" => "quiver-documents", "home" => "quiver-home", _ => return None,
    };
    config.roots.get(key)?.first().map(PathBuf::as_path)
}

fn template_path(template: &str, install: &Path, config: &AdapterConfig, chosen: bool) -> Option<(PathBuf, Option<String>)> {
    if let Some(raw) = template.strip_prefix("abs:") {
        let path = PathBuf::from(raw);
        if !chosen || checked_local_path(&path).is_err() { return None; }
        let relative=["app","data","config","localData","documents","home"].iter().filter_map(|r|base(r,install,config)).filter_map(|root|path.strip_prefix(root).ok().map(|rel|(root.components().count(),rel))).max_by_key(|(depth,_)|*depth).map(|(_,rel)|rel).unwrap_or(&path);
        let parts = relative.components().filter_map(|p|if let std::path::Component::Normal(v)=p {v.to_str()} else {None}).collect::<Vec<_>>();
        if parts.is_empty() || parts.iter().any(|v|private_part(v)) { return None; }
        if path_key(&path)==path_key(install) || ["data","config","localData","documents","home"].iter().filter_map(|r|base(r,install,config)).any(|p|path_key(p)==path_key(&path)) {return None;}
        return Some((path, None));
    }
    let (root, relative) = template.split_once('/')?;
    if relative.is_empty() || relative.len()>512 { return None; }
    let parts=relative.split('/').collect::<Vec<_>>();
    if parts.len()>32 {return None;}
    let mut path=base(root,install,config)?.to_path_buf();
    let mut pattern=None;
    for (index, part) in parts.iter().enumerate() {
        if private_part(part) || part.starts_with(' ') || part.as_bytes().windows(2).any(|p|p[0]==b'~' && p[1].is_ascii_digit()) {return None;}
        if part.contains('*') {
            if index+1!=parts.len() || *part=="*" || part.matches('*').count()!=1 || !crate::payload::windows_component(&part.replace('*',"x")) {return None;}
            pattern=Some((*part).into());
        } else {
            if !crate::payload::windows_component(part) {return None;}
            path.push(part);
        }
    }
    if root=="home" && matches!(parts[0].to_ascii_lowercase().as_str(),"appdata"|".config"|".local"|".cache"|"library") {return None;}
    if parts.len()==1 && matches!(parts[0].to_ascii_lowercase().as_str(),"desktop"|"documents"|"downloads"|"pictures"|"music"|"videos"|"onedrive"|"my games"|"saved games") {return None;}
    checked_local_path(&path).ok()?;
    Some((path,pattern))
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    let rows=value?.as_array()?;
    if rows.len()>MAX_PLACES {return Some(Vec::new());}
    Some(rows.iter().filter_map(|v|v.as_str()).filter(|v|v.len()<=1024).map(str::to_owned).collect())
}

fn store_name(id: &str) -> String {
    let plain=id.chars().map(|c|if c.is_ascii_alphanumeric() || c=='-' || c=='_' {c}else{'_'}).take(60).collect::<String>();
    if plain==id && !plain.is_empty() {return plain;}
    let hash=format!("{:x}",Sha256::digest(id.as_bytes()));format!("{plain}-{}",&hash[..8])
}

pub(super) fn identity(entry: Option<&Value>, folder: &str, name: &str) -> Option<CatalogGame> {
    let entry=entry?;
    let consoles=get(entry,"consoles")?.as_array()?;
    if consoles.len()!=1 {return None;}
    let console=consoles[0].as_str()?;
    let platform=match console {"gcn"|"gc"=>"gamecube","wiiu"=>"wii-u",other=>other};
    let game=GameIdentity{namespace:"quiver-game".into(),platform:platform.into(),external_id:text(entry,"gameId").unwrap_or(folder).into()};
    game.id().ok()?;
    Some(CatalogGame{identity:game,title:name.into(),source:CatalogSource::Adapter,provenance:"Local Quiver catalog".into()})
}

/// None means no declared places; legacy local save/saves discovery may proceed.
/// Some(empty) is an explicit declaration with no safe existing source here.
pub(super) fn targets(root: &Path, app_id: &str, folder: &str, name: &str, install: &Path, entry: Option<&Value>, config: &AdapterConfig) -> Option<Vec<LibraryTarget>> {
    if !directory(install) {return Some(Vec::new());}
    let id=super::library::target_id(folder);
    if let Some(path)=config.overrides.get(&id) {
        if ["app","data","config","localData","documents","home"].iter().filter_map(|r|base(r,install,config)).any(|p|path_key(p)==path_key(path)) || !safe_store(path) {return Some(Vec::new());}
        let metadata=checked_metadata(path).ok().flatten()?;
        return Some(vec![LibraryTarget{display_emulator:super::library::recomp_label(entry),game:identity(entry,folder,name),id:id.clone(),name:name.into(),emulator:"Quiver".into(),kind:if metadata.is_file(){"FILE"}else{"DIR"}.into(),title_id:folder.into(),path:path.clone(),enabled:config.enabled.get(&id).copied().unwrap_or(false),review:"Override needs review".into()}]);
    }
    let state=match json(&root.join("saves").join(store_name(app_id)).join("state.json")) {Ok(v)=>v,Err(_)=>return Some(Vec::new())};
    if state.as_ref().and_then(|s|get(s,"chosen")).is_some_and(|v|!v.is_null() && v.as_array().is_none_or(|a|a.len()>MAX_PLACES)) {return Some(Vec::new());}
    let chosen=strings(state.as_ref().and_then(|s|get(s,"chosen"))).filter(|v|!v.is_empty());
    let declared=entry.and_then(|e|get(e,"launcher")).and_then(|e|get(e,"saves")).and_then(|e|get(e,"locations"))
        .filter(|value| !value.as_array().is_some_and(|rows| rows.is_empty()));
    let mut catalog=Vec::new();
    if let Some(rows)=declared.and_then(Value::as_array) {
        if rows.len()>64 {return Some(Vec::new());}
        for row in rows {
            if let Some(os)=get(row,"os") {
                let Some(os)=os.as_array() else {continue;};
                if !os.iter().any(|v|v.as_str()==Some(std::env::consts::OS)) {continue;}
            }
            if let (Some(root),Some(path))=(text(row,"root"),text(row,"path")) {catalog.push(format!("{root}/{path}"));}
        }
    }
    let chosen_source=chosen.is_some();
    let found_source=chosen.is_none() && catalog.is_empty();
    let templates=if let Some(chosen)=chosen {chosen} else if !catalog.is_empty(){catalog} else if let Some(found)=strings(state.as_ref().and_then(|s|get(s,"found"))).filter(|v|!v.is_empty()){found} else if declared.is_some(){return Some(Vec::new());} else {return None;};
    if templates.len()>MAX_PLACES {return Some(Vec::new());}
    let mut result=Vec::new();let mut seen=std::collections::HashSet::new();
    for template in templates {
        let Some((path,pattern))=template_path(&template,install,config,chosen_source) else {continue;};
        let paths=if let Some(pattern)=&pattern {
            let mut budget=ScanBudget::limited(4096);
            let Ok(entries)=children(&path,&mut budget) else {continue;};
            let (before,after)=pattern.split_once('*').unwrap();let before=before.to_lowercase();let after=after.to_lowercase();
            entries.into_iter().filter(|p|checked_metadata(p).ok().flatten().is_some_and(|m|m.is_file()) && p.file_name().and_then(|s|s.to_str()).is_some_and(|s|{let s=s.to_lowercase();s.len()>=before.len()+after.len() && s.starts_with(&before) && s.ends_with(&after)})).collect()
        } else {vec![path]};
        for original in paths {
            let row_id=if pattern.is_some(){let key=format!("{template}|{}",original.file_name()?.to_str()?);let hash=format!("{:x}",Sha256::digest(key.as_bytes()));format!("{id}:file:{}",&hash[..16])}else{id.clone()};
            let path=config.overrides.get(&row_id).unwrap_or(&original);
            if !seen.insert(path_key(path)) || !safe_store(path) {continue;}
            let metadata=checked_metadata(path).ok().flatten()?;
            if found_source && metadata.is_file() && !recorded_save_file(path) {continue;}
            let kind=if metadata.is_file(){"FILE"}else if metadata.is_dir(){"DIR"}else{continue;};
            result.push(LibraryTarget{display_emulator:super::library::recomp_label(entry),game:identity(entry,folder,name),id:row_id.clone(),name:if pattern.is_some(){format!("{name} — {}",original.file_name()?.to_str()?)}else{name.into()},emulator:"Quiver".into(),kind:kind.into(),title_id:folder.into(),path:path.clone(),enabled:config.enabled.get(&row_id).copied().unwrap_or(false),review:if config.overrides.contains_key(&row_id){"Override needs review"}else{"Quiver save metadata; review before enabling"}.into()});
        }
    }
    if found_source && result.is_empty() && declared.is_none() {None} else {Some(result)}
}
