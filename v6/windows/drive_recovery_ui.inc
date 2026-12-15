// Explicit recovery: cloud reads only, then authenticated preview before apply.
static std::wstring recovery_error(std::uint32_t code,std::uint32_t reason=0) {
    if(code==122) {
        if(reason==213)return L"Google Drive temporarily limited requests. Wait a little and retry. Existing backups were kept.";
        if(reason==214 || reason==215 || reason==216 || reason==217)return L"This Drive connection does not have permission to download the selected backup. Check that account's access, or download through Drive and use Open local backup files.";
        if(reason==212)return L"Google Drive's download quota for this file is currently exhausted. Retry later, or use an existing local copy.";
        if(reason==206)return L"Google Drive refused this download (403). Retry later or use a local copy. No cloud backup was changed.";
    }
    switch(code) {
    case 80:return L"The supplied key could not authenticate this backup. This can mean a different encryption key or a decryption compatibility problem; it does not establish that the backup is lost. Your current key and backup were not changed.";
    case 92:return L"The selected settings file could not be read as unambiguous UTF-8 JSON. Its key was not tried. Choose the original config.json file; no settings will be imported.";
    case 93:return L"The supplied recovery key has an invalid format. It must contain exactly 64 hexadecimal digits, optionally separated by spaces or hyphens. No backup decryption was attempted with this key.";
    case 94:return L"A chosen location overlaps another selected store or an existing game with a different identity. Choose separate save locations. Existing games and backups were kept.";
    case 95:return L"These locations cannot be registered for this backup. Disabled games, incomplete pairs and unsupported shared emulator stores stay protected. No saves were changed.";
    case 81:return L"Select at least one matched game and confirm restoration.";
    case 82:return L"A compatible Windows save location could not be matched. Discover or configure the game's location in Properties first.";
    case 83:return L"A file or destination could not be opened safely. Use ordinary local files and folders, without junctions or network paths.";
    case 84:return L"The backup, settings or destination plan changed. Open the backup again to review the new plan.";
    case 86:return L"Close the game and emulator before restoring. Custom games need their executable selected in Properties.";
    case 87:case 90:case 91:return L"Recovery needs attention. Originals and staged files were retained. Resolve the saved recovery job before another restore; edited saves are never overwritten by rollback.";
    case 88:return L"The checksum does not match this backup. Keep the files and download both the encrypted backup and its matching checksum again.";
    case 89:return L"A selected file could not be read. Keep the original and choose an ordinary local copy.";
    case 120:return L"An existing Google Drive connection was not found. This one-time import needs the original rclone connection on this Windows account. You can also download the encrypted backup and its checksum yourself and choose Open local backup files.";
    case 121:return L"This build is missing its read-only Drive import helper. Use Open local backup files, or a build that includes the helper.";
    case 122:return L"Google Drive could not complete the download. Check the existing connection and network, then retry. Cloud backups were not changed.";
    case 123:return L"The download folder could not be opened safely. Existing files were kept.";
    case 124:return L"The selected Drive folder or backup filename is invalid.";
    default:return code>=140?L"This backup's contents or format could not be verified. No saves were applied.":profile_job_error(code);
    }
}
static bool update_future_recovery_destination(TextBox field,TextBox name,TextBlock note,std::shared_ptr<std::filesystem::path> const& parent){
    if(parent->empty()){note.Text(L"Choose the containing folder, then enter the exact save folder or filename used by the game.");return false;}
    const std::filesystem::path leaf(std::wstring(name.Text()));
    if(!saveborne::local_file_component_valid(leaf)){field.Text(L"");note.Text(L"Enter a single valid folder or filename, without slashes or reserved Windows names.");return false;}
    field.Text((*parent/leaf).wstring());note.Text(L"Containing folder: "+parent->wstring());return true;
}
fire_and_forget browse_future_recovery_destination(TextBox field,TextBox name,TextBlock note,std::shared_ptr<std::filesystem::path> parent){
    const auto lifetime=get_strong();if(closing_ || quit_requested_)co_return;
    try{Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());picker.CommitButtonText(L"Use containing folder");const auto folder=co_await picker.PickSingleFolderAsync();if(closing_ || quit_requested_ || !folder)co_return;
        const std::filesystem::path selected(std::wstring(folder.Path()));saveborne::PinnedLocalDirectory pin;
        if(!pin.open(selected)){note.Text(L"Choose an ordinary local folder without junctions or network paths. The previous location was kept.");co_return;}
        *parent=selected;update_future_recovery_destination(field,name,note,parent);
    }catch(...){if(!closing_ && !quit_requested_)try{note.Text(L"The containing-folder picker could not open. You can enter the full save location above.");}catch(...){}}
}
fire_and_forget browse_recovery_destination(TextBox field,bool directory,bool executable=false) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_)co_return;
    try {
        if(directory) {
            Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());picker.CommitButtonText(L"Use save folder");
            const auto folder=co_await picker.PickSingleFolderAsync();if(closing_ || quit_requested_)co_return;if(folder)field.Text(folder.Path());
        }else {
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(executable?L".exe":L"*");picker.CommitButtonText(executable?L"Use game or emulator":L"Use save file");
            const auto file=co_await picker.PickSingleFileAsync();if(closing_ || quit_requested_)co_return;if(file)field.Text(file.Path());
        }
    }catch(...) {if(!closing_ && !quit_requested_)record_event(L"Recovery location picker could not open; a local path can be entered directly.");}
}
fire_and_forget check_recovery_credentials(ContentDialogButtonClickEventArgs args,
    std::shared_ptr<std::unique_ptr<SensitivePeerRequest>> accepted,
    std::shared_ptr<Windows::Data::Json::JsonObject> verified,
    std::unique_ptr<SensitivePeerRequest> request,InfoBar error,PasswordBox key) {
    const auto lifetime=get_strong();args.Cancel(true);const auto deferral=args.GetDeferral();
    const apartment_context ui;
    bool interrupted=false;
    try {
        if(!closing_ && !quit_requested_){
            error.IsOpen(false);const auto directory=profile_directory();
            co_await resume_background();const auto result=saveborne::recover_profile_snapshot(directory,request->value);co_await ui;
            if(!closing_ && !quit_requested_){
                if(result.code==0) {*verified=Windows::Data::Json::JsonObject::Parse(result.json);*accepted=std::move(request);args.Cancel(false);}
                else {error.Title(result.code==80?L"Key did not unlock this backup":L"Backup could not be opened");error.Message(recovery_error(result.code));error.IsOpen(true);key.Password(L"");}
            }
        }
    }catch(...) {interrupted=true;}
    if(interrupted)try{co_await ui;if(!closing_ && !quit_requested_){error.Title(L"Backup check interrupted");error.Message(L"The backup could not be checked. Try again; your saves and current key were not changed.");error.IsOpen(true);key.Password(L"");}}catch(...){}
    try{deferral.Complete();}catch(...){}
}
static hstring recovery_folder_hint(Windows::Data::Json::JsonObject const& item){
    using namespace Windows::Data::Json;
    if(!item.HasKey(L"suggested_path"))return {};
    const auto value=item.GetNamedValue(L"suggested_path");
    if(value.ValueType()!=JsonValueType::String)return {};
    return value.GetString();
}
fire_and_forget review_interrupted_recovery(){
    using namespace Windows::Data::Json;
    const auto lifetime=get_strong();
    if(closing_ || quit_requested_ || demo_mode || !profile_mode_ || error_dialog_visible_)co_return;
    if(profile_job_busy_ || cloud_busy_){show_error(L"Recovery is busy",L"Wait for the current operation to finish and try again.");co_return;}
    const auto directory=profile_directory();const apartment_context ui;
    profile_job_busy_=true;
    try{
        update_cloud_controls();
        co_await resume_background();
        const auto result=saveborne::recover_profile_snapshot(directory,R"({"action":"interrupted"})");
        co_await ui;
        if(closing_ || quit_requested_){finish_profile_job();co_return;}
        if(result.code){finish_recovery_ui(recovery_error(result.code));show_error(L"Could not check recovery",recovery_error(result.code));co_return;}
        const auto jobs=JsonObject::Parse(result.json).GetNamedArray(L"jobs");
        if(!jobs.Size()){finish_recovery_ui(L"No interrupted restores on this device.");show_error(L"Recovery check",L"No interrupted restores on this device.");co_return;}
        ComboBox choices;choices.HorizontalAlignment(HorizontalAlignment::Stretch);
        for(const auto& item:jobs){
            const auto row=item.GetObject();std::wstring title;
            for(const auto& name:row.GetNamedArray(L"names")){
                if(!title.empty())title+=L", ";
                title+=name.GetString();
            }
            if(title.empty())title=L"Interrupted restore";
            const auto count=static_cast<unsigned>(row.GetNamedNumber(L"count"));
            title+=L" · "+std::to_wstring(count)+(count==1?L" location":L" locations");
            if(jobs.Size()>1)title+=L" · "+std::wstring(row.GetNamedString(L"job")).substr(0,8);
            choices.Items().Append(box_value(title));
        }
        choices.SelectedIndex(0);
        StackPanel content;content.Spacing(12);content.Children().Append(choices);
        content.Children().Append(label(L"Close the game and emulator first. Saveborne will return all listed locations to their state before the interrupted restore. If it finds newer edits, it stops to protect them. Cloud backups stay unchanged.",14));
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Finish interrupted recovery"));dialog.Content(content);
        dialog.PrimaryButtonText(L"Restore originals");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);
        const auto selected=std::make_shared<int>(-1);
        dialog.PrimaryButtonClick([choices,selected](auto const&,auto const&){*selected=choices.SelectedIndex();});
        const auto answer=co_await dialog.ShowAsync();
        if(closing_ || quit_requested_){finish_profile_job();co_return;}
        if(answer!=ContentDialogResult::Primary || *selected<0){finish_recovery_ui(L"Recovery cancelled. Retained originals kept.");co_return;}
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"rollback_pending"));
        request.Insert(L"job",jobs.GetObjectAt(static_cast<unsigned>(*selected)).GetNamedValue(L"job"));
        request.Insert(L"confirmed",JsonValue::CreateBooleanValue(true));
        const auto bytes=to_string(request.Stringify());
        co_await resume_background();const auto restored=saveborne::commit_profile_recovery(directory,bytes);co_await ui;
        if(closing_ || quit_requested_){finish_profile_job();co_return;}
        if(restored.code){
            const std::wstring note=restored.code==84?L"This restore is no longer pending. Check recovery again.":recovery_error(restored.code);
            finish_recovery_ui(note);show_error(L"Recovery needs attention",note);co_return;
        }
        inventory_refresh_pending_=true;
        finish_recovery_ui(L"Original saves restored. You can retry the game.");
        record_event(L"Interrupted recovery finished. The retained originals were restored.");
    }catch(...){if(closing_ || quit_requested_){finish_profile_job();co_return;}finish_recovery_ui(L"Check interrupted recovery again.");show_error(L"Recovery could not be confirmed",L"Keep the recovery files and check interrupted recovery again.");}
}
fire_and_forget start_drive_recovery(bool local,std::filesystem::path selected_snapshot={},std::wstring game_id={},std::wstring archive_digest={}) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || profile_job_busy_ || cloud_busy_ || demo_mode || !profile_mode_ || error_dialog_visible_) co_return;
    using namespace Windows::Data::Json;
    const auto directory=profile_directory();const apartment_context ui;
    const auto stop_recovery=[this]{if(!closing_ && !quit_requested_)return false;profile_job_busy_=false;return true;};
    try {
        profile_job_busy_=true;update_cloud_controls();std::filesystem::path snapshot=selected_snapshot,checksum;
        cloud_progress_.IsIndeterminate(true);cloud_progress_.Visibility(Visibility::Visible);
        if(!snapshot.empty()) {checksum=snapshot;checksum+=L".sha256";}
        else if(local) {
            cloud_status_.Text(L"Choose an encrypted backup and its matching checksum.");
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L".enc");picker.CommitButtonText(L"Open encrypted backup");
            auto file=co_await picker.PickSingleFileAsync();if(stop_recovery())co_return;if(!file) {finish_recovery_ui(L"Recovery cancelled.");co_return;}snapshot=std::wstring(file.Path());
            picker.FileTypeFilter().Clear();picker.FileTypeFilter().Append(L".sha256");picker.CommitButtonText(L"Open matching checksum");
            file=co_await picker.PickSingleFileAsync();if(stop_recovery())co_return;if(!file) {finish_recovery_ui(L"Recovery cancelled.");co_return;}checksum=std::wstring(file.Path());
        }else {
            cloud_status_.Text(L"Reading existing Drive backups…");
            co_await resume_background();auto result=saveborne::recover_profile_snapshot(directory,"{\"action\":\"connection\"}");co_await ui;if(stop_recovery())co_return;
            if(result.code!=0){finish_recovery_ui(recovery_error(result.code));show_error(L"Recovery unavailable",recovery_error(result.code));co_return;}
            const auto location=JsonObject::Parse(result.json);const std::wstring remote(location.GetNamedString(L"remote")),folder(location.GetNamedString(L"folder"));
            co_await resume_background();result=saveborne::read_drive_recovery(directory,remote,folder,L"");co_await ui;if(stop_recovery())co_return;
            if(result.code!=0){record_event(L"Drive listing failed: "+std::to_wstring(result.code)+L"/"+std::to_wstring(result.catalog_code));finish_recovery_ui(recovery_error(result.code,result.catalog_code));show_error(L"Drive recovery",recovery_error(result.code,result.catalog_code));co_return;}
            const auto listing=JsonArray::Parse(result.json);std::set<std::wstring> names;
            for(const auto& item:listing) {const auto row=item.GetObject();if(!row.GetNamedBoolean(L"IsDir",false)) names.insert(std::wstring(row.GetNamedString(L"Name")));}
            std::vector<std::pair<std::wstring,std::wstring>> backups;
            for(const auto& item:listing) {const auto row=item.GetObject();const std::wstring name(row.GetNamedString(L"Name"));
                if(name.ends_with(L".enc") && names.contains(name+L".sha256"))backups.emplace_back(std::wstring(row.GetNamedString(L"ModTime",L"")),name);}
            std::sort(backups.rbegin(),backups.rend());
            if(backups.empty()){finish_recovery_ui(L"No encrypted backups with matching checksums were found in the selected Drive folder.");co_return;}
            ComboBox choice;choice.Header(box_value(L"Available backups"));choice.HorizontalAlignment(HorizontalAlignment::Stretch);
            for(const auto& [date,name]:backups)choice.Items().Append(box_value(date.substr(0,19)+L" · "+name));choice.SelectedIndex(0);
            StackPanel content;content.Spacing(12);content.Children().Append(label(L"Download a private copy to review. The original cloud backup is kept.",14));content.Children().Append(choice);
            ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Recover a Drive backup"));dialog.Content(content);dialog.PrimaryButtonText(L"Download and review");dialog.CloseButtonText(L"Cancel");
            const auto index=std::make_shared<int>(-1);dialog.PrimaryButtonClick([choice,index](auto const&,auto const&){*index=choice.SelectedIndex();});
            const auto download_answer=co_await dialog.ShowAsync();if(stop_recovery())co_return;
            if(download_answer!=ContentDialogResult::Primary || *index<0){finish_recovery_ui(L"Recovery cancelled.");co_return;}
            const auto name=backups.at(*index).second;cloud_status_.Text(L"Downloading a private backup copy…");
            co_await resume_background();result=saveborne::read_drive_recovery(directory,remote,folder,name);co_await ui;if(stop_recovery())co_return;
            if(result.code!=0){record_event(L"Drive download failed: "+std::to_wstring(result.code)+L"/"+std::to_wstring(result.catalog_code));finish_recovery_ui(recovery_error(result.code,result.catalog_code));show_error(L"Download failed",recovery_error(result.code,result.catalog_code));co_return;}
            snapshot=std::filesystem::path(result.json)/name;checksum=std::filesystem::path(result.json)/(name+L".sha256");
        }
        std::wstring notice=L"Use the original recovery key, or continue to try keys already protected on this device. No key is created, replaced or uploaded.";
        std::unique_ptr<SensitivePeerRequest> payload;JsonObject preview{nullptr};
        bool try_saved_keys=true;
        for(;;) {
            if(try_saved_keys) {
                try_saved_keys=false;JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"preview"));request.Insert(L"snapshot",JsonValue::CreateStringValue(snapshot.wstring()));request.Insert(L"checksum",JsonValue::CreateStringValue(checksum.wstring()));request.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
                if(!archive_digest.empty())request.Insert(L"archive_digest",JsonValue::CreateStringValue(archive_digest));
                payload=std::make_unique<SensitivePeerRequest>();payload->value=to_string(request.Stringify());cloud_status_.Text(L"Checking backup with keys protected on this device…");
                co_await resume_background();const auto result=saveborne::recover_profile_snapshot(directory,payload->value);co_await ui;if(stop_recovery())co_return;
                if(result.code==0){preview=JsonObject::Parse(result.json);break;}
                if(result.code!=80){finish_recovery_ui(recovery_error(result.code));show_error(L"Backup could not be opened",recovery_error(result.code));co_return;}
                payload.reset();notice=recovery_error(80);
            }
            PasswordBox key;key.Header(box_value(L"Original recovery key (optional)"));key.MaxLength(256);
            InfoBar error;error.Severity(InfoBarSeverity::Error);error.IsOpen(false);error.IsClosable(false);
            StackPanel form;form.Spacing(12);form.MinWidth(400);form.Children().Append(error);form.Children().Append(label(notice.c_str(),14));form.Children().Append(key);
            ContentDialog credentials;credentials.XamlRoot(window_.Content().XamlRoot());credentials.Title(box_value(L"Unlock backup"));credentials.Content(form);credentials.PrimaryButtonText(L"Check backup");credentials.CloseButtonText(L"Cancel");
            const auto submission=std::make_shared<std::unique_ptr<SensitivePeerRequest>>();
            const auto checked=std::make_shared<JsonObject>();
            credentials.PrimaryButtonClick([this,key,snapshot,checksum,archive_digest,submission,checked,error](auto const&,ContentDialogButtonClickEventArgs const& args) {
                JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"preview"));request.Insert(L"snapshot",JsonValue::CreateStringValue(snapshot.wstring()));request.Insert(L"checksum",JsonValue::CreateStringValue(checksum.wstring()));
                request.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
                if(!archive_digest.empty())request.Insert(L"archive_digest",JsonValue::CreateStringValue(archive_digest));
                request.Insert(L"recovery_key",JsonValue::CreateStringValue(key.Password()));
                auto pending=std::make_unique<SensitivePeerRequest>();pending->value=to_string(request.Stringify());key.Password(L"");request.Remove(L"recovery_key");
                check_recovery_credentials(args,submission,checked,std::move(pending),error,key);
            });
            const auto answer=co_await credentials.ShowAsync();if(stop_recovery())co_return;key.Password(L"");
            if(answer!=ContentDialogResult::Primary || !*submission){finish_recovery_ui(L"Recovery cancelled. Downloaded copies were retained.");co_return;}
            payload=std::move(*submission);preview=*checked;break;
        }
        cloud_progress_.Visibility(Visibility::Collapsed);
        if(preview.GetNamedArray(L"pending").Size()) {
            finish_recovery_ui(L"Review interrupted recovery before opening another backup.");
            review_interrupted_recovery();
            co_return;
        }
        const auto ids=std::make_shared<JsonArray>();
        for(;;) {
        StackPanel rows;rows.Spacing(12);std::vector<std::pair<std::wstring,CheckBox>> choices;
        const auto setup=std::make_shared<std::vector<JsonObject>>();
        ContentDialog confirm;confirm.XamlRoot(window_.Content().XamlRoot());
        const auto weak_dialog=winrt::make_weak(confirm);
        auto selected_count=std::make_shared<unsigned>(0);
        rows.Children().Append(label((std::wstring(preview.GetNamedString(L"device"))+L" · "+saveborne::backup_time_caption(preview.GetNamedString(L"created_at"))).c_str(),14));
        rows.Children().Append(label(L"Close games and emulators first. Current saves are kept for rollback. Review each destination before restoring.",13));
        const auto recovery_rows=preview.GetNamedArray(L"rows");const auto groups=preview.GetNamedArray(L"groups",JsonArray());std::set<std::wstring> shown;
        for(const auto& item:recovery_rows){
            const auto row=item.GetObject();const std::wstring id(row.GetNamedString(L"id"));if(shown.contains(id))continue;
            std::vector<std::wstring> members{id};bool complete_stores=false;
            for(const auto& value:groups){const auto group=value.GetObject();if(group.GetNamedString(L"kind")!=L"wiicompiled-stores-v1")continue;std::vector<std::wstring> group_ids;for(const auto& member:group.GetNamedArray(L"targets"))group_ids.emplace_back(member.GetString());if(std::find(group_ids.begin(),group_ids.end(),id)!=group_ids.end()){members=std::move(group_ids);complete_stores=true;break;}}
            if(!game_id.empty() && std::find(members.begin(),members.end(),game_id)==members.end())continue;
            bool mapped=true;StackPanel entry;entry.Spacing(4);std::vector<JsonObject> destinations;
            for(const auto& member:members){shown.insert(member);bool found=false;for(const auto& candidate:recovery_rows){const auto value=candidate.GetObject();if(value.GetNamedString(L"id")==member){found=true;destinations.push_back(value);mapped=mapped && value.GetNamedBoolean(L"mapped");break;}}if(!found)mapped=false;}
            CheckBox select;select.Content(box_value(std::wstring(row.GetNamedString(L"name"))+(complete_stores?L" · complete save + NAND":L"")));select.IsEnabled(mapped);select.IsChecked(mapped && !game_id.empty());entry.Children().Append(select);
            if(mapped){
                if(!game_id.empty())++*selected_count;
                select.Checked([weak_dialog,selected_count](auto const&,auto const&){++*selected_count;if(auto dialog=weak_dialog.get())dialog.IsPrimaryButtonEnabled(true);});
                select.Unchecked([weak_dialog,selected_count](auto const&,auto const&){if(*selected_count)--*selected_count;if(auto dialog=weak_dialog.get())dialog.IsPrimaryButtonEnabled(*selected_count>0);});
            }
            const bool suggested=complete_stores && !mapped && destinations.size()==2 &&
                std::all_of(destinations.begin(),destinations.end(),[](auto const& item){
                    return !recovery_folder_hint(item).empty();
                });
            if(suggested)entry.Children().Append(label(L"Found a local WiiCompiled installation. Review both folders before restoring.",13));
            else if(complete_stores && !mapped)entry.Children().Append(label(L"Choose the riivolution save folder and the NAND folder used by this installation.",13));
            for(const auto& destination:destinations){
                const auto count=static_cast<std::uint64_t>(destination.GetNamedNumber(L"file_count"));
                const auto bytes=static_cast<std::uint64_t>(destination.GetNamedNumber(L"file_bytes"));
                auto details=std::to_wstring(count)+(count==1?L" file · ":L" files · ")+saveborne::storage_size(bytes);
                if(complete_stores)details=(destination.GetNamedString(L"id")==L"dolphin:retrorewind"?L"Game saves · ":L"NAND · ")+details;
                entry.Children().Append(label(details.c_str(),13));
                const auto modified=destination.GetNamedValue(L"source_modified_unix",nullptr);
                if(modified && modified.ValueType()==Windows::Data::Json::JsonValueType::Number){
                    const auto caption=saveborne::save_modified_caption(modified.GetNumber());
                    if(!caption.empty())entry.Children().Append(label((L"Last file change · "+caption).c_str(),12));
                }
                entry.Children().Append(label(destination.GetNamedString(destination.GetNamedBoolean(L"mapped")?L"path":L"status").c_str(),12));
            }
            if(complete_stores)entry.Children().Append(label(L"Both complete directories will be replaced together, including all subfolders. Current directories are retained for rollback.",13));
            if(!destinations.empty() && std::all_of(destinations.begin(),destinations.end(),[](auto const& value){return value.GetNamedBoolean(L"can_setup",false);})) {
                Button choose;choose.Content(box_value(mapped?L"Edit save setup…":suggested?L"Review both folders…":complete_stores?L"Choose both save locations…":L"Choose save location…"));
                choose.Click([setup,destinations,weak_dialog](auto const&,auto const&){*setup=destinations;if(auto dialog=weak_dialog.get())dialog.Hide();});entry.Children().Append(choose);
            }
            rows.Children().Append(entry);
            if(mapped)for(const auto& member:members)choices.emplace_back(member,select);
        }
        if(shown.empty()){
            finish_recovery_ui(L"No matching saves in this backup.");
            show_error(L"No matching saves",L"Open Backup history and choose another backup for this game.");co_return;
        }
        ScrollViewer list;list.Content(rows);list.MaxHeight(420);
        confirm.Title(box_value(game_id.empty()?L"Review save destinations":L"Review restore"));confirm.Content(list);
        confirm.PrimaryButtonText(game_id.empty()?L"Restore selected games":L"Restore save");confirm.IsPrimaryButtonEnabled(*selected_count>0);confirm.CloseButtonText(L"Cancel");confirm.DefaultButton(ContentDialogButton::Close);
        confirm.PrimaryButtonClick([choices,ids](auto const&,ContentDialogButtonClickEventArgs const& args){ids->Clear();for(const auto& [id,check]:choices)if(check.IsChecked() && check.IsChecked().Value())ids->Append(JsonValue::CreateStringValue(id));if(ids->Size()==0)args.Cancel(true);});
        const auto answer=co_await confirm.ShowAsync();if(stop_recovery())co_return;
        if(!setup->empty()) {
            StackPanel fields;fields.Spacing(12);fields.MinWidth(360);fields.Children().Append(label(L"Choose where this game saves on this device. Existing saves are not changed by saving these locations. A fresh restore review follows.",14));
            std::vector<std::pair<std::wstring,TextBox>> paths;std::vector<std::function<bool()>> destination_checks;std::vector<TextBox::TextChanged_revoker> future_name_changes;
            for(const auto& destination:*setup) {
                const std::wstring id(destination.GetNamedString(L"id"));const bool folder=destination.GetNamedString(L"kind")==L"DIR";
                const bool pair=setup->size()==2 && folder && (id==L"dolphin:retrorewind" || id==L"saveborne-companion:dolphin:retrorewind:nand");
                const auto title=pair?std::wstring(id==L"dolphin:retrorewind"?L"Game saves (riivolution)":L"NAND (includes VR)"):
                    std::wstring(destination.GetNamedString(L"name"))+(folder?L" · save folder":L" · save file");
                TextBox field;field.Header(box_value(title));field.PlaceholderText(folder?L"Local save folder":L"Full local save filename");
                if(destination.GetNamedBoolean(L"mapped"))field.Text(destination.GetNamedString(L"path"));
                else if(pair)field.Text(recovery_folder_hint(destination));
                if(pair){field.TextWrapping(TextWrapping::Wrap);field.MaxHeight(96);}
                Button browse;browse.Content(box_value(L"Browse…"));browse.Click([this,field,folder](auto const&,auto const&){browse_recovery_destination(field,folder);});
                fields.Children().Append(field);fields.Children().Append(browse);paths.emplace_back(id,field);
                Expander future;future.Header(box_value(folder?L"Save folder does not exist yet":L"Save file does not exist yet"));future.HorizontalAlignment(HorizontalAlignment::Stretch);future.HorizontalContentAlignment(HorizontalAlignment::Stretch);
                StackPanel choice;choice.Spacing(8);choice.Padding(Thickness{12,8,12,12});TextBox name;name.Header(box_value(folder?L"New save folder name":L"New save filename"));name.MaxLength(180);if(!field.Text().empty())name.Text(std::filesystem::path(std::wstring(field.Text())).filename().wstring());
                const auto parent=std::make_shared<std::filesystem::path>();TextBlock note=label(L"",12);Button containing;containing.Content(box_value(L"Choose containing folder…"));
                containing.Click([this,field,name,note,parent](auto const&,auto const&){browse_future_recovery_destination(field,name,note,parent);});future_name_changes.push_back(name.TextChanged(auto_revoke,[field,name,note,parent](auto const&,auto const&){update_future_recovery_destination(field,name,note,parent);}));
                choice.Children().Append(name);choice.Children().Append(containing);choice.Children().Append(note);choice.Children().Append(label(L"Nothing is created by choosing or saving this location. Only a confirmed restore can create the save and its missing folders.",12));future.Content(choice);if(destination.GetNamedBoolean(L"can_create_missing",false))fields.Children().Append(future);
                destination_checks.push_back([future,field,name,note,parent]{return !future.IsExpanded() || update_future_recovery_destination(field,name,note,parent);});
            }
            fields.Children().Append(label(L"Use the game's actual save location, not its ROM or installation folder. You can enter a full future path; supported missing folders are created only after the restore is confirmed. Switch save layouts must already exist and match the local user.",12));
            TextBox writer;writer.Header(box_value(L"Game or emulator program (optional)"));writer.PlaceholderText(L"For unrecognized source ports or custom programs");
            Button writer_browse;writer_browse.Content(box_value(L"Choose program…"));writer_browse.Click([this,writer](auto const&,auto const&){browse_recovery_destination(writer,false,true);});
            fields.Children().Append(writer);fields.Children().Append(writer_browse);fields.Children().Append(label(L"Saveborne checks that this program is closed before restoring. Existing process checks are kept; this does not configure a launch or run the program.",12));
            InfoBar error;error.Severity(InfoBarSeverity::Warning);error.IsOpen(false);error.IsClosable(false);fields.Children().Append(error);
            ScrollViewer setup_scroll;setup_scroll.Content(fields);setup_scroll.MaxHeight(420);
            ContentDialog configure;configure.XamlRoot(window_.Content().XamlRoot());configure.Title(box_value(setup->size()>1?L"Set up complete save stores":L"Set up save location"));configure.Content(setup_scroll);configure.PrimaryButtonText(L"Save locations");configure.CloseButtonText(L"Back");configure.DefaultButton(ContentDialogButton::Close);
            const auto destinations=std::make_shared<JsonObject>();
            configure.PrimaryButtonClick([paths,destination_checks,destinations,error](auto const&,ContentDialogButtonClickEventArgs const& args){
                for(const auto& valid:destination_checks)if(!valid()){error.Message(L"Choose the containing folder and enter a valid save name, or collapse the new-location option and enter the full path above.");error.IsOpen(true);args.Cancel(true);return;}
                *destinations=JsonObject();for(const auto& [id,field]:paths){if(field.Text().empty()){error.Message(L"Choose a local location for every save store.");error.IsOpen(true);args.Cancel(true);return;}destinations->Insert(id,JsonValue::CreateStringValue(field.Text()));}
            });
            const auto configuration_answer=co_await configure.ShowAsync();if(stop_recovery())co_return;
            if(configuration_answer!=ContentDialogResult::Primary)continue;
            auto registration=JsonObject::Parse(to_hstring(payload->value));registration.Insert(L"action",JsonValue::CreateStringValue(L"register_locations"));registration.Insert(L"confirmed",JsonValue::CreateBooleanValue(true));registration.Insert(L"expected",preview.GetNamedValue(L"expected"));registration.Insert(L"destinations",*destinations);
            if(!writer.Text().empty()){JsonObject writers;for(const auto& destination:*setup){const auto id=destination.GetNamedString(L"id");if(!std::wstring_view(id).starts_with(L"saveborne-companion:")){writers.Insert(id,JsonValue::CreateStringValue(writer.Text()));break;}}registration.Insert(L"writers",writers);}
            SensitivePeerRequest registration_bytes;registration_bytes.value=to_string(registration.Stringify());registration.Remove(L"recovery_key");
            cloud_status_.Text(L"Validating local save locations…");co_await resume_background();const auto registered=saveborne::recover_profile_snapshot(directory,registration_bytes.value);co_await ui;if(stop_recovery())co_return;
            if(registered.code) {
                ContentDialog failed;failed.XamlRoot(window_.Content().XamlRoot());failed.Title(box_value(L"Locations were not saved"));failed.Content(box_value(recovery_error(registered.code)));failed.CloseButtonText(L"Back");co_await failed.ShowAsync();if(stop_recovery())co_return;
            }else {record_event(L"Recovery save locations registered; no saves restored.");inventory_refresh_pending_=true;}
            // Both success and a stale-plan failure require a fresh authenticated
            // preview. No destination paths are ever passed to the restore action.
            co_await resume_background();const auto refreshed=saveborne::recover_profile_snapshot(directory,payload->value);co_await ui;if(stop_recovery())co_return;
            if(refreshed.code){finish_recovery_ui(recovery_error(refreshed.code));show_error(L"Backup review needs attention",recovery_error(refreshed.code));co_return;}
            preview=JsonObject::Parse(refreshed.json);continue;
        }
        if(answer!=ContentDialogResult::Primary){finish_recovery_ui(L"Recovery cancelled. Saves unchanged; downloaded backup retained.");co_return;}
        break;
        }
        auto request=JsonObject::Parse(to_hstring(payload->value));request.Insert(L"action",JsonValue::CreateStringValue(L"restore"));request.Insert(L"confirmed",JsonValue::CreateBooleanValue(true));request.Insert(L"expected",preview.GetNamedValue(L"expected"));request.Insert(L"ids",*ids);
        SecureZeroMemory(payload->value.data(),payload->value.size());payload->value=to_string(request.Stringify());request.Remove(L"recovery_key");
        cloud_status_.Text(L"Staging verified saves and restoring with rollback protection…");cloud_progress_.Visibility(Visibility::Visible);
        co_await resume_background();const auto result=saveborne::commit_profile_recovery(directory,payload->value);payload.reset();co_await ui;if(stop_recovery())co_return;
        if(result.code){finish_recovery_ui(recovery_error(result.code));show_error(L"Restore needs attention",recovery_error(result.code));co_return;}
        // A pre-restore overview can still be waiting on the UI thread.
        const auto receipt=JsonObject::Parse(result.json);
        last_restore_sequence_=static_cast<std::uint64_t>(receipt.GetNamedNumber(L"sequence",0));
        for(const auto& item:*ids){
            const std::wstring target(item.GetString());
            if(target.starts_with(L"saveborne-companion:"))continue;
            game_cloud_status_sequence_.erase(target);
            restored_games_.insert(target);
            const auto game=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& row){return row.id==target;});
            const auto name=game!=library_data_.end()?game->name:std::wstring(L"Game");
            record_event(name+L" · Restored on this device. Cloud sync has not been verified.",target);
        }
        inventory_refresh_pending_=true;
        finish_recovery_ui(L"Restored on this device. Previous saves were kept. Cloud sync has not been verified.");
    }catch(...) {finish_recovery_ui(L"Recovery interrupted. Backups and recovery files were retained.");show_error(L"Recovery interrupted",L"The operation could not complete. Keep the downloaded backup and any retained recovery files; open recovery again before retrying an interrupted restore.");}
}
void finish_recovery_ui(std::wstring const& notice) {
    if(closing_ || quit_requested_){profile_job_busy_=false;return;}
    finish_profile_job();cloud_progress_.IsIndeterminate(false);cloud_progress_.Visibility(Visibility::Collapsed);cloud_status_.Text(notice);update_cloud_controls();
    if(inventory_refresh_pending_ && !target_busy_){inventory_refresh_pending_=false;start_target_import({},TargetReadMode::Windows);}
}
