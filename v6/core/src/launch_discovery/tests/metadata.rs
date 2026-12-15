use super::*;
const CEMU: &str = "000500001F600B00";
fn cemu_repair_binding(f:&mut Fixture,old:&Path,target:&str)->crate::LaunchBinding{
    f.config.set_enabled(target,true).unwrap();
    f.config.register_launch_binding(crate::LaunchBindingSpec{name:"Preserved game name".into(),executable:f.exe.to_string_lossy().into(),arguments:vec!["--extra-mode".into(),"value with spaces".into(),"-f".into(),"-g".into(),old.to_string_lossy().into()],working_directory:f.exe.parent().unwrap().to_string_lossy().into(),targets:vec![target.into()],destination:None,offline_policy:crate::OfflinePlayPolicy::AllowPlayAndQueue,tracking:crate::LaunchTracking::OwnedProcessTree,enabled:true}).unwrap()
}
fn cemu_repair_snapshot(config:&SaveborneConfiguration,id:&str)->serde_json::Value{serde_json::to_value(config.launch_binding(id).unwrap().unwrap().0).unwrap()}
#[test]
fn cemu_missing_game_repairs_only_the_boot_argument_and_preserves_registration(){
    let mut f=Fixture::new();cemu_roots(&f,"");let game=rpx(&f,CEMU,"moved-game.rpx");let original=fs::read(&game).unwrap();let target=format!("cemu:{CEMU}");let old=f.roms.join("removed-game.wua");let binding=cemu_repair_binding(&mut f,&old,&target);let key=f.config.backup_key_context().unwrap();let mut before=cemu_repair_snapshot(&f.config,binding.id());
    assert!(repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)).unwrap());
    let after_binding=f.config.launch_binding(binding.id()).unwrap().unwrap();assert_eq!(path_key(Path::new(&after_binding.command().1[4])),path_key(&game));assert_eq!(&after_binding.command().1[..4],&binding.command().1[..4]);let mut after=cemu_repair_snapshot(&f.config,binding.id());before.as_object_mut().unwrap().remove("arguments");after.as_object_mut().unwrap().remove("arguments");assert_eq!(after,before);assert_eq!(f.config.backup_key_context().unwrap(),key);assert_eq!(f.config.enabled(&target),Some(true));assert_eq!(f.config.game_sessions_live().unwrap().iter().count(),0);assert_eq!(fs::read(game).unwrap(),original);assert!(!old.exists());
}
#[test]
fn cemu_missing_game_existing_explicit_file_is_never_replaced(){
    let mut f=Fixture::new();cemu_roots(&f,"");let old=f.game("chosen.wua");rpx(&f,CEMU,"other-game.rpx");let binding=cemu_repair_binding(&mut f,&old,&format!("cemu:{CEMU}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(!repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)).unwrap());assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
#[test]
fn cemu_missing_game_foreign_title_cannot_replace_the_registered_game(){
    let mut f=Fixture::new();cemu_roots(&f,"");rpx(&f,"000500001F600A00","foreign-region.rpx");let old=f.roms.join("removed.wua");let binding=cemu_repair_binding(&mut f,&old,&format!("cemu:{CEMU}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(matches!(repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)),Err(crate::LaunchExecutionError::GameFileUnavailable)));assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
#[test]
fn cemu_missing_game_multiple_versions_require_choice_without_editing(){
    let mut f=Fixture::new();cemu_roots(&f,"");let first=rpx(&f,CEMU,"first.rpx");fs::write(first.parent().unwrap().join("second.rpx"),b"Synthetic second version").unwrap();let old=f.roms.join("removed.wua");let binding=cemu_repair_binding(&mut f,&old,&format!("cemu:{CEMU}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(matches!(repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)),Err(crate::LaunchExecutionError::GameFileUnavailable)));assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
#[test]
fn cemu_missing_game_active_session_keeps_its_original_binding(){
    let mut f=Fixture::new();cemu_roots(&f,"");rpx(&f,CEMU,"moved-game.rpx");let old=f.roms.join("removed.wua");let binding=cemu_repair_binding(&mut f,&old,&format!("cemu:{CEMU}"));f.config.prepare_launch_session(binding.id()).unwrap();let before=cemu_repair_snapshot(&f.config,binding.id());assert!(matches!(repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)),Err(crate::LaunchExecutionError::Configuration(crate::ConfigurationError::Busy))));assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);assert_eq!(f.config.game_sessions_live().unwrap().iter().count(),1);
}
#[test]
fn cemu_missing_game_cancelled_lookup_does_not_change_settings(){
    let mut f=Fixture::new();let old=f.roms.join("removed.wua");let binding=cemu_repair_binding(&mut f,&old,&format!("cemu:{CEMU}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(matches!(repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(true)),Err(crate::LaunchExecutionError::Cancelled)));assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
#[test]
fn cemu_missing_game_other_adapters_are_not_rewritten(){
    let mut f=Fixture::new();let old=f.roms.join("removed.nup");let binding=cemu_repair_binding(&mut f,&old,&format!("lichii:{OOT}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(!repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)).unwrap());assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
#[test]
fn cemu_missing_game_relative_launcher_tokens_are_not_treated_as_files(){
    let mut f=Fixture::new();let binding=cemu_repair_binding(&mut f,Path::new("custom-launch-token"),&format!("cemu:{CEMU}"));let before=cemu_repair_snapshot(&f.config,binding.id());assert!(!repair_missing_cemu_game(&mut f.config,binding.id(),&f.scan,&std::sync::atomic::AtomicBool::new(false)).unwrap());assert_eq!(cemu_repair_snapshot(&f.config,binding.id()),before);
}
fn portable_recomp(f: &Fixture) -> (PathBuf, PathBuf, PathBuf) {
    let wizard = f.root.join("roaming/CT-MKWII");
    let install = wizard.join("Recomp/Install");
    let game = install.join("RetroRewind/RetroRewind.exe");
    let save = wizard.join("RetroRewind/riivolution/save");
    fs::create_dir_all(game.parent().unwrap()).unwrap();
    fs::create_dir_all(&save).unwrap();
    fs::write(&game, b"synthetic runtime, never executed").unwrap();
    fs::write(wizard.join("config.json"), br#"{"EnableRecomp":true}"#).unwrap();
    fs::write(wizard.join("Recomp/portable.txt"), b"").unwrap();
    fs::write(install.join("install-state.json"), serde_json::to_vec(&serde_json::json!({"SchemaVersion":1,"RetroRewindInstalled":true,"InstallDir":install})).unwrap()).unwrap();
    (wizard, game, save)
}
#[test]
fn wiicompiled_setup_requires_the_matching_install_and_launch_switch() {
    let f = Fixture::new();
    let (_, game, save) = portable_recomp(&f);
    let setup = game.parent().unwrap().parent().unwrap().join("WiiCompiled-Setup.exe");
    let other = f.root.join("WiiCompiled-Setup.exe");
    for path in [&setup, &other] {
        fs::write(path, b"synthetic setup, never executed").unwrap();
    }
    let propose = |program: &Path| resolve(&f.config, "dolphin:retrorewind", "", "WiiCompiled",
        &save, f.scan.clone(), Some(program.to_owned()), None);
    let result = propose(&setup);
    assert_eq!(result.state, "ready");
    assert_eq!(result.arguments, ["--launch-retro"]);
    assert_eq!(result.working_directory.as_deref(), setup.parent());
    assert_eq!(propose(&other).state, "choose_launch");
    assert_eq!(propose(&game).arguments.len(), 0);
    fs::remove_file(game).unwrap();
    assert_eq!(propose(&setup).state, "choose_launch");
}

#[test]
fn fresh_wiicompiled_install_resolves_the_game_without_a_process_binding() {
    let f = Fixture::new();
    let (_, game, save) = portable_recomp(&f);
    let before = f.config.source_policy_fingerprint().unwrap();
    let result = resolve(&f.config, "dolphin:retrorewind", "", "WiiCompiled", &save, f.scan.clone(), None, None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.executable, Some(game.clone()));
    assert_eq!(result.working_directory.as_deref(), game.parent());
    assert!(result.arguments.is_empty());
    assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
}
#[test]
fn retro_process_watchers_do_not_replace_the_matching_modded_game() {
    let mut f = Fixture::new();
    let (_, game, save) = portable_recomp(&f);
    let target = "dolphin:retrorewind";
    for name in ["WheelWizardWindows.exe", "WheelWizard.exe", "WiiCompiled.exe", "Dolphin.exe", "RetroRewind.exe"] {
        let watcher = f.root.join(name);
        fs::copy(&f.exe, &watcher).unwrap();
        f.config.set_process_binding(target, vec![watcher.to_string_lossy().into_owned()]).unwrap();
        let before = f.config.source_policy_fingerprint().unwrap();
        let propose = |source: &Path, chosen| resolve(&f.config, target, "", "WiiCompiled",
            source, f.scan.clone(), chosen, None);
        let matched = propose(&save, None);
        assert_eq!(matched.executable.as_ref(), Some(&game), "{name}");
        assert_eq!(matched.state, "ready");
        assert_eq!(propose(&f.root.join("unrelated"), None).state, "choose_program");
        assert_eq!(propose(&save, Some(watcher.clone())).executable, Some(watcher));
        assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
    }
}
#[test]
fn recomp_launch_requires_matching_portable_installation_and_preserves_a_choice() {
    let f = Fixture::new();
    let (wizard, game, save) = portable_recomp(&f);
    let propose = |target, save: &Path, program| resolve(&f.config, target, "", "WiiCompiled", save, f.scan.clone(), program, None);
    assert_eq!(propose("custom:another-game", &save, None).state, "choose_program");
    assert_eq!(propose("dolphin:retrorewind", &f.root.join("another-save"), None).state, "choose_program");
    assert_eq!(propose("dolphin:retrorewind", &save, Some(f.exe.clone())).executable, Some(f.exe.clone()));
    let marker = wizard.join("Recomp/portable.txt");
    fs::remove_file(&marker).unwrap();
    assert_eq!(propose("dolphin:retrorewind", &save, None).state, "choose_program");
    fs::write(marker, b"").unwrap();
    let state = wizard.join("Recomp/Install/install-state.json");
    let original = fs::read(&state).unwrap();
    fs::write(&state, serde_json::to_vec(&serde_json::json!({"SchemaVersion":1,"RetroRewindInstalled":true,"InstallDir":f.root.join("old-install")})).unwrap()).unwrap();
    assert_eq!(propose("dolphin:retrorewind", &save, None).state, "choose_program");
    fs::write(state, original).unwrap();
    fs::write(wizard.join("config.json"), br#"{"EnableRecomp":false}"#).unwrap();
    assert_eq!(propose("dolphin:retrorewind", &save, None).state, "choose_program");
    fs::write(wizard.join("config.json"), br#"{"EnableRecomp":true}"#).unwrap();
    fs::remove_file(game).unwrap();
    assert_eq!(propose("dolphin:retrorewind", &save, None).state, "choose_program");
}
fn xml_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
}
fn proposal(f: &Fixture, runtime: &str, id: &str, chosen: Option<PathBuf>) -> LaunchProposal {
    resolve(
        &f.config,
        &format!("{runtime}:{id}"),
        id,
        runtime,
        &f.root.join("save"),
        f.scan.clone(),
        Some(f.exe.clone()),
        chosen,
    )
}
fn cemu_roots(f: &Fixture, extra: &str) {
    fs::write(
        f.exe.parent().unwrap().join("settings.xml"),
        format!(
            "<content><GamePaths><Entry>{}</Entry></GamePaths>{extra}</content>",
            xml_path(&f.roms)
        ),
    )
    .unwrap();
}
fn rpx(f: &Fixture, title: &str, name: &str) -> PathBuf {
    let code = f.roms.join("An ordinary game/code");
    fs::create_dir_all(&code).unwrap();
    fs::write(
        code.join("app.xml"),
        format!("<app><title_id>{title}</title_id></app>"),
    )
    .unwrap();
    let path = code.join(name);
    fs::write(&path, b"Synthetic RPX placeholder, never executed").unwrap();
    path
}
#[test]
fn cemu_untagged_rpx_uses_exact_app_metadata_and_preserves_full_extension() {
    let f = Fixture::new();
    cemu_roots(&f, "");
    let game = rpx(&f, CEMU, "real-game.rpx");
    let before = f.config.source_policy_fingerprint().unwrap();
    let result = proposal(&f, "cemu", CEMU, None);
    assert_eq!(result.state, "ready");
    assert_eq!(&result.arguments[..2], &["-f", "-g"]);
    assert_eq!(path_key(Path::new(&result.arguments[2])),path_key(&game));
    assert_eq!(Path::new(&result.arguments[2]).extension().unwrap(),"rpx");
    assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
}
#[test]
fn cemu_modern_cache_resolves_untagged_archive_without_reading_container() {
    let f = Fixture::new();
    let game = f.game("An ordinary name.wua");
    fs::write(f.exe.parent().unwrap().join("title_list_cache.xml"),format!("<title_list><title titleId=\"{CEMU}\"><path>{}</path></title><title titleId=\"0005000E1F600B00\"><path>{}</path></title></title_list>",xml_path(&game),xml_path(&f.roms.join("update.wua")))).unwrap();
    let result = proposal(&f, "cemu", CEMU, None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.candidates, vec![game]);
}
#[test]
fn cemu_legacy_decimal_cache_and_relative_libraries_are_supported() {
    let f = Fixture::new();
    let game = f.game("Archive without an ID.wua");
    let decimal = u64::from_str_radix(CEMU, 16).unwrap();
    fs::write(f.exe.parent().unwrap().join("settings.xml"),format!("<content><GamePaths><Entry>../games</Entry></GamePaths><GameCache><Entry><title_id>{decimal}</title_id><path>{}</path></Entry></GameCache></content>",xml_path(&game))).unwrap();
    let result = proposal(&f, "cemu", CEMU, None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.candidates, vec![game]);
}
#[test]
fn cemu_cache_folder_keeps_multiple_rpx_choices_ambiguous() {
    let f = Fixture::new();
    let first = rpx(&f, CEMU, "first.rpx");
    fs::write(
        first.parent().unwrap().join("second.rpx"),
        b"Synthetic second RPX",
    )
    .unwrap();
    let root = first.parent().unwrap().parent().unwrap();
    fs::write(
        f.exe.parent().unwrap().join("title_list_cache.xml"),
        format!(
            "<title_list><title titleId=\"{CEMU}\"><path>{}</path></title></title_list>",
            xml_path(root)
        ),
    )
    .unwrap();
    let result = proposal(&f, "cemu", CEMU, None);
    assert_eq!(result.state, "choose_version");
    assert_eq!(result.candidates.len(), 2);
}
#[test]
fn cemu_update_or_conflicting_metadata_cannot_override_a_base_game_filename() {
    let f = Fixture::new();
    cemu_roots(&f, "");
    let game = rpx(&f, "0005000E1F600B00", &format!("Mislabelled [{CEMU}].rpx"));
    assert_eq!(proposal(&f, "cemu", CEMU, None).state, "choose_game");
    assert_eq!(
        proposal(&f, "cemu", CEMU, Some(game.clone())).state,
        "choose_game"
    );
    fs::write(
        game.parent().unwrap().join("app.xml"),
        format!("<app><title_id>{CEMU}</title_id></app>"),
    )
    .unwrap();
    let meta = game.parent().unwrap().parent().unwrap().join("meta");
    fs::create_dir(&meta).unwrap();
    fs::write(
        meta.join("meta.xml"),
        "<menu><title_id>0005000012345678</title_id></menu>",
    )
    .unwrap();
    assert_eq!(proposal(&f, "cemu", CEMU, None).state, "choose_game");
}
fn disc(f: &Fixture, extension: &str, id: &[u8; 6], name: &str) -> PathBuf {
    let mut bytes = vec![0u8; 0x124];
    let offset = if extension == "iso" {
        0
    } else {
        bytes[..4].copy_from_slice(if extension == "rvz" {
            b"RVZ\x01"
        } else {
            b"WIA\x01"
        });
        bytes[12..16].copy_from_slice(&0xdcu32.to_be_bytes());
        0x58
    };
    bytes[offset..offset + 6].copy_from_slice(id);
    bytes[offset + 28..offset + 32].copy_from_slice(&[0xc2, 0x33, 0x9f, 0x3d]);
    let path = f.roms.join(format!("{name}.{extension}"));
    fs::write(&path, bytes).unwrap();
    let config = f.exe.parent().unwrap().join("Config");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("Dolphin.ini"),
        format!("[General]\nISOPath0={}\n", f.roms.to_string_lossy()),
    )
    .unwrap();
    path
}
#[test]
fn dolphin_iso_metadata_resolves_untagged_games() {
    let f = Fixture::new();
    let path = disc(&f, "iso", b"GZLE01", "Ordinary name");
    let result = proposal(&f, "dolphin", "GZLE01", None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.arguments, vec!["-b", "-e", path.to_str().unwrap()]);
}

#[test]
fn dolphin_registered_save_writers_resolve_new_roms_without_a_second_program_choice() {
    for adapter in ["dolphin-wii", "dolphin-gc"] {
        let mut f = Fixture::new();
        let program = f.exe.with_file_name("Dolphin.exe");
        fs::rename(&f.exe, &program).unwrap();
        f.exe = program.clone();
        let game = disc(&f, "rvz", b"RABP01", "A new library game");
        f.config.set_process_binding(&format!("{adapter}:existing-game"),
            vec![program.to_string_lossy().into_owned()]).unwrap();
        let before = f.config.source_policy_fingerprint().unwrap();
        let result = resolve(&f.config, "rom:dolphin:new-game", "RABP01", "Dolphin",
            &f.root.join("save"), f.scan.clone(), None, None);
        assert_eq!(result.state, "ready", "{adapter}");
        assert_eq!(result.executable, Some(program));
        assert_eq!(result.arguments, vec!["-b", "-e", game.to_str().unwrap()]);
        assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
    }
}

#[test]
fn dolphin_registered_save_writers_keep_other_runtimes_and_program_choices_separate() {
    let mut f = Fixture::new();
    let program = f.exe.with_file_name("Dolphin.exe");
    fs::rename(&f.exe, &program).unwrap();
    f.exe = program.clone();
    f.config.set_process_binding(&format!("lichii:{OOT}"),
        vec![program.to_string_lossy().into_owned()]).unwrap();
    let game = disc(&f, "rvz", b"RABP01", "A new library game");
    let resolve_program = |config: &SaveborneConfiguration, chosen| {
        resolve(config, "rom:dolphin:new-game", "RABP01", "Dolphin",
            &f.root.join("save"), f.scan.clone(), chosen, None)
    };
    // The existing Lichii binding cannot supply a Dolphin program.
    assert_eq!(resolve_program(&f.config, None).state, "choose_program");
    let wrapper = f.root.join("Another-game-launcher.exe");
    fs::copy(&program, &wrapper).unwrap();
    f.config.set_process_binding("dolphin-wii:wrapper-only",
        vec![wrapper.to_string_lossy().into_owned()]).unwrap();
    assert_eq!(resolve_program(&f.config, None).state, "choose_program");
    let other = f.root.join("another-install/Dolphin.exe");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::copy(&program, &other).unwrap();
    f.config.set_process_binding("dolphin-wii:existing-game",
        vec![program.to_string_lossy().into_owned()]).unwrap();
    f.config.set_process_binding("dolphin-gc:another-game",
        vec![other.to_string_lossy().into_owned()]).unwrap();
    let before = f.config.source_policy_fingerprint().unwrap();
    let ambiguous = resolve_program(&f.config, None);
    assert_eq!(ambiguous.state, "choose_program");
    assert_eq!(ambiguous.candidates.len(), 2);
    let selected = resolve_program(&f.config, Some(program.clone()));
    assert_eq!(selected.state, "ready");
    assert_eq!(selected.executable, Some(program));
    assert_eq!(selected.arguments, vec!["-b", "-e", game.to_str().unwrap()]);
    assert_eq!(resolve_program(&f.config, Some(f.root.join("missing.exe"))).state,
        "choose_program");
    assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
}

#[test]
fn dolphin_registered_save_writers_reuse_an_approved_steam_program_with_new_game_arguments() {
    let mut f = Fixture::new();
    let program = f.exe.with_file_name("Dolphin.exe");
    fs::rename(&f.exe, &program).unwrap();
    f.exe = program.clone();
    let game = disc(&f, "rvz", b"RABP01", "A new library game");
    let binding = f.config.register_launch_binding(crate::LaunchBindingSpec {
        name: "Already configured game".into(),
        executable: program.to_string_lossy().into_owned(),
        arguments: vec!["--old-game-option".into()],
        working_directory: program.parent().unwrap().to_string_lossy().into_owned(),
        targets: vec!["dolphin-wii:existing-game".into()],
        destination: None,
        offline_policy: crate::OfflinePlayPolicy::AllowPlayAndQueue,
        tracking: crate::LaunchTracking::OwnedProcessTree,
        enabled: true,
    }).unwrap();
    let fingerprint = binding.fingerprint().unwrap();
    let result = resolve(&f.config, "rom:dolphin:new-game", "RABP01", "Dolphin",
        &f.root.join("save"), f.scan.clone(), None, None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.executable, Some(program));
    assert_eq!(result.arguments, vec!["-b", "-e", game.to_str().unwrap()]);
    assert_eq!(f.config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(), fingerprint);
}
#[test]
fn dolphin_rvz_metadata_resolves_without_decompression() {
    let f = Fixture::new();
    let path = disc(&f, "rvz", b"GZLE01", "Compressed title");
    let result = proposal(&f, "dolphin", "GZLE01", None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.candidates, vec![path]);
}
#[test]
fn dolphin_wia_metadata_resolves_without_decompression() {
    let f = Fixture::new();
    let path = disc(&f, "wia", b"GZLE01", "Compressed title");
    let result = proposal(&f, "dolphin", "GZLE01", None);
    assert_eq!(result.state, "ready");
    assert_eq!(result.candidates, vec![path]);
}
#[test]
fn dolphin_foreign_header_cannot_be_overridden_by_filename_or_manual_selection() {
    let f = Fixture::new();
    let path = disc(&f, "iso", b"GM8E01", "Wrong [GZLE01]");
    assert_eq!(proposal(&f, "dolphin", "GZLE01", None).state, "choose_game");
    assert_eq!(
        proposal(&f, "dolphin", "GZLE01", Some(path)).state,
        "choose_game"
    );
}
#[test]
fn bounded_metadata_refuses_oversized_xml_and_redirected_cache_paths() {
    let f = Fixture::new();
    cemu_roots(&f, "");
    let game = rpx(&f, CEMU, "ordinary.rpx");
    let app = fs::OpenOptions::new()
        .write(true)
        .open(game.parent().unwrap().join("app.xml"))
        .unwrap();
    app.set_len(65537).unwrap();
    drop(app);
    assert_eq!(proposal(&f, "cemu", CEMU, None).state, "choose_game");
    fs::write(
        game.parent().unwrap().join("app.xml"),
        format!("<app><title_id>{CEMU}</title_id></app>"),
    )
    .unwrap();
    let link = f.root.join("redirect");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(link.to_string_lossy().replace('/', "\\"))
                .arg(f.roms.to_string_lossy().replace('/', "\\"))
                .creation_flags(0x08000000)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&f.roms, &link).unwrap();
    fs::write(
        f.exe.parent().unwrap().join("title_list_cache.xml"),
        format!(
            "<title_list><title titleId=\"{CEMU}\"><path>{}</path></title></title_list>",
            xml_path(&link)
        ),
    )
    .unwrap();
    assert_eq!(proposal(&f, "cemu", CEMU, None).state, "choose_game");
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}

#[test]
fn cemu_repair_distinguishes_retained_uploads_from_live_launches() {
    use crate::{GamePhase::*, LaunchExecutionError as E};
    for phase in [PendingSync, Syncing] {
        assert_eq!(check_cemu_repair_sessions([phase, Syncing].into_iter()), Err(E::GameFileRepairPendingSync));
        for phases in [[Playing, phase], [phase, Playing]] {
            assert_eq!(check_cemu_repair_sessions(phases.into_iter()), Err(E::Configuration(crate::ConfigurationError::Busy)));
        }
    }
    assert_eq!(check_cemu_repair_sessions([ReviewRequired, Completed].into_iter()), Ok(()));
}
