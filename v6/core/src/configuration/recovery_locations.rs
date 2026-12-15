//! Explicit local bindings derived from an authenticated snapshot, never its
//! originating machine's paths. This changes configuration only, not saves.
use super::*;
use super::target_settings::{comparison_path, validate_source};
use crate::{SnapshotPreview, TargetPreview};

/// Metadata-only registration pins this ancestor without provisioning folders.
/// Central path checks reject redirected/invalid missing prefixes as well.
pub(crate) fn existing_parent(path:&Path)->Result<&Path,TargetSettingsError>{
    crate::discovery_fs::checked_local_path(path).map_err(|_|TargetSettingsError::UnsafePath)?;
    let mut ancestor=path.parent().ok_or(TargetSettingsError::UnsafePath)?;
    loop {
        match checked_metadata(ancestor).map_err(|_|TargetSettingsError::UnsafePath)? {
            Some(metadata) if metadata.is_dir()=>return Ok(ancestor),
            Some(_)=>return Err(TargetSettingsError::UnsafePath),
            None=>ancestor=ancestor.parent().ok_or(TargetSettingsError::UnsafePath)?,
        }
    }
}

impl SaveborneConfiguration {
    pub(crate) fn recomp_recovery_suggestions(
        &self, preview: &SnapshotPreview, roaming: &Path, profile: &Path,
    ) -> BTreeMap<String, PathBuf> {
        const SAVE: &str = "dolphin:retrorewind";
        const NAND: &str = "saveborne-companion:dolphin:retrorewind:nand";
        if !preview.required_groups.iter().any(|g| g.kind=="wiicompiled-stores-v1"
            && g.targets.len()==2 && g.targets.iter().any(|id| id==SAVE) && g.targets.iter().any(|id| id==NAND))
            || [SAVE, NAND].iter().any(|id| self.path_override(id).is_some()
                || !preview.targets.iter().any(|t| t.id==*id && t.kind=="DIR" && t.emulator=="WiiCompiled"
                    && self.recovery_location_supported(preview,t)))
        {
            return BTreeMap::new();
        }
        let Ok(Some((save, nand))) = crate::save_locations::private_recomp_stores(roaming) else {
            return BTreeMap::new();
        };
        if crate::restore_fs::overlaps(&save, profile) || crate::restore_fs::overlaps(&nand, profile) {
            return BTreeMap::new();
        }
        BTreeMap::from([(SAVE.into(),save),(NAND.into(),nand)])
    }

    pub(crate) fn recovery_location_supported(&self, preview: &SnapshotPreview, target: &TargetPreview) -> bool {
        if !self.target_publication_enabled(&target.id)
            || !matches!(target.kind.as_str(), "DIR" | "FILE")
            || preview.required_groups.iter().any(|g| g.targets.contains(&target.id) && g.kind != "wiicompiled-stores-v1")
        { return false; }
        match target.id.split(':').next().unwrap_or_default() {
            "ryujinx" | "yuzu" | "suyu" | "xemu" | "xenia" => false,
            "saveborne-companion" => preview.required_groups.iter().any(|g| g.kind == "wiicompiled-stores-v1" && g.targets.contains(&target.id)),
            _ if target.emulator.eq_ignore_ascii_case("Lichii") || target.id.starts_with("lichii:") => {
                target.emulator == "Lichii" && target.kind == "DIR"
                    && target.id.strip_prefix("lichii:").is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase()))
            }
            _ => true,
        }
    }

    /// `preview` must come from SnapshotSession verification. Every selected group
    /// is all-or-nothing. The caller persists once using its reviewed generation.
    pub(crate) fn register_recovery_locations(
        &mut self, preview: &SnapshotPreview, destinations: &BTreeMap<String, PathBuf>, writers: &BTreeMap<String, PathBuf>,
        profile: &Path, home: &Path,
    ) -> Result<(), TargetSettingsError> {
        if destinations.is_empty() || destinations.len() > 32 || writers.keys().any(|id| !destinations.contains_key(id))
            || preview.required_groups.iter().any(|g| g.targets.iter().any(|id| destinations.contains_key(id))
                && (g.kind != "wiicompiled-stores-v1" || !g.targets.iter().all(|id| destinations.contains_key(id))))
        { return Err(TargetSettingsError::InvalidEdit); }
        // The source policy covers the profile, so unrelated active sessions also
        // retain their frozen settings until play/transfer has finished.
        for record in self.game_sessions_live()?.iter() {
            for id in record.target_ids() { self.ensure_target_idle(id)?; }
        }
        let mut next = Self { value: self.value.clone() };
        let mut selected_paths = Vec::<PathBuf>::new();
        for (id, path) in destinations {
            let target = preview.targets.iter().find(|t| &t.id == id).ok_or(TargetSettingsError::MissingTarget)?;
            if !self.recovery_location_supported(preview, target) { return Err(TargetSettingsError::InvalidEdit); }
            validate_source(path, if target.kind == "DIR" { TargetKind::Dir } else { TargetKind::File }, profile, home)?;
            // Metadata setup creates nothing. Permit not-yet-created emulator
            // directories only beneath an ordinary existing ancestor. The
            // confirmed restore still pins/provisions every missing component
            // and revalidates the entire destination before applying payloads.
            existing_parent(path)?;
            let full = comparison_path(path)?;
            if selected_paths.iter().any(|other| crate::restore_fs::overlaps(other, &full)) {
                return Err(TargetSettingsError::Duplicate);
            }
            for row in self.value["custom_targets"].as_array().unwrap() {
                let other = row["id"].as_str().ok_or(TargetSettingsError::InvalidEdit)?;
                if destinations.contains_key(other) { continue; }
                let effective = self.path_override(other).or_else(|| row["path"].as_str()).ok_or(TargetSettingsError::InvalidEdit)?;
                if comparison_path(Path::new(effective)).is_ok_and(|other| crate::restore_fs::overlaps(&other, &full)) {
                    return Err(TargetSettingsError::Duplicate);
                }
            }
            selected_paths.push(full);
            if !id.starts_with("saveborne-companion:") {
                let rows = next.value["custom_targets"].as_array_mut().unwrap();
                if let Some(row) = rows.iter().find(|row| row["id"] == *id) {
                    if row["kind"] != target.kind || row["emulator"] != target.emulator {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                } else {
                    if rows.len() >= 1024 { return Err(TargetSettingsError::InvalidEdit); }
                    let title_id = id.strip_prefix("lichii:").unwrap_or_default();
                    rows.push(json!({"id":id,"name":target.name,"emulator":target.emulator,"kind":target.kind,
                        "path":path,"title_id":title_id,"enabled":true,"source":"Reviewed cloud backup location"}));
                }
            }
            next.set_path_override(id, Some(path))?;
        }
        // Metadata and a title ID are not authorization for an aggregate Switch
        // store, a different title, an inactive layout, or an ambiguous account.
        for target in preview.targets.iter().filter(|t| destinations.contains_key(&t.id) && t.emulator == "Lichii") {
            let source = crate::BackupSource { id:target.id.clone(), name:target.name.clone(), emulator:target.emulator.clone(),
                kind:target.kind.clone(), path:destinations[&target.id].clone(), enabled:true, rating_companion:None, paired_store:None };
            if !crate::lichii_save::automatic_source(&next, &source) { return Err(TargetSettingsError::UnsafePath); }
        }
        for (id, program) in writers {
            crate::discovery_fs::checked_local_path(program).map_err(|_|TargetSettingsError::UnsafePath)?;
            let metadata=checked_metadata(program).map_err(|_|TargetSettingsError::UnsafePath)?.ok_or(TargetSettingsError::UnsafePath)?;
            if !metadata.is_file(){return Err(TargetSettingsError::UnsafePath);}
            let full_program=comparison_path(program)?;
            if selected_paths.iter().any(|destination|crate::restore_fs::overlaps(destination,&full_program)) {
                return Err(TargetSettingsError::UnsafePath);
            }
            #[cfg(windows)]
            if !program.extension().is_some_and(|s|s.eq_ignore_ascii_case("exe")){return Err(TargetSettingsError::InvalidEdit);}
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {return Err(TargetSettingsError::InvalidEdit);}
            }
            let executable=program.to_str().ok_or(TargetSettingsError::UnsafePath)?;
            let mut ids=vec![id.clone()];
            for group in &preview.required_groups {if group.targets.contains(id){ids=group.targets.clone();}}
            for id in ids {
                let mut bindings=next.process_bindings()?.remove(&id).unwrap_or_default();
                if !bindings.iter().any(|existing|crate::discovery_fs::path_key(Path::new(existing))==crate::discovery_fs::path_key(program)) {
                    bindings.push(executable.to_owned());
                }
                next.set_process_binding(&id,bindings)?;
            }
        }
        self.value = next.value;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let n=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let root=std::env::temp_dir().join(format!("saveborne-location-{}-{n}",std::process::id()));
            for name in ["Profile","Home","Saves"] {fs::create_dir_all(root.join(name)).unwrap();}
            Self(root)
        }
        fn register(&self, config:&mut SaveborneConfiguration, preview:&SnapshotPreview, paths:BTreeMap<String,PathBuf>)->Result<(),TargetSettingsError>{
            config.register_recovery_locations(preview,&paths,&BTreeMap::new(),&self.0.join("Profile"),&self.0.join("Home"))
        }
    }
    impl Drop for Fixture {fn drop(&mut self){fs::remove_dir_all(&self.0).unwrap();}}
    fn preview(targets: &[(&str,&str,&str)]) -> SnapshotPreview {
        SnapshotPreview{format_schema:1, required_groups:vec![], info:crate::SnapshotInfo::default(),device:"Other device".into(),created_at:"2026-12-07T00:00:00Z".into(),app_version:"fixture".into(),
            targets:targets.iter().map(|(id,emulator,kind)|TargetPreview{id:(*id).into(),name:"Remote game name".into(),emulator:(*emulator).into(),kind:(*kind).into(),archive:"fixture.tar".into(),archive_sha256:String::new(),content_signature:String::new(),source_modified_unix:None,payload:None}).collect()}
    }
    fn paths(id:&str,path:PathBuf)->BTreeMap<String,PathBuf>{BTreeMap::from([(id.into(),path)])}
    #[test]
    fn recovery_locations_keep_identity_keys_and_existing_metadata_without_creating_saves(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let key=config.backup_key().unwrap();
        let p=preview(&[("custom:original-machine:game","Source port","FILE")]);let destination=f.0.join("Saves/new-slot.sav");
        f.register(&mut config,&p,paths(&p.targets[0].id,destination.clone())).unwrap();
        assert!(!destination.exists());assert_eq!(config.backup_key().unwrap(),key);assert_eq!(config.value["custom_targets"][0]["id"],p.targets[0].id);
        assert_eq!(config.path_override(&p.targets[0].id),destination.to_str());
        config.value["custom_targets"][0]["enabled"]=json!(false);config.set_enabled(&p.targets[0].id,true).unwrap();
        config.value["custom_targets"][0]["extension"]=json!("keep");config.value["custom_targets"][0]["name"]=json!("My name");
        let other=f.0.join("Saves/second-slot.sav");f.register(&mut config,&p,paths(&p.targets[0].id,other.clone())).unwrap();
        assert_eq!(config.value["custom_targets"][0]["enabled"],false);assert_eq!(config.value["custom_targets"][0]["extension"],"keep");assert_eq!(config.value["custom_targets"][0]["name"],"My name");
        assert!(!other.exists());assert_eq!(config.backup_key().unwrap(),key);
    }
    #[test]
    fn recovery_locations_refuse_unsafe_duplicate_disabled_and_opt_in_stores_atomically(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let p=preview(&[("custom:remote","Port","DIR")]);
        config.value["custom_targets"]=json!([{"id":"custom:local","name":"Local","emulator":"Port","kind":"DIR","path":f.0.join("old"),"enabled":true}]);
        config.set_path_override("custom:local",Some(&f.0.join("Saves/used"))).unwrap();let before=config.value.clone();
        for path in [f.0.join("Profile/nested"),f.0.join("Home"),f.0.join("Saves/used"),f.0.join("Saves/used/inside"),f.0.join("Saves/../escape")] {
            assert!(f.register(&mut config,&p,paths("custom:remote",path)).is_err());assert_eq!(config.value,before);
        }
        for id in ["ryujinx:user-save-store","yuzu:user-save-store","lichii:user-save-store","xemu:hdd","xenia:content","quiver:game"] {
            let p=preview(&[(id,if id.starts_with("lichii:"){"Lichii"}else{"Port"},"DIR")]);
            assert!(f.register(&mut config,&p,paths(id,f.0.join("Saves/new"))).is_err());assert_eq!(config.value,before);
        }
        config.set_enabled("custom:remote",false).unwrap();let before=config.value.clone();
        assert!(f.register(&mut config,&p,paths("custom:remote",f.0.join("Saves/new"))).is_err());assert_eq!(config.value,before);
    }
    #[test]
    fn recovery_locations_propose_only_one_private_local_recomp_pair() {
        let f=Fixture::new();
        let mut config=SaveborneConfiguration::fresh().unwrap();
        let ids=["dolphin:retrorewind","saveborne-companion:dolphin:retrorewind:nand"];
        let mut p=preview(&[(ids[0],"WiiCompiled","DIR"),(ids[1],"WiiCompiled","DIR")]);
        let root=f.0.join("Roaming/CT-MKWII");
        let save=root.join("RetroRewind/riivolution/save");
        let nand=root.join("Recomp/UserData/NAND");
        fs::create_dir_all(save.parent().unwrap()).unwrap();
        fs::create_dir_all(nand.parent().unwrap()).unwrap();
        fs::write(root.join("config.json"),br#"{"EnableRecomp":true}"#).unwrap();
        fs::write(root.join("Recomp/portable.txt"),b"").unwrap();
        let suggest=|c:&SaveborneConfiguration,p:&SnapshotPreview|
            c.recomp_recovery_suggestions(p,&f.0.join("Roaming"),&f.0.join("Profile"));
        assert!(suggest(&config,&p).is_empty());
        p.required_groups.push(crate::SnapshotGroup{kind:"wiicompiled-stores-v1".into(),targets:ids.iter().map(|s|s.to_string()).collect()});
        let before=config.value.clone();
        let pair=suggest(&config,&p);
        assert_eq!(pair[ids[0]],save);
        assert_eq!(pair[ids[1]],nand);
        assert_eq!(config.value,before);
        assert!(!save.exists() && !nand.exists());
        for option in ["RecompUseDolphinData","RecompCopyDolphinNand"] {
            fs::write(root.join("config.json"),format!(r#"{{"EnableRecomp":true,"{option}":true}}"#)).unwrap();
            assert!(suggest(&config,&p).is_empty());
        }
        fs::write(root.join("config.json"),br#"{"EnableRecomp":true}"#).unwrap();
        let toml=root.join("Recomp/UserData/Config.toml");
        fs::write(&toml,b"[paths]\nnand_root = 'OtherNand'").unwrap();
        assert!(suggest(&config,&p).is_empty());
        fs::write(&toml,b"").unwrap();
        assert_eq!(suggest(&config,&p),pair);
        f.register(&mut config,&p,pair).unwrap();
        assert!(suggest(&config,&p).is_empty());
        assert!(!save.exists() && !nand.exists());
        fs::create_dir_all(root.join("RetroRewind6/riivolution")).unwrap();
        assert!(suggest(&SaveborneConfiguration::fresh().unwrap(),&p).is_empty());
    }
    #[test]
    fn recovery_locations_wii_require_one_active_nand_or_reviewed_destination() {
        let f = Fixture::new();
        let mut config = SaveborneConfiguration::fresh().unwrap();
        let id = "dolphin-wii:00010000524D4350";
        let p = preview(&[(id,"Dolphin Wii","DIR")]);
        let lookup = |config: &SaveborneConfiguration| {
            let scan = serde_json::from_value(json!({"locations":{"documents":f.0.join("Documents"),
                "roaming":f.0.join("Roaming"),"local":f.0.join("Local")}})).unwrap();
            crate::batch_discovery::recovery_sources(scan,config,&p.targets).unwrap()
                .pop().unwrap().map(|source| source.path)
        };
        let user = f.0.join("Roaming/Dolphin Emulator");
        let data = "title/00010000/524d4350/data";
        assert_eq!(lookup(&config), None);
        fs::create_dir_all(user.join("Wii")).unwrap();
        assert_eq!(lookup(&config), Some(user.join("Wii").join(data)));
        fs::create_dir_all(user.join("Config")).unwrap();
        fs::write(user.join("Config/Dolphin.ini"), b"[General]\nNANDRootPath=../../Active\n").unwrap();
        assert_eq!(lookup(&config), None);
        let active = f.0.join("Active");
        fs::create_dir_all(&active).unwrap();
        assert_eq!(lookup(&config), Some(active.join(data)));
        assert!(!active.join(data).exists());
        let stale = user.join("Wii").join(data);
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("rksys.dat"), b"inactive").unwrap();
        assert_eq!(lookup(&config), None);
        fs::create_dir_all(f.0.join("Documents/Dolphin Emulator/Wii")).unwrap();
        assert_eq!(lookup(&config), None);
        f.register(&mut config,&p,paths(id,active.join(data))).unwrap();
        assert_eq!(lookup(&config), Some(active.join(data)));
        assert!(!active.join(data).exists());
        assert_eq!(fs::read(stale.join("rksys.dat")).unwrap(), b"inactive");
    }
    #[test]
    fn recovery_locations_register_complete_wiicompiled_pair_and_resolve_local_runtime(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let ids=["dolphin:retrorewind","saveborne-companion:dolphin:retrorewind:nand"];
        let mut p=preview(&[(ids[0],"WiiCompiled","DIR"),(ids[1],"WiiCompiled","DIR")]);p.required_groups.push(crate::SnapshotGroup{kind:"wiicompiled-stores-v1".into(),targets:ids.iter().map(|id|(*id).into()).collect()});
        let before=config.value.clone();assert!(f.register(&mut config,&p,paths(ids[0],f.0.join("Saves/save"))).is_err());assert_eq!(config.value,before);
        let overlapping=BTreeMap::from([(ids[0].into(),f.0.join("Saves")),(ids[1].into(),f.0.join("Saves/NAND"))]);assert!(f.register(&mut config,&p,overlapping).is_err());assert_eq!(config.value,before);
        let save=f.0.join("Saves/save");let nand=f.0.join("Saves/NAND");
        f.register(&mut config,&p,BTreeMap::from([(ids[0].into(),save.clone()),(ids[1].into(),nand.clone())])).unwrap();
        assert!(!save.exists() && !nand.exists());assert_eq!(config.value["custom_targets"].as_array().unwrap().len(),1);
        let scan=serde_json::from_value(json!({"locations":{"documents":f.0.join("Documents"),"roaming":f.0.join("Roaming"),"local":f.0.join("Local")}})).unwrap();
        let sources=crate::batch_discovery::recovery_sources(scan,&config,&p.targets).unwrap();
        assert_eq!(sources[0].as_ref().unwrap().path,save);assert_eq!(sources[0].as_ref().unwrap().emulator,"WiiCompiled");assert_eq!(sources[1].as_ref().unwrap().path,nand);
    }
    #[test]
    fn recovery_locations_lichii_requires_exact_title_and_conservative_account_layout(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let id="lichii:0100152000022000";let p=preview(&[(id,"Lichii","DIR")]);
        let root=f.0.join("Saves/nand/user/save");let title=root.join("account").join("1".repeat(32)).join("0100152000022000/0");
        let wrong=root.join("account").join("1".repeat(32)).join("0400486024DEC000/0");fs::create_dir_all(&title).unwrap();fs::create_dir_all(&wrong).unwrap();
        let before=config.value.clone();for path in [&root,&wrong]{assert!(f.register(&mut config,&p,paths(id,path.clone())).is_err());assert_eq!(config.value,before);}
        f.register(&mut config,&p,paths(id,title.clone())).unwrap();assert_eq!(config.value["custom_targets"][0]["title_id"],"0100152000022000");
        assert!(fs::read_dir(&title).unwrap().next().is_none());
        let device=root.join("device/0100152000022000/0");fs::create_dir_all(&device).unwrap();let before=config.value.clone();
        assert!(f.register(&mut config,&p,paths(id,title)).is_err());assert_eq!(config.value,before);
    }
    #[test]
    fn recovery_locations_hold_changes_during_an_unrelated_live_session(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let executable=f.0.join("Fixture.exe");fs::write(&executable,b"never executed").unwrap();
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700)).unwrap();}
        let binding=config.register_launch_binding(crate::LaunchBindingSpec{name:"Other game".into(),executable:executable.to_str().unwrap().into(),arguments:vec![],working_directory:f.0.to_str().unwrap().into(),targets:vec!["mgba:other.sav".into()],destination:None,offline_policy:crate::OfflinePlayPolicy::AllowPlayAndQueue,tracking:crate::LaunchTracking::OwnedProcessTree,enabled:true}).unwrap();
        config.prepare_launch_session(binding.id()).unwrap();let before=config.value.clone();let p=preview(&[("custom:remote","Port","FILE")]);
        assert_eq!(f.register(&mut config,&p,paths("custom:remote",f.0.join("Saves/new.sav"))),Err(TargetSettingsError::Configuration(ConfigurationError::Busy)));assert_eq!(config.value,before);
    }
    #[test]
    fn recovery_locations_writers_preserve_existing_guards_and_cover_both_stores(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let ids=["dolphin:retrorewind","saveborne-companion:dolphin:retrorewind:nand"];
        let mut p=preview(&[(ids[0],"WiiCompiled","DIR"),(ids[1],"WiiCompiled","DIR")]);p.required_groups.push(crate::SnapshotGroup{kind:"wiicompiled-stores-v1".into(),targets:ids.iter().map(|id|(*id).into()).collect()});
        let executable=f.0.join("Port.exe");fs::write(&executable,b"synthetic metadata, never run").unwrap();
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700)).unwrap();}
        config.set_process_binding(ids[0],vec!["KeepExisting.exe".into()]).unwrap();let key=config.backup_key().unwrap();
        let destinations=BTreeMap::from([(ids[0].into(),f.0.join("Saves/save")),(ids[1].into(),f.0.join("Saves/NAND"))]);
        for _ in 0..2 {config.register_recovery_locations(&p,&destinations,&paths(ids[0],executable.clone()),&f.0.join("Profile"),&f.0.join("Home")).unwrap();}
        let bindings=config.process_bindings().unwrap();assert_eq!(bindings[ids[0]],vec!["KeepExisting.exe",executable.to_str().unwrap()]);assert_eq!(bindings[ids[1]],vec![executable.to_str().unwrap()]);
        assert_eq!(config.backup_key().unwrap(),key);assert!(!f.0.join("Saves/save").exists() && !f.0.join("Saves/NAND").exists());
    }
    #[test]
    fn recovery_locations_bad_writers_commit_neither_paths_nor_process_policy(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let p=preview(&[("custom:port","Port","FILE")]);let before=config.value.clone();let destinations=paths("custom:port",f.0.join("Saves/new.sav"));
        let invalid=f.0.join("NotExecutable.txt");fs::write(&invalid,b"fixture").unwrap();
        for writers in [paths("not-selected",invalid.clone()),paths("custom:port",invalid),paths("custom:port",f.0.join("missing.exe")),paths("custom:port",f.0.join("Saves"))] {
            assert!(config.register_recovery_locations(&p,&destinations,&writers,&f.0.join("Profile"),&f.0.join("Home")).is_err());assert_eq!(config.value,before);assert!(!f.0.join("Saves/new.sav").exists());
        }
        let program=f.0.join("Saves/Port.exe");fs::write(&program,b"never run").unwrap();
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;fs::set_permissions(&program,fs::Permissions::from_mode(0o700)).unwrap();}
        let p=preview(&[("custom:port","Port","DIR")]);
        assert!(config.register_recovery_locations(&p,&paths("custom:port",f.0.join("Saves")),&paths("custom:port",program),&f.0.join("Profile"),&f.0.join("Home")).is_err());assert_eq!(config.value,before);
    }
    #[test]
    fn recovery_locations_missing_parents_are_metadata_only_and_retain_identity(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let key=config.backup_key().unwrap();
        for (id,kind,leaf) in [("custom:future-file","FILE","Port/User/Saves/slot.sav"),("custom:future-dir","DIR","OtherPort/User/Store")]{
            let destination=f.0.join("Future").join(leaf);let p=preview(&[(id,"Source port",kind)]);
            f.register(&mut config,&p,paths(id,destination.clone())).unwrap();
            assert_eq!(config.path_override(id),destination.to_str());assert!(!f.0.join("Future").exists());
            assert_eq!(config.value["custom_targets"].as_array().unwrap().iter().filter(|row|row["id"]==id).count(),1);
        }
        assert_eq!(config.backup_key().unwrap(),key);assert!(!f.0.join("Future").exists());
    }
    #[test]
    fn recovery_locations_future_parents_cannot_cross_files_redirects_or_profile(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let p=preview(&[("custom:future","Port","FILE")]);let before=config.value.clone();
        fs::write(f.0.join("Saves/not-directory"),b"keep").unwrap();
        for destination in [f.0.join("Saves/not-directory/new/slot.sav"),f.0.join("Profile/new/user/slot.sav")]{assert!(f.register(&mut config,&p,paths("custom:future",destination)).is_err());assert_eq!(config.value,before);}
        let alias=f.0.join("redirect");
        #[cfg(unix)]std::os::unix::fs::symlink(f.0.join("Saves"),&alias).unwrap();
        #[cfg(windows)]{let target=f.0.join("Saves").to_string_lossy().replace('/',"\\");let alias=alias.to_string_lossy().replace('/',"\\");assert!(std::process::Command::new("cmd.exe").args(["/d","/c","mklink","/J",&alias,&target]).output().unwrap().status.success());}
        assert!(f.register(&mut config,&p,paths("custom:future",alias.join("new/slot.sav"))).is_err());assert_eq!(config.value,before);assert_eq!(fs::read(f.0.join("Saves/not-directory")).unwrap(),b"keep");
        #[cfg(windows)]fs::remove_dir(alias).unwrap();
    }
    #[test]
    fn recovery_locations_future_metadata_is_not_a_first_save(){
        use crate::SessionCaptureSources;
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();
        let scan=serde_json::from_value(json!({"locations":{"documents":f.0.join("Documents"),"roaming":f.0.join("Roaming"),"local":f.0.join("Local")}})).unwrap();
        let mut resolver=crate::WindowsSessionCaptureSources::new(scan);
        let cancel=std::sync::atomic::AtomicBool::new(false);
        for (id,kind,leaf) in [("custom:future-file","FILE","Port/User/slot.sav"),("custom:future-dir","DIR","OtherPort/User/Store")]{
            let destination=f.0.join("Future").join(leaf);let p=preview(&[(id,"Source port",kind)]);
            f.register(&mut config,&p,paths(id,destination.clone())).unwrap();
            assert!(!resolver.first_save_exists(&config,id,&cancel).unwrap());
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            if kind=="FILE"{fs::write(&destination,b"first save").unwrap();}else{fs::create_dir(&destination).unwrap();}
            assert!(resolver.first_save_exists(&config,id,&cancel).unwrap());
            if kind=="FILE"{fs::remove_file(&destination).unwrap();fs::create_dir(&destination).unwrap();}else{fs::remove_dir(&destination).unwrap();fs::write(&destination,b"wrong type").unwrap();}
            assert!(resolver.first_save_exists(&config,id,&cancel).is_err());
        }
    }
    #[test]
    fn recovery_locations_future_pairs_keep_overlap_and_atomic_group_rules(){
        let f=Fixture::new();let mut config=SaveborneConfiguration::fresh().unwrap();let ids=["dolphin:retrorewind","saveborne-companion:dolphin:retrorewind:nand"];
        let mut p=preview(&[(ids[0],"WiiCompiled","DIR"),(ids[1],"WiiCompiled","DIR")]);p.required_groups.push(crate::SnapshotGroup{kind:"wiicompiled-stores-v1".into(),targets:ids.iter().map(|id|(*id).into()).collect()});
        let root=f.0.join("Future");let before=config.value.clone();
        assert!(f.register(&mut config,&p,paths(ids[0],root.join("Port/save"))).is_err());assert_eq!(config.value,before);
        assert!(f.register(&mut config,&p,BTreeMap::from([(ids[0].into(),root.join("Port")),(ids[1].into(),root.join("Port/NAND"))])).is_err());assert_eq!(config.value,before);
        f.register(&mut config,&p,BTreeMap::from([(ids[0].into(),root.join("Riivolution/save")),(ids[1].into(),root.join("Recomp/User/NAND"))])).unwrap();assert!(!root.exists());
    }
}
