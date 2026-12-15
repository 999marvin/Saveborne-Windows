// App member implementations for explicit profile/local-backup commands.
std::filesystem::path profile_directory() const {
    return initial_profile.empty()?std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Profile-v6":std::filesystem::path(initial_profile);
}
static std::wstring profile_job_error(std::uint32_t code) {
    switch(code) {
    case 5:return L"A Saveborne profile already exists. It was kept unchanged.";
    case 8:return L"This profile has no valid backup recovery key. No backup was created. Set up a fresh profile or import the original key with your previous settings.";
    case 9:return L"Retro Rewind needs both save stores. For WiiCompiled, select the complete save and NAND directories. For Dolphin, select the matching RRRating.pul file.";
    case 10:return L"This game is disabled or its saved location changed. Refresh the library and review Properties.";
    case 11:return L"The emulator or game is running. Close it before creating the backup.";
    case 12:return L"This custom game needs an executable binding before it can be backed up.";
    case 13:return L"Windows process inspection could not complete. The backup was not committed.";
    case 21:return L"Set up Saveborne first, or import your previous settings. Existing profile keys will not be replaced.";
    case 22:return L"The profile folder could not be opened safely. Existing files were kept.";
    default:return L"The operation could not complete. Existing saves, backups and keys were kept.";
    }
}
fire_and_forget import_legacy_profile() {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode) co_return;
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    try {
        auto source=config_path_;
        if(source.empty()) {
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());
            picker.CommitButtonText(L"Import a copy of legacy settings");picker.FileTypeFilter().Append(L".json");
            const auto selected=co_await picker.PickSingleFileAsync();if(closing_ || quit_requested_ || !selected) co_return;source=selected.Path();
        }
        if(!co_await wait_for_profile_work(L"Settings import queued after the current transfer…"))co_return;
        profile_job_busy_=true;owned=true;targets_note_.Text(L"Importing an encrypted copy of legacy settings…");
        const auto directory=profile_directory();const apartment_context ui;
        co_await resume_background();const auto result=saveborne::import_profile(source,directory);co_await ui;
        finish();
        if(closing_ || quit_requested_)co_return;
        if(result.code==0) {
            profile_mode_=true;
            config_path_=source;targets_note_.Text(L"legacy settings imported. Local backups are available from the Games menu; device sync is still in development.");
            record_event(L"legacy settings copied into the encrypted Saveborne profile.");
            start_target_import(source,TargetReadMode::Windows);
        } else {targets_note_.Text(profile_job_error(result.code));record_event(L"Profile import did not complete.");show_error(L"Settings import failed",profile_job_error(result.code));}
    } catch(...) {finish();if(closing_ || quit_requested_)co_return;targets_note_.Text(L"Could not import legacy settings. Existing files were kept.");show_error(L"Settings import failed",L"Could not import the selected settings. Existing files were kept.");}
}
fire_and_forget choose_game_executable(std::wstring id={}) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode) co_return;
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    try {
        if(id.empty()) {if(!library_list_ || !library_list_.SelectedItem()) co_return;
            const auto index=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(index>=library_data_.size()) co_return;id=library_data_[index].id;}
        Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());
        picker.CommitButtonText(L"Use this game's executable");picker.FileTypeFilter().Append(L".exe");
        const auto selected=co_await picker.PickSingleFileAsync();if(closing_ || quit_requested_ || !selected) co_return;
        Windows::Data::Json::JsonObject request;request.Insert(L"id",Windows::Data::Json::JsonValue::CreateStringValue(id));
        request.Insert(L"executable",Windows::Data::Json::JsonValue::CreateStringValue(selected.Path()));
        const auto bytes=to_string(request.Stringify());const auto directory=profile_directory();
        if(!co_await wait_for_profile_work(L"Game executable setup queued after the current transfer…"))co_return;
        profile_job_busy_=true;owned=true;
        const apartment_context ui;co_await resume_background();const auto result=saveborne::bind_profile_game(directory,bytes);co_await ui;
        finish();if(closing_ || quit_requested_)co_return;targets_note_.Text(result.code==0?L"Game executable saved. Close the game before backing up.":profile_job_error(result.code));
        if(result.code!=0) show_error(L"Could not save game executable",profile_job_error(result.code));
    } catch(...) {finish();if(closing_ || quit_requested_)co_return;targets_note_.Text(L"Could not save the selected game executable.");show_error(L"Executable selection failed",L"Could not save the selected game executable.");}
}
fire_and_forget back_up_selected() {
    if(library_list_ && library_list_.SelectedItem()) {
        const auto index=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(index<library_data_.size()) back_up_game(library_data_[index]);
    }
    co_return;
}
static std::filesystem::path wiicompiled_save_root(const std::wstring& path){
    for(auto root=std::filesystem::path(path);!root.empty();){
        if(_wcsicmp(root.filename().c_str(),L"save")==0 && _wcsicmp(root.parent_path().filename().c_str(),L"riivolution")==0)return root;
        const auto parent=root.parent_path();if(parent==root)break;root=parent;
    }
    return {};
}
Windows::Foundation::IAsyncOperation<hstring> select_retro_rewind_companion(LibraryGame game,bool force_change=false,bool interactive=true){
    const auto lifetime=get_strong();if(closing_ || quit_requested_)co_return L"";using namespace Windows::Data::Json;const bool recomp=game.emulator==L"WiiCompiled";
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    const auto save_root=recomp?wiicompiled_save_root(game.path):std::filesystem::path(game.path);
    if(save_root.empty()){if(!interactive)co_return L"";show_error(L"Choose the complete save store",L"WiiCompiled needs its riivolution save directory and its complete NAND directory. Review this game's save location first.");co_return L"";}
    const auto directory=profile_directory();const apartment_context ui;
    if(!co_await wait_for_profile_work(game.name+L" · Save-store review queued after the current transfer…"))co_return L"";profile_job_busy_=true;owned=true;co_await resume_background();const auto settings=saveborne::profile_target_settings(directory,"{\"action\":\"read\"}");co_await ui;finish();if(closing_ || quit_requested_)co_return L"";
    if(settings.code){if(!interactive)co_return L"";show_error(L"Save-store setup unavailable",target_settings_error(settings.code));co_return L"";}
    auto value=JsonObject::Parse(settings.json);const auto overrides=value.GetNamedObject(L"path_overrides");const std::wstring companion=L"saveborne-companion:"+game.id+(recomp?L":nand":L":rrrating");
    if(!force_change && overrides.HasKey(companion))co_return overrides.GetNamedString(companion);
    if(!interactive)co_return L"";
    const auto scan=windows_discovery_request();co_await resume_background();std::vector<wchar_t> text(1048576);const auto code=saveborne_retro_rewind_files(reinterpret_cast<const std::uint8_t*>(scan.data()),scan.size(),text.data(),text.size());co_await ui;if(closing_ || quit_requested_)co_return L"";
    auto candidates_storage=std::make_shared<std::vector<std::wstring>>();auto& candidates=*candidates_storage;ComboBox choices;choices.HorizontalAlignment(HorizontalAlignment::Stretch);choices.Header(box_value(recomp?L"NAND folder":L"Rating file"));choices.PlaceholderText(recomp?L"Choose a NAND folder":L"Choose RRRating.pul");
    if(overrides.HasKey(companion))candidates.emplace_back(overrides.GetNamedString(companion));
    if(code==0)for(const auto& item:JsonArray::Parse(text.data())){const auto file=item.GetObject();if(file.GetNamedString(L"role")==L"rating"){
        auto path=std::filesystem::path(std::wstring(file.GetNamedString(L"path")));if(recomp)for(int level=0;level<4;++level)path=path.parent_path();
        const auto selected=path.wstring();if(std::find(candidates.begin(),candidates.end(),selected)==candidates.end())candidates.push_back(selected);
    }}
    TextBox save_path;save_path.Header(box_value(recomp?L"Game saves":L"Profiles"));save_path.Text(save_root.wstring());save_path.IsReadOnly(true);save_path.TextWrapping(TextWrapping::Wrap);save_path.MaxHeight(96);
    TextBlock selected_path=label(L"",13);selected_path.TextWrapping(TextWrapping::Wrap);StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(save_path);form.Children().Append(choices);form.Children().Append(selected_path);form.Children().Append(label(recomp?L"Both complete folders and all subfolders are kept together.":L"Profiles and VR are kept together.",13));
    InfoBar status;status.IsOpen(false);status.IsClosable(false);form.Children().Append(status);
    TextBlock current_locations=label(L"",13);current_locations.TextWrapping(TextWrapping::Wrap);current_locations.Visibility(Visibility::Collapsed);form.Children().Append(current_locations);
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(recomp?L"Save locations":L"Profiles and ratings"));dialog.Content(form);dialog.PrimaryButtonText(L"Save");dialog.SecondaryButtonText(recomp?L"Choose NAND…":L"Choose file…");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Primary);
    const auto refresh_choices=[&]{choices.Items().Clear();for(const auto& candidate:candidates){const auto location=std::filesystem::path(candidate);ComboBoxItem item;item.Content(box_value(location.filename().wstring()+L" · "+location.parent_path().filename().wstring()));ToolTipService::SetToolTip(item,box_value(candidate));choices.Items().Append(item);}};refresh_choices();
    if(overrides.HasKey(companion) || candidates.size()==1)choices.SelectedIndex(0);dialog.IsPrimaryButtonEnabled(choices.SelectedIndex()>=0);if(choices.SelectedIndex()>=0)selected_path.Text(candidates.at(choices.SelectedIndex()));
    auto choice_update=choices.SelectionChanged(auto_revoke,[choices,selected_path,dialog,candidates_storage](auto const&,auto const&){const auto index=choices.SelectedIndex();dialog.IsPrimaryButtonEnabled(index>=0);selected_path.Text(index>=0?candidates_storage->at(index):L"");});
    const auto binding=[](const std::wstring& id,const std::wstring& path,const wchar_t* kind){JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"path_override"));change.Insert(L"id",JsonValue::CreateStringValue(id));change.Insert(L"kind",JsonValue::CreateStringValue(kind));change.Insert(L"path",JsonValue::CreateStringValue(path));return change;};
    for(;;){
        const auto answer=co_await dialog.ShowAsync();if(closing_ || quit_requested_ || answer==ContentDialogResult::None)co_return L"";
        if(answer==ContentDialogResult::Secondary){
            std::wstring chosen;if(recomp){Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());picker.CommitButtonText(L"Choose complete NAND folder");if(const auto folder=co_await picker.PickSingleFolderAsync())chosen=folder.Path();}else{Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L".pul");if(const auto file=co_await picker.PickSingleFileAsync())chosen=file.Path();}
            if(closing_ || quit_requested_)co_return L"";if(!chosen.empty()){auto found=std::find(candidates.begin(),candidates.end(),chosen);if(found==candidates.end()){candidates.push_back(chosen);refresh_choices();found=std::prev(candidates.end());}choices.SelectedIndex(static_cast<int>(std::distance(candidates.begin(),found)));}
            continue;
        }
        const auto path=candidates.at(choices.SelectedIndex());
        status.Title(L"Locations weren’t saved");status.Severity(InfoBarSeverity::Error);
        if(!recomp && _wcsicmp(std::filesystem::path(path).filename().c_str(),L"RRRating.pul")!=0){status.Message(L"Retro Rewind VR is stored in RRRating.pul. Choose that file, then select Save again.");status.IsOpen(true);continue;}
        JsonObject edit;edit.Insert(L"action",JsonValue::CreateStringValue(L"edit"));edit.Insert(L"expected_revision",value.GetNamedValue(L"revision"));JsonObject change;
        if(recomp){change.Insert(L"operation",JsonValue::CreateStringValue(L"batch"));JsonArray changes;changes.Append(binding(game.id,save_root.wstring(),L"DIR"));changes.Append(binding(companion,path,L"DIR"));change.Insert(L"changes",changes);}else change=binding(companion,path,L"FILE");edit.Insert(L"change",change);const auto bytes=to_string(edit.Stringify());
        if(!co_await wait_for_profile_work(game.name+L" · Save-store setup queued after the current transfer…"))co_return L"";profile_job_busy_=true;owned=true;co_await resume_background();const auto saved=saveborne::profile_target_settings(directory,bytes);co_await ui;finish();if(closing_ || quit_requested_)co_return L"";
        if(saved.code==0){record_event(recomp?L"WiiCompiled complete save and NAND stores selected for grouped backups.":L"Retro Rewind rating companion selected for paired backups.");co_return hstring(path);}
        status.Message(target_settings_error(saved.code));status.IsOpen(true);
        if(saved.code!=5)continue;
        if(!co_await wait_for_profile_work(game.name+L" · Reviewing changed save locations after the current transfer…"))co_return L"";profile_job_busy_=true;owned=true;co_await resume_background();const auto current=saveborne::profile_target_settings(directory,"{\"action\":\"read\"}");co_await ui;finish();if(closing_ || quit_requested_)co_return L"";
        if(current.code){current_locations.Visibility(Visibility::Collapsed);status.Message(L"Your choices are kept above, but the current settings could not be loaded. "+target_settings_error(current.code));continue;}
        value=JsonObject::Parse(current.json);const auto latest=value.GetNamedObject(L"path_overrides");
        std::wstring locations=L"Saved locations from the latest check:\n";
        if(recomp)locations+=L"Game saves: "+std::wstring(latest.GetNamedString(game.id,L"Detected location (no saved override)"))+L"\nNAND: ";else locations+=L"Rating file: ";
        locations+=latest.GetNamedString(companion,L"Not configured");current_locations.Text(locations);current_locations.Visibility(Visibility::Visible);
        status.Severity(InfoBarSeverity::Warning);status.Message(L"Settings changed while you were choosing. Your choices are kept above. Review the current saved locations below, then select Save again to use your choices.");
        // A fresh revision only enables another explicit Save. Never replay a
        // rejected source edit automatically or replace the displayed draft.
    }
}
fire_and_forget change_retro_rewind_rating(LibraryGame game){const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;try{co_await select_retro_rewind_companion(game,true);}catch(...){if(!closing_ && !quit_requested_)show_error(L"Save-store setup failed",L"The locations could not be saved. Existing saves were kept.");}}
Windows::Foundation::IAsyncAction back_up_game(LibraryGame game,bool upload_to_cloud=false,bool synchronize=false,Windows::Data::Json::JsonObject local_heads=nullptr,std::wstring cloud_revision={},bool batch=false,bool retry_retained=false) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;
    std::wstring requested_route=game.review_route;
    const auto reviewed=game.steam_conflict_sequence;
    const bool steam_choice=reviewed>0 && !batch && local_heads && local_heads.Size() &&
        !requested_route.empty() && game.steam_recovery_route==requested_route;
    if(reviewed>0 && !steam_choice)co_return;
    if(requested_route.empty() && (upload_to_cloud || synchronize || local_heads) && cloud_route_rows_ && cloud_routes_.SelectedIndex()>=0)
        requested_route=cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id");
    if(std::find(queued_backups_.begin(),queued_backups_.end(),game.id)!=queued_backups_.end()){
        if(batch)smart_sync_game_state_=L"cancelled";
        targets_note_.Text(L"This game's backup or synchronization is already active or queued.");co_return;
    }
    // Finish the active SmartSync batch before manually queued captures. Giving
    // its next item priority avoids a queued request waiting on its own batch.
    if(batch)queued_backups_.insert(queued_backups_.begin(),game.id);else queued_backups_.push_back(game.id);
    struct ReleaseQueue{std::vector<std::wstring>& queue;std::wstring id;~ReleaseQueue(){std::erase(queue,id);}} release{queued_backups_,game.id};
    const apartment_context queue_ui;
    if(profile_job_busy_ || cloud_busy_ || (!batch && smart_sync_running_) || queued_backups_.front()!=game.id)
        targets_note_.Text(game.name+L" · queued after the current transfer. You can keep using the library.");
    while(!closing_ && !quit_requested_ && (profile_job_busy_ || cloud_busy_ || (!batch && smart_sync_running_) || queued_backups_.front()!=game.id)){
        co_await resume_after(std::chrono::milliseconds(80));co_await queue_ui;
    }
    if(closing_ || quit_requested_)co_return;
    if(!steam_choice && !requested_route.empty() && (!cloud_route_rows_ || cloud_routes_.SelectedIndex()<0 ||
        cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id")!=requested_route)){
        set_game_cloud_status(game.id,L"Queued sync stopped · cloud vault changed",1);co_return;
    }
    if(batch && retry_retained){
        const auto eligible=std::any_of(library_data_.begin(),library_data_.end(),[&](const auto& row){
            return row.id==game.id && row.enabled && row.has_save && !row.path.empty();
        });
        if(!eligible || requested_route.empty() || !retry_requests_.insert(game.id).second){
            smart_sync_game_state_=L"cancelled";co_return;
        }
        const auto release_retry=[this,&game]()noexcept{
            retry_requests_.erase(game.id);
            if(!closing_)try{paint_retry_button();}catch(...){}
        };
        struct ReleaseRetry{decltype(release_retry)& call;~ReleaseRetry(){call();}} retry{release_retry};
        paint_retry_button();
        co_await run_cloud_action(L"retry_upload",game,{}, {},nullptr,0,nullptr,{},true,requested_route);
        // Only a queue drained by another worker can fall through to a fresh capture.
        if(closing_ || quit_requested_ || smart_sync_game_state_!=L"no_pending_upload")co_return;
        smart_sync_game_state_=L"cancelled";
        if(smart_sync_stop_requested_ || profile_job_busy_ || cloud_busy_ || !cloud_route_rows_ ||
            cloud_routes_.SelectedIndex()<0 || cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id")!=requested_route)co_return;
        smart_sync_game_state_=L"failed";
    }
    const auto current=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& row){return row.id==game.id;});
    if(current==library_data_.end() || (batch && !current->has_save))co_return;game=*current;
    bool owned=false;const auto finish=[this,&owned]{if(owned){owned=false;finish_profile_job();}};
    try {
        if(demo_mode) co_return;
        if(upload_to_cloud || synchronize || local_heads){
            if(!batch)co_await refresh_cloud_settings();
            if(closing_)co_return;
            if(!cloud_profile_open_ || !cloud_registration_ || cloud_registration_->code!=0 || !cloud_route_rows_ || cloud_routes_.SelectedIndex()<0){if(batch){set_game_cloud_status(game.id,L"Cloud setup needs review",1);smart_sync_game_state_=L"review";co_return;}show_error(L"Choose cloud storage",L"Connect your Google account and choose its Saveborne vault under Cloud first.");co_return;}
            if(requested_route.empty())requested_route=cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id");
            if(steam_choice){
                const auto [route,sequence]=steam_conflict_status(game.id);
                if(!game.has_save || route!=requested_route || sequence!=reviewed){
                    set_game_cloud_status(game.id,L"Steam review changed. Reopen cloud versions.",1);
                    co_return;
                }
                game.steam_conflict_sequence=reviewed;
                game.steam_recovery_route=route;
                game.review_route=route;
            }else if(requested_route.empty() || requested_route!=cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id")){
                if(batch)smart_sync_game_state_=L"review";
                set_game_cloud_status(game.id,L"Vault changed. Review the selected vault and retry.",1);
                co_return;
            }
        }
        if(!game.enabled || game.path.empty()) {targets_note_.Text(L"This save is disabled or has no usable path.");co_return;}
        using namespace Windows::Data::Json;
        JsonObject source;source.Insert(L"id",JsonValue::CreateStringValue(game.id));source.Insert(L"name",JsonValue::CreateStringValue(game.name));
        source.Insert(L"emulator",JsonValue::CreateStringValue(game.emulator));source.Insert(L"kind",JsonValue::CreateStringValue(game.kind));
        source.Insert(L"path",JsonValue::CreateStringValue(game.path));source.Insert(L"enabled",JsonValue::CreateBooleanValue(true));
        if(game.id==L"dolphin:retrorewind") {
            const auto rating=co_await select_retro_rewind_companion(game,false,!batch);if(closing_)co_return;if(rating.empty()){smart_sync_game_state_=L"review";set_game_cloud_status(game.id,L"Save-store setup needs review",1);co_return;}
            if(game.emulator==L"WiiCompiled"){source.Insert(L"kind",JsonValue::CreateStringValue(L"DIR"));source.Insert(L"paired_store",JsonValue::CreateStringValue(rating));source.Insert(L"path",JsonValue::CreateStringValue(wiicompiled_save_root(game.path).wstring()));}else source.Insert(L"rating_companion",JsonValue::CreateStringValue(rating));
        }
        SYSTEMTIME now{};GetSystemTime(&now);wchar_t timestamp[40]{};
        swprintf_s(timestamp,L"%04u-%02u-%02uT%02u:%02u:%02uZ",now.wYear,now.wMonth,now.wDay,now.wHour,now.wMinute,now.wSecond);
        wchar_t computer[256]{};DWORD length=256;if(!GetComputerNameW(computer,&length)) wcscpy_s(computer,L"Windows device");
        JsonObject request;request.Insert(L"source",source);request.Insert(L"created_at",JsonValue::CreateStringValue(timestamp));
        const bool compare_previous=batch && synchronize && !local_heads && cloud_revision.empty() && !game.last_backup_id.empty();
        if(compare_previous)request.Insert(L"reuse_snapshot",JsonValue::CreateStringValue(game.last_backup_id));
        request.Insert(L"device",JsonValue::CreateStringValue(computer));const auto bytes=to_string(request.Stringify());
        const auto directory=profile_directory();if(!co_await wait_for_profile_work(L"Backup queued after the current operation…"))co_return;
        profile_job_busy_=true;owned=true;targets_note_.Text(compare_previous?L"Checking the last backup against current saves…":L"Creating and verifying an encrypted local backup…");
        set_game_cloud_status(game.id,compare_previous?L"Checking local backup…":cloud_revision.empty()?L"Creating and verifying local backup…":L"Protecting this device's save before cloud restore…",0,saveborne::TransferMeter{});
        const apartment_context ui;co_await resume_background();const auto result=saveborne::backup_profile_save(directory,bytes);co_await ui;
        finish();
        if(closing_)co_return;
        if(result.code==0) {
            const auto snapshot=JsonObject::Parse(result.json);
            const std::wstring snapshot_id(snapshot.GetNamedString(L"id"));
            const bool reused=compare_previous && game.last_backup_id==snapshot_id;
            for(auto& row:library_data_) if(row.id==game.id){row.last_backup=snapshot.GetNamedString(L"created_at");row.last_backup_id=snapshot_id;row.detail=std::wstring(L"Platform\n")+platform_name(row.platform)+L"\n\nEmulator\n"+row.runtime_label()+L"\n\nLast local backup\n"+saveborne::backup_time_caption(row.last_backup);}
            set_game_cloud_status(game.id,L"Local backup verified");
            filter_library();targets_note_.Text(game.id==L"dolphin:retrorewind"?game.emulator==L"WiiCompiled"?L"Complete save and NAND directories backed up together and verified.":L"Profiles (rksys.dat) and VR (RRRating.pul) backed up together and verified.":L"Encrypted local backup verified. Open Backup history to see it.");
            record_event(game.name+(reused?L" · Saves unchanged. Existing encrypted backup verified.":L" · Encrypted local backup created and verified."),game.id);
            if(upload_to_cloud || synchronize || local_heads){co_await run_cloud_action(!cloud_revision.empty()?L"resolve_cloud":local_heads?L"resolve_local":synchronize?L"sync_game":L"upload_game",game,snapshot_id,{},source,0,local_heads,cloud_revision,batch,requested_route);}
        } else {const auto severity=saveborne::launch_severity(result.code);set_game_cloud_status(game.id,L"Backup needs attention · "+profile_job_error(result.code),severity);targets_note_.Text(profile_job_error(result.code));record_event((severity==2?std::wstring(L"[ERROR "):std::wstring(L"[WARNING "))+std::to_wstring(result.code)+L"] "+game.name+L" · "+profile_job_error(result.code),game.id);if(!batch)show_error(L"Local backup failed",profile_job_error(result.code));}
    } catch(...) {finish();if(closing_)co_return;set_game_cloud_status(game.id,L"Backup interrupted · review Activity",2);targets_note_.Text(L"The backup could not complete. Existing files were kept.");if(!batch)show_error(L"Local backup failed",L"The backup could not complete. Existing files were kept.");}
}
fire_and_forget show_backup_history(std::wstring game_id,std::wstring game_name) {
    const auto lifetime=get_strong();
    if(closing_ || quit_requested_ || history_read_busy_ || demo_mode || game_id.empty())co_return;
    history_read_busy_=true;
    struct FinishHistory{bool& busy;~FinishHistory(){busy=false;}} finish{history_read_busy_};
    try {
        const auto directory=profile_directory();const apartment_context ui;
        unsigned offset=0,previous_total=0;bool changed=false;
        for(;;){
            co_await resume_background();
            const auto result=saveborne::profile_game_history(directory,game_id,offset);
            co_await ui;
            if(closing_ || quit_requested_)co_return;
            if(result.code){show_error(L"Could not open backup history",profile_job_error(result.code));co_return;}
            const auto history=Windows::Data::Json::JsonObject::Parse(result.json);
            const auto snapshots=history.GetNamedArray(L"snapshots");
            const auto total=static_cast<unsigned>(history.GetNamedNumber(L"total"));
            if(offset && (previous_total!=total || !snapshots.Size())){offset=0;changed=true;continue;}
            previous_total=total;
            ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());
            dialog.Title(box_value(L"Backups · "+game_name));dialog.CloseButtonText(L"Close");
            dialog.DefaultButton(ContentDialogButton::Close);
            StackPanel form;form.Spacing(10);
            if(changed)form.Children().Append(label(L"History changed. Showing the newest backups again.",13));
            changed=false;
            ListView choices;choices.MaxHeight(316);choices.ItemContainerTransitions(nullptr);
            choices.SelectionMode(ListViewSelectionMode::Single);
            Automation::AutomationProperties::SetName(choices,L"Local backups");
            if(total){
                form.Children().Append(label(L"Choose a local backup to review. Your saves stay unchanged until you confirm the restore.",14));
                std::map<std::wstring,unsigned> times;
                for(const auto& row:snapshots)++times[std::wstring(row.GetObject().GetNamedString(L"created_at"))];
                for(const auto& row:snapshots){
                    const auto snapshot=row.GetObject();
                    const std::wstring id(snapshot.GetNamedString(L"id"));
                    if(id.size()<8 || !saveborne::local_file_component_valid(std::filesystem::path(id)))throw_hresult(E_INVALIDARG);
                    const std::wstring stamp(snapshot.GetNamedString(L"created_at"));
                    auto time=saveborne::backup_time_caption(stamp);
                    if(times.at(stamp)>1)time+=L" · #"+id.substr(id.size()-8);
                    std::wstring device(snapshot.GetNamedString(L"device"));if(device.empty())device=L"Unknown device";
                    const auto bytes=static_cast<std::uint64_t>(snapshot.GetNamedNumber(L"encrypted_bytes"));
                    const auto locations=static_cast<unsigned>(snapshot.GetNamedNumber(L"locations"));
                    StackPanel entry;entry.Spacing(3);entry.Margin(Thickness{4,5,4,5});
                    entry.Children().Append(label(time.c_str(),15));
                    const auto details=device+L" · "+saveborne::storage_size(bytes)+L" · "+std::to_wstring(locations)+(locations==1?L" location":L" locations");
                    entry.Children().Append(label(details.c_str(),13));
                    if(snapshot.GetNamedNumber(L"skipped")>0)entry.Children().Append(label(L"Some locations were skipped during backup.",13));
                    ToolTipService::SetToolTip(entry,box_value(L"Backup "+id));
                    choices.Items().Append(entry);
                }
                choices.SelectedIndex(-1);form.Children().Append(choices);
                dialog.PrimaryButtonText(L"Review restore");dialog.IsPrimaryButtonEnabled(false);
            }else form.Children().Append(label(L"No local backups found for this game. Choose Back up now from the game menu to create one.",14));
            if(history.GetNamedNumber(L"invalid") || history.GetNamedNumber(L"incomplete"))
                form.Children().Append(label(L"Some records in the local library were incomplete or unreadable and were excluded.",13));
            const auto weak=winrt::make_weak(dialog);
            const auto selected=std::make_shared<int>(-1);
            choices.SelectionChanged([weak](auto const& sender,auto const&){
                if(auto current=weak.get())current.IsPrimaryButtonEnabled(sender.template as<ListView>().SelectedIndex()>=0);
            });
            dialog.PrimaryButtonClick([choices,selected](auto const&,auto const&){*selected=choices.SelectedIndex();});
            const auto page=std::make_shared<int>(0);
            if(offset || snapshots.Size()<total){
                StackPanel pages;pages.Orientation(Orientation::Horizontal);pages.Spacing(10);
                Button previous,next;previous.Content(box_value(L"Previous"));next.Content(box_value(L"Next"));
                previous.IsEnabled(offset>0);next.IsEnabled(offset+snapshots.Size()<total);
                previous.Click([weak,page](auto const&,auto const&){*page=-1;if(auto current=weak.get())current.Hide();});
                next.Click([weak,page](auto const&,auto const&){*page=1;if(auto current=weak.get())current.Hide();});
                pages.Children().Append(previous);pages.Children().Append(label((std::to_wstring(offset+1)+L"–"+std::to_wstring(offset+snapshots.Size())+L" of "+std::to_wstring(total)).c_str(),13));pages.Children().Append(next);form.Children().Append(pages);
            }
            dialog.Content(form);
            const auto answer=co_await dialog.ShowAsync();if(closing_ || quit_requested_)co_return;
            if(*page){offset=*page<0?(offset>=50?offset-50:0):offset+snapshots.Size();continue;}
            if(answer!=ContentDialogResult::Primary || *selected<0)co_return;
            const auto snapshot=snapshots.GetObjectAt(static_cast<unsigned>(*selected));
            const auto path=directory/L"Backups"/L"snapshots"/std::wstring(snapshot.GetNamedString(L"id"))/L"snapshot.enc";
            if(!co_await wait_for_profile_work(L"Restore review queued after the current transfer…"))co_return;
            start_drive_recovery(true,path,game_id,std::wstring(snapshot.GetNamedString(L"archive_digest")));co_return;
        }
    } catch(...) {if(closing_ || quit_requested_)co_return;show_error(L"Backup history failed",L"Could not read local backup history.");}
}
