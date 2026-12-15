// Native cloud setup over the existing protected workers. No startup networking.
static std::wstring cloud_error(std::uint32_t code) {
    switch(code) {
    case 5:return L"Protected settings changed. Refresh cloud settings before retrying. Completed remote work may already exist; do not create a replacement vault.";
    case 6:return L"Saveborne was busy during this operation. Retry synchronization.";
    case 11:return L"Close the game or emulator, then retry synchronization. Existing saves and backups were kept.";
    case 40:return L"Sign in to this Google account using this build's app registration first.";
    case 41:return L"This build's Google app registration is missing or invalid.";
    case 42:return L"Open Cloud and choose Reconnect Google Drive. Sign in with the account that owns this vault and grant Drive access.";
    case 43:return L"Google did not grant the required Drive permission.";
    case 44:return L"Google Drive could not be reached. Check the connection and retry.";
    case 46:return L"Cloud history changed or could not be verified. No saves were applied. Refresh and review the existing vault.";
    case 47:return L"The remote result is uncertain. List vaults again and resume the existing prepared entry rather than creating another.";
    case 48:return L"Cloud operation stopped. Prepared records and any completed remote work were retained.";
    case 49:return L"The selected account, vault or request is no longer valid. List vaults again.";
    case 50:return L"The system browser could not be opened for Google sign-in.";
    case 51:return L"Google sign-in timed out. Start sign-in again when ready.";
    case 52:return L"Refresh Cloud and retry setup with this version. Existing vault keys and backups are retained.";
    case 53:return L"Cloud work could not be checkpointed safely. Existing jobs and remote data were retained.";
    case 54:return L"The upload session expired. Its durable job was retained for safe retry.";
    case 55:return L"The cloud version could not be chosen safely: conflicting versions or a changed revision check need review. Existing local and cloud backups were kept. Automatic retry cannot choose a conflict winner.";
    case 56:return L"This game has no verified backup in the selected Saveborne vault yet. Local saves were kept.";
    case 112:return L"That selected backup version is no longer available for this game. Refresh its cloud versions and choose again. Existing saves and backups were kept.";
    case 100:return L"This recovery key could not authenticate the vault history. Existing keys and backups were kept.";
    case 101:return L"A parent backup revision is missing from this vault. Existing history was kept; no save was replaced.";
    case 102:return L"Drive did not return a previously verified revision after retrying. Existing history and backups were kept. Retry the history check later.";
    case 103:return L"The returned history belongs to a different vault identity. No backup or key was changed.";
    case 104:return L"The backup's paired-store layout differs from existing vault history. Both versions were kept for compatibility review.";
    case 105:return L"The snapshot does not match its authenticated revision. The backup was retained and no saves were applied.";
    case 106:case 107:return L"Vault revision metadata could not be validated. Existing history was kept; no saves were applied.";
    case 108:return L"Vault history exceeds this preview's validation limit. Existing backups and history were kept.";
    case 109:return L"Drive's history listing did not stabilize after retrying. Existing backups and saved history were kept. Wait a moment, then retry synchronization.";
    case 140:return L"Google storage is full. Free up space in your Google account, then retry. Changing the Saveborne upload budget will not free Google storage.";
    case 110:return L"The selected vault's upload budget is reached. Your local backup and existing cloud backups were kept. Increase the budget in Cloud to continue uploading.";
    case 130:return L"The local save or setup changed after capture. The backup was kept. Close the game, check its save location, then choose Synchronize now to compare the current save with the cloud.";
    case 111:return L"The local save or its configuration changed during synchronization. Backups were kept; synchronization was not acknowledged. Close the game and retry.";
    default:return profile_job_error(code);
    }
}
struct CloudUiProgress : std::enable_shared_from_this<CloudUiProgress> {
    weak_ref<App> app;Microsoft::UI::Dispatching::DispatcherQueue queue{nullptr};
    std::mutex mutex;bool queued=false;std::uint32_t stage=0;std::uint64_t bytes=0,total=0,generation=0;
    std::wstring target;ULONGLONG last_queued=0;bool retry_notice=false;
};
static std::wstring game_cloud_progress_text(std::uint32_t stage,std::uint64_t bytes,std::uint64_t total){
    return saveborne::transfer_progress_text(stage,bytes,total);
}
void set_game_cloud_status(std::wstring_view id,std::wstring text,unsigned severity=0,std::optional<saveborne::TransferMeter> meter={}){
    if(id.empty())return;for(auto& game:library_data_)if(game.id==id){restored_games_.erase(game.id);game_cloud_status_sequence_[game.id]=cloud_profile_sequence_;game.status=std::move(text);game.severity=severity;game.transfer=std::move(meter);
        if(!game.transfer && !smart_sync_running_)tray_last_=L"Last action: "+game.status+L" - "+game.name;
        repaint_game_statuses();break;}
}
bool accept_recorded_launch_status(const std::wstring& id,std::uint64_t sequence){
    const auto held=game_cloud_status_sequence_.find(id);if(held==game_cloud_status_sequence_.end())return true;
    if(sequence<=held->second)return false;game_cloud_status_sequence_.erase(held);return true;
}
void update_cloud_controls() {
    if(closing_)return;
    if(!cloud_refresh_) return;
    const bool registered=cloud_registration_ && cloud_registration_->code==0;
    const bool idle=saveborne::cloud_local_refresh_available(demo_mode,!profile_mode_,cloud_busy_,cloud_loading_) && !smart_sync_running_;
    cloud_refresh_.IsEnabled(idle);cloud_sign_in_.IsEnabled(idle);
    cloud_accounts_.IsEnabled(idle);cloud_vaults_.IsEnabled(idle);cloud_routes_.IsEnabled(idle);
    const auto account_index=cloud_accounts_.SelectedIndex();
    const bool account=account_index>=0 && cloud_account_rows_ && static_cast<std::uint32_t>(account_index)<cloud_account_rows_.Size()
        && cloud_account_rows_.GetObjectAt(account_index).GetNamedString(L"client_id")==cloud_client_id_;
    const bool online=idle && registered && cloud_profile_open_ && cloud_key_ready_ && account;
    cloud_list_.IsEnabled(online);cloud_create_.IsEnabled(online);cloud_more_.IsEnabled(online && cloud_next_offset_>=0);
    const auto index=cloud_vaults_.SelectedIndex();const bool item=online && cloud_vault_rows_ && index>=0 && static_cast<std::uint32_t>(index)<cloud_vault_rows_.Size();
    const bool prepared=item && cloud_vault_rows_.GetObjectAt(index).GetNamedString(L"status")==L"prepared";
    cloud_select_.IsEnabled(item && !prepared);cloud_resume_.IsEnabled(prepared);
    bool route_ready=false;const auto route_index=cloud_routes_.SelectedIndex();
    if(cloud_route_note_) {
        if(cloud_route_rows_ && route_index>=0 && static_cast<std::uint32_t>(route_index)<cloud_route_rows_.Size()) {
            const auto route=cloud_route_rows_.GetObjectAt(route_index);
            if(route.GetNamedBoolean(L"matches_current_key")) cloud_route_note_.Text(L"Cached history: "+std::to_wstring(static_cast<std::uint64_t>(route.GetNamedNumber(L"cached_revisions")))+L" revisions · Pending uploads: "+std::to_wstring(static_cast<std::uint64_t>(route.GetNamedNumber(L"pending_uploads")))+L" · Pending publications: "+std::to_wstring(static_cast<std::uint64_t>(route.GetNamedNumber(L"pending_publications"))));
            else cloud_route_note_.Text(L"This retained route uses a different recovery key. Its history and transfers remain held.");
        } else cloud_route_note_.Text(L"No saved vault route selected. Local metadata does not establish a current cloud connection.");
    }
    if(cloud_profile_open_ && registered && cloud_key_ready_ && cloud_route_rows_ && route_index>=0 && static_cast<std::uint32_t>(route_index)<cloud_route_rows_.Size()) {
        const auto route=cloud_route_rows_.GetObjectAt(route_index);
        for(const auto& row:cloud_account_rows_) {const auto saved=row.GetObject();if(saved.GetNamedString(L"account_identity")==route.GetNamedString(L"account_identity") && saved.GetNamedString(L"client_id")==cloud_client_id_) route_ready=route.GetNamedBoolean(L"matches_current_key");}
    }
    cloud_history_.IsEnabled(idle && route_ready);cloud_cancel_button_.IsEnabled(cloud_busy_ && static_cast<bool>(cloud_cancel_));cloud_cancel_button_.Visibility(cloud_busy_?Visibility::Visible:Visibility::Collapsed);
    if(cloud_budget_change_){
        const bool selected=cloud_profile_open_ && cloud_route_rows_ && route_index>=0 && static_cast<std::uint32_t>(route_index)<cloud_route_rows_.Size();
        cloud_budget_change_.IsEnabled(idle && selected);
        cloud_budget_note_.Text(L"Upload budget: choose a vault first");
        if(selected){const auto budget=cloud_route_rows_.GetObjectAt(route_index).GetNamedValue(L"storage_budget_bytes");
            if(budget.ValueType()==Windows::Data::Json::JsonValueType::Number){const auto mib=static_cast<std::uint64_t>(budget.GetNumber())/1048576;cloud_budget_note_.Text(L"Upload budget: "+(mib%1024==0?std::to_wstring(mib/1024)+L" GiB":std::to_wstring(mib)+L" MiB"));}
            else cloud_budget_note_.Text(L"Upload budget: no limit");
        }
        if(cloud_budget_used_){
            const bool fresh=selected && cloud_budget_used_bytes_ && cloud_budget_usage_route_==cloud_route_rows_.GetObjectAt(route_index).GetNamedString(L"id");
            cloud_budget_used_.Text(fresh?saveborne::storage_size(*cloud_budget_used_bytes_)+L" used":L"Usage not checked");cloud_budget_bar_.Visibility(Visibility::Collapsed);
            ToolTipService::SetToolTip(cloud_budget_used_,box_value(fresh?std::to_wstring(*cloud_budget_used_bytes_)+L" bytes in this vault":L"Refresh storage to read the selected vault"));
            if(fresh){const auto limit=cloud_route_rows_.GetObjectAt(route_index).GetNamedValue(L"storage_budget_bytes");if(limit.ValueType()==Windows::Data::Json::JsonValueType::Number){cloud_budget_bar_.Value(std::min(100.0,100.0*static_cast<double>(*cloud_budget_used_bytes_)/limit.GetNumber()));cloud_budget_bar_.Visibility(Visibility::Visible);}}
        }
    }
    if(cloud_usage_){
        cloud_usage_.Text(L"No verified vault data");cloud_inventory_.Text(L"Choose your Saveborne vault to view its backups.");
        if(cloud_route_rows_ && route_index>=0 && static_cast<std::uint32_t>(route_index)<cloud_route_rows_.Size()){
            const auto route=cloud_route_rows_.GetObjectAt(route_index);if(route.GetNamedBoolean(L"matches_current_key") && route.HasKey(L"vault")){
                const auto vault=route.GetNamedObject(L"vault");const auto bytes=static_cast<std::uint64_t>(vault.GetNamedNumber(L"backup_bytes"));
                cloud_usage_.Text(saveborne::storage_size(bytes));
                ToolTipService::SetToolTip(cloud_usage_,box_value(std::to_wstring(bytes)+L" bytes in unique verified snapshots"));
                cloud_inventory_.Text(std::to_wstring(vault.GetNamedArray(L"games").Size())+L" games with backups · "+std::to_wstring(static_cast<std::uint64_t>(vault.GetNamedNumber(L"snapshots")))+L" encrypted snapshots · "+std::to_wstring(static_cast<std::uint64_t>(route.GetNamedNumber(L"cached_revisions")))+L" revisions");
            }
        }
    }
    const auto step=saveborne::cloud_setup_step(cloud_loading_,cloud_profile_open_,registered,account,cloud_key_ready_,route_ready);
    using Step=saveborne::CloudSetupStep;
    const wchar_t* action=step==Step::loading?L"Loading settings…":step==Step::device?L"Set up this device":step==Step::registration?L"Google sign-in setup needed":step==Step::account?L"Connect Google account":step==Step::recovery?L"Vault key needs attention":step==Step::storage?L"Choose save storage…":L"Back up a game…";
    cloud_sign_in_.Content(box_value(action));cloud_sign_in_.Visibility(step==Step::backup?Visibility::Collapsed:Visibility::Visible);if(cloud_backup_action_){cloud_backup_action_.Visibility(step==Step::backup?Visibility::Visible:Visibility::Collapsed);cloud_backup_action_.IsEnabled(idle && route_ready);}
    if(smart_sync_login_){
        smart_sync_login_.Visibility(smart_sync_login_matches()?Visibility::Visible:Visibility::Collapsed);
        smart_sync_login_.IsEnabled(idle && !profile_job_busy_ && registered);
    }
    if(cloud_reconnect_){
        const bool saved_route=cloud_route_rows_ && route_index>=0 && static_cast<std::uint32_t>(route_index)<cloud_route_rows_.Size();
        cloud_reconnect_.Visibility(cloud_profile_open_ && registered && (saved_route || account)?Visibility::Visible:Visibility::Collapsed);
        cloud_reconnect_.IsEnabled(idle);
    }
    const bool checked_route=route_ready && cloud_route_rows_ && route_index>=0 && cloud_route_rows_.GetObjectAt(route_index).GetNamedString(L"id")==cloud_verified_route_;
    cloud_badge_.Text(cloud_busy_?L"Working…":step==Step::loading?L"Checking…":step==Step::backup?(checked_route?L"Connected":L"Storage selected"):account?L"Account saved":L"Not connected");
    cloud_provider_note_.Text(step==Step::backup?L"Saveborne vault selected":L"Securely back up your game saves.");
}
bool note_cloud_history_check(const std::wstring& checked){
    if(closing_ || checked.empty())return false;
    const auto index=cloud_routes_.SelectedIndex();
    if(index<0 || cloud_route_rows_.GetObjectAt(index).GetNamedString(L"id")!=checked)return false;
    cloud_verified_route_=checked;
    SYSTEMTIME now{};GetLocalTime(&now);wchar_t text[100]{};swprintf_s(text,L"Last successful cloud check: %04u-%02u-%02u %02u:%02u:%02u",now.wYear,now.wMonth,now.wDay,now.wHour,now.wMinute,now.wSecond);cloud_last_check_.Text(text);return true;}
fire_and_forget change_cloud_budget(){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || profile_job_busy_ || !cloud_budget_change_.IsEnabled())co_return;
    try{
        const auto index=cloud_routes_.SelectedIndex();if(index<0)co_return;
        const auto value=cloud_route_rows_.GetObjectAt(index).GetNamedValue(L"storage_budget_bytes");
        const std::uint64_t current=value.ValueType()==Windows::Data::Json::JsonValueType::Number?static_cast<std::uint64_t>(value.GetNumber()):0;
        std::vector<std::uint64_t> limits{0,1073741824ULL,2147483648ULL,5368709120ULL,10737418240ULL,21474836480ULL,53687091200ULL,107374182400ULL};
        if(std::find(limits.begin(),limits.end(),current)==limits.end())limits.push_back(current);
        ComboBox choices;choices.Header(box_value(L"Upload budget for this vault"));choices.HorizontalAlignment(HorizontalAlignment::Stretch);
        for(const auto limit:limits)choices.Items().Append(box_value(limit?(limit%1073741824==0?std::to_wstring(limit/1073741824)+L" GiB":std::to_wstring(limit/1048576)+L" MiB"):L"No limit"));
        choices.SelectedIndex(static_cast<int>(std::find(limits.begin(),limits.end(),current)-limits.begin()));
        StackPanel form;form.Spacing(12);form.Children().Append(choices);form.Children().Append(label(L"This device checks the vault's file usage before uploading. Reaching the limit pauses new uploads and keeps every existing backup. Files uploaded by another device at the same time may exceed this limit.",14));
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Cloud upload budget"));dialog.Content(form);dialog.PrimaryButtonText(L"Save budget");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);
        const auto answer=co_await dialog.ShowAsync();if(closing_)co_return;
        if(answer==ContentDialogResult::Primary){const auto limit=limits.at(choices.SelectedIndex());co_await run_cloud_action(L"budget",{}, {},limit?std::optional<std::uint64_t>(limit):std::nullopt);}
    }catch(...){if(!closing_)show_error(L"Budget could not be saved",L"Refresh Cloud settings and retry. Existing backups were kept.");}
}
fire_and_forget check_saveborne_vault(){const auto lifetime=get_strong();if(closing_)co_return;co_await refresh_cloud_settings();if(closing_)co_return;if(!cloud_history_.IsEnabled()){cloud_status_.Text(L"Connect your Google account and choose its Saveborne vault first.");co_return;}co_await run_cloud_action(L"history");}
void open_saveborne_vault(){if(closing_)return;try{const auto index=cloud_routes_.SelectedIndex();if(index<0){show_error(L"Choose save storage",L"Select your Saveborne vault first.");return;}const std::wstring id(cloud_route_rows_.GetObjectAt(index).GetNamedString(L"vault_identity"));if(id.empty() || !std::all_of(id.begin(),id.end(),[](wchar_t c){return (c>=L'a'&&c<=L'z')||(c>=L'A'&&c<=L'Z')||(c>=L'0'&&c<=L'9')||c==L'_'||c==L'-';}))throw_hresult(E_INVALIDARG);const auto url=L"https://drive.google.com/drive/folders/"+id;if(reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",url.c_str(),nullptr,nullptr,SW_SHOWNORMAL))<=32)throw_hresult(E_FAIL);}catch(...){show_error(L"Could not open Drive",L"The selected vault could not be opened in your browser.");}}
struct VaultRecoveryPicker{ContentDialog dialog;TextBox search;ListView choices;std::shared_ptr<std::vector<std::pair<LibraryGame,std::wstring>>> rows;std::shared_ptr<std::vector<unsigned>> visible;};
VaultRecoveryPicker vault_recovery_picker(std::vector<std::pair<LibraryGame,std::wstring>> entries){
    const auto rows=std::make_shared<std::vector<std::pair<LibraryGame,std::wstring>>>(std::move(entries));const auto visible=std::make_shared<std::vector<unsigned>>();
    TextBox search;search.PlaceholderText(L"Search games");search.HorizontalAlignment(HorizontalAlignment::Stretch);
    const double viewport=(std::clamp)(static_cast<double>(window_.Content().XamlRoot().Size().Height)-260.0,128.0,320.0);
    ListView choices;choices.SelectionMode(ListViewSelectionMode::Single);choices.HorizontalContentAlignment(HorizontalAlignment::Stretch);choices.MaxHeight(viewport);
    Style item_style{xaml_typename<ListViewItem>()};item_style.Setters().Append(Setter{FrameworkElement::HeightProperty(),box_value(64.0)});item_style.Setters().Append(Setter{Control::HorizontalContentAlignmentProperty(),box_value(HorizontalAlignment::Stretch)});choices.ItemContainerStyle(item_style);
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Recover saves"));dialog.PrimaryButtonText(L"Download and review");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);dialog.IsPrimaryButtonEnabled(false);
    const auto weak_choices=winrt::make_weak(choices);const auto weak_dialog=winrt::make_weak(dialog);
    const auto fill=[rows,visible,weak_choices,weak_dialog,viewport](std::wstring query){const auto choices=weak_choices.get();const auto dialog=weak_dialog.get();if(!choices || !dialog)return;visible->clear();choices.Items().Clear();for(unsigned i=0;i<rows->size();++i){const auto& [game,note]=rows->at(i);if(!query.empty() && FindStringOrdinal(FIND_FROMSTART,game.name.c_str(),static_cast<int>(game.name.size()),query.c_str(),static_cast<int>(query.size()),TRUE)<0)continue;visible->push_back(i);StackPanel row;row.Spacing(3);auto title=label(game.name.c_str(),15);title.TextWrapping(TextWrapping::NoWrap);title.TextTrimming(TextTrimming::CharacterEllipsis);row.Children().Append(title);auto detail=label(note.c_str(),12);detail.TextWrapping(TextWrapping::NoWrap);detail.TextTrimming(TextTrimming::CharacterEllipsis);row.Children().Append(detail);MenuFlyout details;MenuFlyoutSubItem properties;properties.Text(L"Properties");MenuFlyoutItem identity;identity.Text(L"Target: "+game.id);identity.IsEnabled(false);properties.Items().Append(identity);details.Items().Append(properties);row.ContextFlyout(details);choices.Items().Append(row);}choices.Height((std::min)(viewport,(std::max)(64.0,64.0*visible->size())));choices.SelectedIndex(-1);dialog.IsPrimaryButtonEnabled(false);};
    search.TextChanged([fill](auto const& sender,auto const&){fill(std::wstring(sender.template as<TextBox>().Text()));});choices.SelectionChanged([weak_dialog](auto const& sender,auto const&){if(const auto dialog=weak_dialog.get())dialog.IsPrimaryButtonEnabled(sender.template as<ListView>().SelectedIndex()>=0);});fill(L"");
    StackPanel form;form.Spacing(12);form.MinWidth(400);form.MaxWidth(560);form.Children().Append(label(L"Choose a game to download and review. Current saves are retained before any restore.",14));form.Children().Append(search);form.Children().Append(choices);dialog.Content(form);
    return {dialog,search,choices,rows,visible};
}
bool vault_recovery_picker_open_=false;
fire_and_forget recover_saveborne_vault(){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || profile_job_busy_ || demo_mode || vault_recovery_picker_open_)co_return;
    vault_recovery_picker_open_=true;struct ReleasePicker{bool& flag;~ReleasePicker(){flag=false;}} release_picker{vault_recovery_picker_open_};try{
    co_await refresh_cloud_settings();if(closing_)co_return;if(!cloud_history_.IsEnabled()){show_cloud_vault_settings();cloud_status_.Text(L"Connect Google Drive and choose the Saveborne vault you want to recover.");co_return;}
    co_await run_cloud_action(L"history");if(closing_ || !cloud_last_action_ok_)co_return;
    const auto index=cloud_routes_.SelectedIndex();if(index<0)co_return;
    const auto route_id=cloud_route_rows_.GetObjectAt(index).GetNamedString(L"id");
    const auto games=cloud_route_rows_.GetObjectAt(index).GetNamedObject(L"vault").GetNamedArray(L"games");
    if(games.Size()==0){show_error(L"No Saveborne backups yet",L"This vault has no verified game snapshots. Back up a game to this vault first, or select another Saveborne vault.");co_return;}
    using namespace Windows::Data::Json;std::map<std::wstring,std::wstring> cached_names;
    if(games.Size()<=5000){
        JsonArray names;for(const auto& item:games)names.Append(item.GetObject().GetNamedValue(L"target_id"));JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"labels"));request.Insert(L"ids",names);
        const auto directory=profile_directory();const auto bytes=to_string(request.Stringify());const apartment_context ui;
        co_await resume_background();const auto result=saveborne::profile_media(directory,bytes);co_await ui;if(closing_)co_return;
        if(result.code==0)for(const auto& item:JsonObject::Parse(result.json).GetNamedArray(L"labels")){const auto row=item.GetObject();cached_names.emplace(row.GetNamedString(L"id"),row.GetNamedString(L"name"));}
        std::set<std::wstring> missing_platforms;for(const auto& item:games){const std::wstring id(item.GetObject().GetNamedString(L"target_id"));if(cached_names.contains(id) && cached_names.at(id)!=id)continue;const auto platform=id.starts_with(L"ppsspp:")?L"psp":id.starts_with(L"rpcs3:")?L"ps3":id.starts_with(L"vita3k:")?L"vita":(id.starts_with(L"ps4:") || id.starts_with(L"shadps4:"))?L"ps4":id.starts_with(L"ps5:")?L"ps5":id.starts_with(L"cemu:")?L"wii-u":id.starts_with(L"dolphin-wii:")?L"wii":id.starts_with(L"lichii:04")?L"switch-2":(id.starts_with(L"lichii:01") || id.starts_with(L"ryujinx:01") || id.starts_with(L"yuzu:01") || id.starts_with(L"suyu:01"))?L"switch":L"";if(*platform)missing_platforms.insert(platform);}
        if(!missing_platforms.empty()){
            cloud_status_.Text(L"Loading game names for this device…");JsonObject refresh;refresh.Insert(L"action",JsonValue::CreateStringValue(L"refresh_titles"));JsonArray platforms;for(const auto& platform:missing_platforms)platforms.Append(JsonValue::CreateStringValue(platform));refresh.Insert(L"platforms",platforms);const auto refresh_bytes=to_string(refresh.Stringify());
            co_await resume_background();const auto refreshed=saveborne::profile_media(directory,refresh_bytes);
            const auto resolved=saveborne::profile_media(directory,bytes);co_await ui;if(closing_)co_return;
            if(resolved.code==0)for(const auto& item:JsonObject::Parse(resolved.json).GetNamedArray(L"labels")){const auto row=item.GetObject();cached_names[std::wstring(row.GetNamedString(L"id"))]=row.GetNamedString(L"name");}
            if(refreshed.code)record_event(L"Some game names could not be refreshed. Existing catalog and backups were kept.");
        }
    }
    const auto same_route=[this,route_id]{const auto selected=cloud_routes_.SelectedIndex();return selected>=0 && cloud_route_rows_.GetObjectAt(selected).GetNamedString(L"id")==route_id;};
    if(!same_route()){cloud_status_.Text(L"The selected vault changed. Open recovery again for that vault.");co_return;}
    std::vector<std::pair<LibraryGame,std::wstring>> entries;
    for(const auto& item:games){const auto saved=item.GetObject();LibraryGame game;game.has_save=false;game.id=saved.GetNamedString(L"target_id");const auto cached=cached_names.find(game.id);game.name=cached==cached_names.end()?game.id:cached->second;for(const auto& local:library_data_)if(local.id==game.id){const auto resolved=game.name;game=local;if(game.name==game.id || game.name.starts_with(L"Wii U ") || game.name.starts_with(L"Wii title "))game.name=resolved;break;}if(game.name==game.id)game.name=game.id.starts_with(L"cemu:")?L"Unknown Wii U game":game.id.starts_with(L"dolphin-wii:")?L"Unknown Wii game":L"Unknown game";game.steam_recovery_route.clear();game.review_route=route_id;entries.emplace_back(game,saved.GetNamedBoolean(L"conflicting_versions")?L"Conflict needs review":L"Backup recorded: "+saveborne::backup_time_caption(saved.GetNamedString(L"created_at")));}
    std::stable_sort(entries.begin(),entries.end(),[](auto const& left,auto const& right){return CompareStringOrdinal(left.first.name.c_str(),-1,right.first.name.c_str(),-1,TRUE)==CSTR_LESS_THAN;});
    const auto picker=vault_recovery_picker(std::move(entries));const auto dialog=picker.dialog;const auto choices=picker.choices;const auto rows=picker.rows;const auto visible=picker.visible;
    const auto answer=co_await dialog.ShowAsync();if(closing_)co_return;
    if(answer==ContentDialogResult::Primary && choices.SelectedIndex()>=0){if(same_route())download_game_cloud_backup(rows->at(visible->at(choices.SelectedIndex())).first);else cloud_status_.Text(L"The selected vault changed. Open recovery again to review it.");}
    }catch(...){if(!closing_)show_error(L"Vault recovery unavailable",L"Could not read the selected Saveborne vault. Refresh its history and retry. Existing backups and saves were kept.");}
}
ScrollViewer build_cloud(bool high_contrast) {
    StackPanel page;page.Padding(Thickness{36,28,36,28});page.Spacing(20);page.HorizontalAlignment(HorizontalAlignment::Stretch);
    Grid heading;ColumnDefinition title;title.Width(GridLength{1,GridUnitType::Star});heading.ColumnDefinitions().Append(title);ColumnDefinition state;state.Width(GridLength{1,GridUnitType::Auto});heading.ColumnDefinitions().Append(state);
    heading.Children().Append(label(L"Cloud",28));cloud_badge_=label(L"Not connected",13);cloud_badge_.VerticalAlignment(VerticalAlignment::Center);Grid::SetColumn(cloud_badge_,1);heading.Children().Append(cloud_badge_);page.Children().Append(heading);
    page.Children().Append(label(L"Keep your game saves available across your devices.",14));
    Border card;card.Padding(Thickness{22,20,22,20});card.CornerRadius(CornerRadius{8,8,8,8});if(!high_contrast)card.Background(surface(45,45,45));
    StackPanel provider;provider.Spacing(12);card.Child(provider);page.Children().Append(card);
    StackPanel brand;brand.Orientation(Orientation::Horizontal);brand.Spacing(12);FontIcon icon;icon.Glyph(L"\xE753");icon.FontSize(30);brand.Children().Append(icon);StackPanel identity;identity.Spacing(4);identity.Children().Append(label(L"Google Drive",20));cloud_provider_note_=label(L"Securely back up your game saves.",13);identity.Children().Append(cloud_provider_note_);brand.Children().Append(identity);provider.Children().Append(brand);
    StackPanel section;section.Spacing(16);StackPanel overview,storage_page,vault_page;for(const auto& pane:{overview,storage_page,vault_page}){pane.Spacing(16);section.Children().Append(pane);}page.Children().Append(section);
    const auto panel=[high_contrast](const wchar_t* title,StackPanel& content){Border card;card.Padding(Thickness{20,18,20,18});card.CornerRadius(CornerRadius{8,8,8,8});if(!high_contrast)card.Background(surface(39,39,39));content.Spacing(10);content.Children().Append(label(title,16));card.Child(content);return card;};
    Grid cards;cards.ColumnSpacing(12);cards.RowSpacing(12);for(int i=0;i<3;++i){ColumnDefinition col;col.Width(GridLength{1,GridUnitType::Star});cards.ColumnDefinitions().Append(col);RowDefinition row;row.Height(GridLength{1,GridUnitType::Auto});cards.RowDefinitions().Append(row);}overview.Children().Append(cards);
    StackPanel account;auto account_card=panel(L"Google storage",account);cards.Children().Append(account_card);cloud_quota_note_=label(L"Not checked",24);account.Children().Append(cloud_quota_note_);cloud_quota_detail_=label(L"Account usage across Google services.",13);account.Children().Append(cloud_quota_detail_);cloud_quota_bar_=ProgressBar();cloud_quota_bar_.Minimum(0);cloud_quota_bar_.Maximum(100);cloud_quota_bar_.Visibility(Visibility::Collapsed);Automation::AutomationProperties::SetName(cloud_quota_bar_,L"Google account storage used");account.Children().Append(cloud_quota_bar_);Button refresh_storage;refresh_storage.Content(box_value(L"Refresh storage"));refresh_storage.Click([this](auto const&,auto const&){open_cloud_page();});account.Children().Append(refresh_storage);
    StackPanel budget;auto budget_card=panel(L"Storage budget",budget);cards.Children().Append(budget_card);cloud_budget_used_=label(L"Usage not checked",24);budget.Children().Append(cloud_budget_used_);cloud_budget_note_=label(L"Upload budget: choose a vault first",14);budget.Children().Append(cloud_budget_note_);cloud_budget_bar_=ProgressBar();cloud_budget_bar_.Minimum(0);cloud_budget_bar_.Maximum(100);cloud_budget_bar_.Visibility(Visibility::Collapsed);Automation::AutomationProperties::SetName(cloud_budget_bar_,L"Selected Saveborne vault budget used");budget.Children().Append(cloud_budget_bar_);budget.Children().Append(label(L"All app-visible files in this vault, including history metadata and unfinished uploads. Pauses new uploads when full; keeps existing backups.",13));cloud_budget_change_=Button();cloud_budget_change_.Content(box_value(L"Change budget…"));cloud_budget_change_.Click([this](auto const&,auto const&){change_cloud_budget();});budget.Children().Append(cloud_budget_change_);
    StackPanel sync;auto sync_card=panel(L"Synchronization",sync);cards.Children().Append(sync_card);sync.Children().Append(label(L"Game synchronization",24));cloud_last_check_=label(L"Cloud history not checked this session",13);sync.Children().Append(cloud_last_check_);sync.Children().Append(label(L"SmartSync checks all enabled saves. Configured Steam launches also sync before and after play.",13));Button check_history;check_history.Content(box_value(L"Refresh history"));check_history.Click([this](auto const&,auto const&){check_saveborne_vault();});sync.Children().Append(check_history);cloud_backup_action_=Button();cloud_backup_action_.Content(box_value(L"Back up a game…"));cloud_backup_action_.Click([this](auto const&,auto const&){continue_cloud_setup();});sync.Children().Append(cloud_backup_action_);
    cloud_smart_sync_=Button();cloud_smart_sync_.Content(box_value(L"SmartSync · Sync all games"));cloud_smart_sync_.Click([this](auto const&,auto const&){smart_sync_all_games();});sync.Children().Append(cloud_smart_sync_);
    cloud_smart_sync_stop_=Button();cloud_smart_sync_stop_.Content(box_value(L"Stop after this game"));cloud_smart_sync_stop_.Visibility(Visibility::Collapsed);cloud_smart_sync_stop_.Click([this](auto const&,auto const&){smart_sync_stop_requested_=true;});sync.Children().Append(cloud_smart_sync_stop_);
    cloud_smart_sync_status_=label(L"",13);cloud_smart_sync_status_.Visibility(Visibility::Collapsed);sync.Children().Append(cloud_smart_sync_status_);cloud_smart_sync_progress_=ProgressBar();cloud_smart_sync_progress_.Visibility(Visibility::Collapsed);Automation::AutomationProperties::SetName(cloud_smart_sync_progress_,L"SmartSync games checked");sync.Children().Append(cloud_smart_sync_progress_);
    cloud_sign_in_=Button();cloud_sign_in_.Content(box_value(L"Connect Google account"));cloud_sign_in_.HorizontalAlignment(HorizontalAlignment::Stretch);cloud_sign_in_.Style(Application::Current().Resources().Lookup(box_value(L"AccentButtonStyle")).as<Style>());cloud_sign_in_.Click([this](auto const&,auto const&){continue_cloud_setup();});provider.Children().Append(cloud_sign_in_);
    cloud_reconnect_=Button();cloud_reconnect_.Content(box_value(L"Reconnect Google Drive"));
    cloud_reconnect_.Click([this](auto const&,auto const&){run_cloud_action(L"reconnect");});
    provider.Children().Append(cloud_reconnect_);
    provider.Children().Append(label(L"Your saves are encrypted before they are uploaded.",13));
    StackPanel operation;operation.Spacing(8);operation.Children().Append(label(L"Cloud operation status",14));cloud_status_=label(demo_mode?L"Sample mode: cloud operations are disabled.":L"Reading this device's cloud settings…",14);operation.Children().Append(cloud_status_);cloud_progress_=ProgressBar();cloud_progress_.Minimum(0);cloud_progress_.Maximum(100);cloud_progress_.Visibility(Visibility::Collapsed);Automation::AutomationProperties::SetName(cloud_progress_,L"Current cloud operation progress");operation.Children().Append(cloud_progress_);
    cloud_cancel_button_=Button();cloud_cancel_button_.Content(box_value(L"Stop operation"));cloud_cancel_button_.Visibility(Visibility::Collapsed);cloud_cancel_button_.IsEnabled(false);cloud_cancel_button_.Click([this](auto const&,auto const&){if(smart_sync_running_)smart_sync_stop_requested_=true;if(cloud_cancel_){saveborne_cloud_cancel_request(cloud_cancel_.get());cloud_status_.Text(L"Stopping after the current safe checkpoint…");}});operation.Children().Append(cloud_cancel_button_);page.Children().InsertAt(3,operation);
    StackPanel storage;auto storage_card=panel(L"Verified backup history",storage);cloud_usage_=label(L"No vault selected",30);storage.Children().Append(cloud_usage_);cloud_inventory_=label(L"Choose your Saveborne vault to view its backups.",14);storage.Children().Append(cloud_inventory_);storage.Children().Append(label(L"Unique encrypted snapshots in verified history. Excludes history metadata and unfinished uploads, which are counted by the storage budget above.",13));
    Button check;check.Content(box_value(L"Refresh cloud history"));check.Click([this](auto const&,auto const&){check_saveborne_vault();});storage.Children().Append(check);Button drive;drive.Content(box_value(L"Open vault in Google Drive"));drive.Click([this](auto const&,auto const&){open_saveborne_vault();});storage.Children().Append(drive);storage_page.Children().Append(storage_card);
    StackPanel protection;auto protection_card=panel(L"Encryption & recovery",protection);vault_page.Children().Append(protection_card);
    cloud_key_note_=label(L"Checking vault protection…",14);protection.Children().Append(cloud_key_note_);
    CommandBar recovery_commands;recovery_commands.DefaultLabelPosition(CommandBarDefaultLabelPosition::Right);recovery_commands.HorizontalAlignment(HorizontalAlignment::Left);
    AppBarButton recover;recover.Label(L"Recover saves");recover.Icon(SymbolIcon(Symbol::Download));recover.Click([this](auto const&,auto const&){recover_saveborne_vault();});recovery_commands.PrimaryCommands().Append(recover);
    AppBarButton local;local.Label(L"Open local backup");local.Icon(SymbolIcon(Symbol::OpenFile));local.Click([this](auto const&,auto const&){start_drive_recovery(true);});recovery_commands.PrimaryCommands().Append(local);
    protection.Children().Append(recovery_commands);
    Button interrupted;interrupted.Content(box_value(L"Finish interrupted recovery"));
    interrupted.Click([this](auto const&,auto const&){review_interrupted_recovery();});
    protection.Children().Append(interrupted);
    cloud_advanced_=Expander();cloud_advanced_.Header(box_value(L"Advanced cloud settings"));cloud_advanced_.HorizontalAlignment(HorizontalAlignment::Stretch);cloud_advanced_.HorizontalContentAlignment(HorizontalAlignment::Stretch);
    StackPanel form;form.Spacing(12);form.Padding(Thickness{16,12,16,16});cloud_advanced_.Content(form);vault_page.Children().Append(cloud_advanced_);
    cloud_registration_note_=label(L"Checking Google sign-in registration locally…",13);form.Children().Append(cloud_registration_note_);
    cloud_refresh_=Button();cloud_refresh_.Content(box_value(L"Refresh local settings"));cloud_refresh_.Click([this](auto const&,auto const&){refresh_cloud_settings();});form.Children().Append(cloud_refresh_);
    Button add_account;add_account.Content(box_value(L"Add Google account…"));add_account.Click([this](auto const&,auto const&){connect_cloud_account();});form.Children().Append(add_account);
    cloud_accounts_=ComboBox();cloud_accounts_.Header(box_value(L"Google account"));cloud_accounts_.HorizontalAlignment(HorizontalAlignment::Stretch);cloud_accounts_.SelectionChanged([this](auto const&,auto const&){cloud_vaults_.Items().Clear();cloud_vault_rows_=Windows::Data::Json::JsonArray();cloud_next_offset_=-1;update_cloud_controls();});form.Children().Append(cloud_accounts_);
    StackPanel vault_actions;vault_actions.Orientation(Orientation::Horizontal);vault_actions.Spacing(8);
    cloud_list_=Button();cloud_list_.Content(box_value(L"Find save vaults"));cloud_list_.Click([this](auto const&,auto const&){run_cloud_action(L"list");});vault_actions.Children().Append(cloud_list_);
    cloud_more_=Button();cloud_more_.Content(box_value(L"Load more"));cloud_more_.Click([this](auto const&,auto const&){run_cloud_action(L"more");});vault_actions.Children().Append(cloud_more_);
    cloud_create_=Button();cloud_create_.Content(box_value(L"Create a new vault…"));cloud_create_.Click([this](auto const&,auto const&){run_cloud_action(L"create");});vault_actions.Children().Append(cloud_create_);form.Children().Append(vault_actions);
    cloud_vaults_=ComboBox();cloud_vaults_.Header(box_value(L"Saveborne vault in My Drive"));cloud_vaults_.HorizontalAlignment(HorizontalAlignment::Stretch);cloud_vaults_.SelectionChanged([this](auto const&,auto const&){update_cloud_controls();});form.Children().Append(cloud_vaults_);
    StackPanel choose;choose.Orientation(Orientation::Horizontal);choose.Spacing(8);cloud_select_=Button();cloud_select_.Content(box_value(L"Use selected vault…"));cloud_select_.Click([this](auto const&,auto const&){run_cloud_action(L"select");});choose.Children().Append(cloud_select_);cloud_resume_=Button();cloud_resume_.Content(box_value(L"Resume prepared vault…"));cloud_resume_.Click([this](auto const&,auto const&){run_cloud_action(L"resume");});choose.Children().Append(cloud_resume_);form.Children().Append(choose);
    cloud_routes_=ComboBox();cloud_routes_.Header(box_value(L"Saved storage connections"));cloud_routes_.HorizontalAlignment(HorizontalAlignment::Stretch);cloud_routes_.SelectionChanged([this](auto const&,auto const&){update_cloud_controls();});form.Children().Append(cloud_routes_);
    cloud_route_note_=label(L"",13);form.Children().Append(cloud_route_note_);
    cloud_history_=Button();cloud_history_.Content(box_value(L"Check cloud history"));cloud_history_.Click([this](auto const&,auto const&){run_cloud_action(L"history");});form.Children().Append(cloud_history_);
    ScrollViewer scroll;scroll.Content(page);scroll.HorizontalContentAlignment(HorizontalAlignment::Stretch);scroll.SizeChanged([page,cards,budget_card,sync_card](auto const&,const SizeChangedEventArgs& size){const auto width=std::max(0.0,static_cast<double>(size.NewSize().Width));page.Width(width);const bool wide=width>=1050;for(unsigned i=1;i<3;++i)cards.ColumnDefinitions().GetAt(i).Width(GridLength{wide?1.0:0.0,GridUnitType::Star});Grid::SetColumn(budget_card,wide?1:0);Grid::SetRow(budget_card,wide?0:1);Grid::SetColumn(sync_card,wide?2:0);Grid::SetRow(sync_card,wide?0:2);});return scroll;
}
void show_cloud_vault_settings(){if(closing_)return;cloud_advanced_.IsExpanded(true);cloud_advanced_.StartBringIntoView();}
fire_and_forget connect_cloud_account(){const auto lifetime=get_strong();if(closing_)co_return;co_await refresh_cloud_settings();if(closing_)co_return;if(!cloud_registration_ || cloud_registration_->code!=0){show_error(L"Google sign-in unavailable",L"This build could not load its Google desktop registration. Use the newest Saveborne build; your profile and backups were kept.");co_return;}run_cloud_action(L"sign_in");}
fire_and_forget continue_cloud_setup(){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || cloud_loading_ || demo_mode)co_return;
    try{
    if(profile_job_busy_){cloud_status_.Text(L"Another Saveborne task is finishing. Try this action again when it completes.");co_return;}
    co_await refresh_cloud_settings();if(closing_)co_return;
    if(!cloud_profile_open_){if(workspace_state_==WorkspaceState::MissingProfile)set_up_saveborne();else show_error(L"Set up this device",L"Open Settings and review Saveborne setup on this device. Existing saves and keys are retained.");co_return;}
    if(!cloud_key_valid_){show_error(L"Recovery protection needs attention",profile_job_error(8));co_return;}
    if(!cloud_registration_ || cloud_registration_->code!=0){connect_cloud_account();co_return;}
    const auto index=cloud_accounts_.SelectedIndex();
    if(index<0 || !cloud_account_rows_ || cloud_account_rows_.GetObjectAt(index).GetNamedString(L"client_id")!=cloud_client_id_){run_cloud_action(L"sign_in");co_return;}
    if(cloud_routes_.SelectedIndex()<0){co_await choose_cloud_storage();co_return;}
    if(!cloud_history_.IsEnabled()){show_cloud_vault_settings();cloud_status_.Text(L"Choose a vault for this account and recovery key in Advanced cloud settings.");co_return;}
    std::vector<LibraryGame> games;ComboBox choices;choices.HorizontalAlignment(HorizontalAlignment::Stretch);
    for(const auto& game:library_data_)if(game.enabled && !game.path.empty()){games.push_back(game);choices.Items().Append(box_value(game.name));}
    if(games.empty()){show_error(L"No games available",L"Discover or add your save locations under Games first.");co_return;}
    choices.SelectedIndex(0);ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Back up a game to Google Drive"));dialog.Content(choices);dialog.PrimaryButtonText(L"Back up to cloud");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);
    const auto answer=co_await dialog.ShowAsync();if(closing_)co_return;
    if(answer==ContentDialogResult::Primary && choices.SelectedIndex()>=0)back_up_game(games.at(choices.SelectedIndex()),true);
    }catch(...){if(!closing_)show_error(L"Cloud setup unavailable",L"Cloud setup could not continue. Existing account settings, recovery keys and backups were retained. Reopen Cloud and retry.");}
}
Windows::Data::Json::JsonArray cloud_launch_rows_{nullptr};
Windows::Foundation::IAsyncAction refresh_cloud_settings(std::wstring preferred={},std::wstring notice={}) {
    const auto lifetime=get_strong();if(closing_ || demo_mode || cloud_busy_) co_return;
    if(cloud_loading_){const apartment_context ui;while(cloud_loading_ && !closing_){co_await resume_after(std::chrono::milliseconds(25));co_await ui;}co_return;}
    if(!profile_mode_) {cloud_profile_open_=false;cloud_status_.Text(L"Legacy configuration review is read-only. Import your settings from Games, or reopen Saveborne normally.");update_cloud_controls();co_return;}
    try {
        cloud_loading_=true;cloud_profile_open_=false;update_cloud_controls();cloud_status_.Text(L"Reading protected cloud settings locally…");
        if(preferred.empty() && cloud_account_rows_ && cloud_accounts_.SelectedIndex()>=0) preferred=cloud_account_rows_.GetObjectAt(cloud_accounts_.SelectedIndex()).GetNamedString(L"account_identity");
        std::wstring module(32768,L'\0');const auto length=GetModuleFileNameW(nullptr,module.data(),static_cast<DWORD>(module.size()));if(length==0 || length>=module.size()) throw_hresult(E_FAIL);module.resize(length);
        const auto app_file=std::filesystem::path(module).parent_path()/L"Saveborne.Google.json";const auto local_registration=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"GoogleApp"/L"Saveborne.Google.json";const auto profile=profile_directory();const apartment_context ui;
        co_await resume_background();const auto overview=saveborne::profile_cloud_overview(profile);auto registration=saveborne::read_google_application_registration(app_file);if(registration->code==96)registration=saveborne::read_google_application_registration(local_registration);co_await ui;
        cloud_loading_=false;if(closing_)co_return;cloud_registration_=std::move(registration);cloud_client_id_.clear();
        const bool registered=cloud_registration_->code==0;
        if(registered) cloud_client_id_=Windows::Data::Json::JsonObject::Parse(cloud_registration_->metadata).GetNamedString(L"client_id");
        cloud_registration_note_.Text(registered?L"This build has a Google app registration. Sign-in uses your system browser; tokens stay in the protected profile.":L"Google Drive needs a desktop app registration. See Google Drive in BUILD.md on GitHub, then restart Saveborne.");
        cloud_accounts_.Items().Clear();cloud_routes_.Items().Clear();cloud_account_rows_=Windows::Data::Json::JsonArray();cloud_route_rows_=Windows::Data::Json::JsonArray();
        if(overview.code!=0) {cloud_key_ready_=false;cloud_key_valid_=false;cloud_status_.Text(overview.code==23?L"Set up this device or import previous settings from Games first.":profile_job_error(overview.code));update_cloud_controls();co_return;}
        const auto value=Windows::Data::Json::JsonObject::Parse(overview.json);cloud_profile_sequence_=static_cast<std::uint64_t>(value.GetNamedNumber(L"profile_sequence"));cloud_profile_open_=true;cloud_key_valid_=value.GetNamedBoolean(L"recovery_key_valid");cloud_key_ready_=cloud_key_valid_;
        cloud_key_note_.Text(cloud_key_ready_?L"Vault encryption is protected on this device. Pair another device to connect it securely.":L"This device cannot open its protected vault key. Existing backups are retained.");
        cloud_launch_rows_=value.GetNamedArray(L"launch_status");
        cloud_account_rows_=value.GetNamedArray(L"accounts");int selected=-1;
        for(std::uint32_t index=0;index<cloud_account_rows_.Size();++index) {
            const auto account=cloud_account_rows_.GetObjectAt(index);const bool matches=account.GetNamedString(L"client_id")==cloud_client_id_;
            cloud_accounts_.Items().Append(box_value(L"Google Drive · "+account.GetNamedString(L"account_identity")+(matches?L"":L" · different app registration")));
            if(account.GetNamedString(L"account_identity")==preferred && matches) selected=static_cast<int>(index);else if(selected<0 && matches) selected=static_cast<int>(index);
        }
        cloud_accounts_.SelectedIndex(selected>=0?selected:cloud_account_rows_.Size()?0:-1);
        update_library_vault(value);
        cloud_route_rows_=value.GetNamedArray(L"routes");int selected_route=-1;
        for(std::uint32_t index=0;index<cloud_route_rows_.Size();++index) {
            const auto route=cloud_route_rows_.GetObjectAt(index);const auto suffix=route.GetNamedBoolean(L"matches_current_key")?(route.GetNamedBoolean(L"selected")?L" · selected":L" · retained"):L" · different recovery key";
            cloud_routes_.Items().Append(box_value(route.GetNamedString(L"provider")+L" · "+route.GetNamedString(L"vault_identity")+suffix));if(route.GetNamedBoolean(L"selected")) selected_route=static_cast<int>(index);
        }
        cloud_routes_.SelectedIndex(selected_route>=0?selected_route:cloud_route_rows_.Size()?0:-1);
        cloud_status_.Text(!notice.empty()?notice:value.GetNamedBoolean(L"legacy_cloud_configured") && cloud_account_rows_.Size()==0?L"Connect your Google account to start cloud backup on this device.":L"Local cloud settings loaded. No online account or vault check has run.");update_cloud_controls();
    } catch(...) {cloud_loading_=false;cloud_profile_open_=false;if(closing_)co_return;cloud_status_.Text(L"Cloud settings could not be read safely. Existing configuration and keys were retained.");update_cloud_controls();}
}
void present_cloud_setup(const std::wstring& json,bool append) {
    const auto value=Windows::Data::Json::JsonObject::Parse(json);const auto setup=value.GetNamedObject(L"setup");
    const auto index=cloud_accounts_.SelectedIndex();if(index<0 || setup.GetNamedString(L"account_identity")!=cloud_account_rows_.GetObjectAt(index).GetNamedString(L"account_identity")) return;
    if(!append) {cloud_vaults_.Items().Clear();cloud_vault_rows_=Windows::Data::Json::JsonArray();}
    for(const auto& row:setup.GetNamedArray(L"items")) {
        const auto item=row.GetObject();cloud_vault_rows_.Append(item);cloud_vaults_.Items().Append(box_value(item.GetNamedString(L"name")+L" · "+item.GetNamedString(L"status")));
    }
    const auto next=setup.GetNamedValue(L"next_offset");cloud_next_offset_=next.ValueType()==Windows::Data::Json::JsonValueType::Number?static_cast<int>(next.GetNumber()):-1;
    if(cloud_vault_rows_.Size()) cloud_vaults_.SelectedIndex(0);
}
struct CloudVersionPicker {
    ContentDialog dialog;ListView choices;Button previous,next,local;
    Windows::Data::Json::JsonArray rows;
    std::shared_ptr<int> direction=std::make_shared<int>(0);
    unsigned offset=0,total=0;
};
CloudVersionPicker cloud_version_picker(LibraryGame const& game,Windows::Data::Json::JsonObject const& review){
    CloudVersionPicker picker;picker.rows=review.GetNamedArray(L"versions");picker.offset=static_cast<unsigned>(review.GetNamedNumber(L"offset"));picker.total=static_cast<unsigned>(review.GetNamedNumber(L"total"));
    if(review.GetNamedString(L"target_id")!=game.review_id() || picker.offset>picker.total || picker.rows.Size()>32 || picker.rows.Size()>picker.total-picker.offset)throw_hresult(E_INVALIDARG);
    picker.dialog.XamlRoot(window_.Content().XamlRoot());picker.dialog.Title(box_value(game.name));picker.dialog.PrimaryButtonText(game.has_save?L"Use this cloud save…":L"Review location…");if(game.has_save)picker.dialog.SecondaryButtonText(L"Review download…");picker.dialog.CloseButtonText(L"Cancel");picker.dialog.DefaultButton(ContentDialogButton::Close);picker.dialog.IsPrimaryButtonEnabled(false);picker.dialog.IsSecondaryButtonEnabled(false);
    StackPanel content;content.Spacing(12);content.MinWidth(360);content.MaxWidth(560);content.Children().Append(label(L"Choose which save to use",20));content.Children().Append(label(game.has_save?L"Use this device's current progress, or select a cloud version. Using a cloud save requires confirmation and keeps the current local save as a backup. Review download opens the backup without applying it. Previous cloud copies are retained.":L"Choose a backup to download and check its save location on this device. You can choose a new folder. Nothing is restored until you confirm.",14));
    if(!game.steam_recovery_route.empty())content.Children().Append(label(L"Showing the vault used by this game's Steam shortcut.",13));
    if(!game.review_channel.empty()){
        content.Children().Append(label(L"Possible Wii channel backup",16));
        content.Children().Append(label(L"The game and region code match this disc. The publisher could not be verified. Check the game and destination before restoring.",14));
    }
    picker.local.Content(box_value(L"Use this device's save…"));const auto expected=review.GetNamedObject(L"expected_heads",nullptr);picker.local.IsEnabled(game.enabled && !game.path.empty() && expected && expected.Size()>0);if(game.has_save)content.Children().Append(picker.local);content.Children().Append(label(L"Cloud backups",16));
    picker.choices.SelectionMode(ListViewSelectionMode::Single);picker.choices.MaxHeight(300);picker.choices.ItemContainerTransitions(nullptr);Automation::AutomationProperties::SetName(picker.choices,L"Cloud backup versions");
    for(const auto& item:picker.rows){const auto row=item.GetObject();const std::wstring id(row.GetNamedString(L"revision_id"));if(id.size()!=64 || !std::all_of(id.begin(),id.end(),[](wchar_t c){return(c>=L'0'&&c<=L'9')||(c>=L'a'&&c<=L'f');}))throw_hresult(E_INVALIDARG);StackPanel entry;entry.Spacing(3);entry.Children().Append(label((L"Recorded: "+saveborne::backup_time_caption(row.GetNamedString(L"created_at"))).c_str(),15));const auto bytes=static_cast<std::uint64_t>(row.GetNamedNumber(L"encrypted_bytes"));entry.Children().Append(label(((row.GetNamedBoolean(L"current_branch")?std::wstring(L"Current branch"):std::wstring(L"Earlier backup"))+(row.GetNamedBoolean(L"this_device")?L" · This device":L" · Another device")+L" · "+std::to_wstring((bytes+1023)/1024)+L" KiB encrypted").c_str(),12));picker.choices.Items().Append(entry);}
    picker.choices.SelectedIndex(-1);content.Children().Append(picker.choices);
    StackPanel pages;pages.Orientation(Orientation::Horizontal);pages.Spacing(10);picker.previous.Content(box_value(L"Previous"));picker.previous.IsEnabled(picker.offset>0);picker.next.Content(box_value(L"Next"));picker.next.IsEnabled(picker.offset+picker.rows.Size()<picker.total);pages.Children().Append(picker.previous);pages.Children().Append(label((std::to_wstring(picker.offset+1)+L"–"+std::to_wstring(picker.offset+picker.rows.Size())+L" of "+std::to_wstring(picker.total)).c_str(),13));pages.Children().Append(picker.next);content.Children().Append(pages);picker.dialog.Content(content);
    const auto weak=winrt::make_weak(picker.dialog);const bool usable=!game.has_save || (game.enabled && !game.path.empty() && expected && expected.Size()>0);picker.choices.SelectionChanged([weak,usable,has_save=game.has_save](auto const& sender,auto const&){if(const auto dialog=weak.get()){const bool selected=sender.template as<ListView>().SelectedIndex()>=0;dialog.IsPrimaryButtonEnabled(selected && usable);dialog.IsSecondaryButtonEnabled(selected && has_save);}});
    if(saveborne::highlight_first_cloud_save(review,game.has_save,!game.review_channel.empty())){
        picker.choices.SelectedIndex(0);
        picker.dialog.IsPrimaryButtonEnabled(true);
    }
    picker.local.Click([weak,direction=picker.direction](auto const&,auto const&){*direction=2;if(const auto dialog=weak.get())dialog.Hide();});
    picker.previous.Click([weak,direction=picker.direction](auto const&,auto const&){*direction=-1;if(const auto dialog=weak.get())dialog.Hide();});picker.next.Click([weak,direction=picker.direction](auto const&,auto const&){*direction=1;if(const auto dialog=weak.get())dialog.Hide();});return picker;
}
Windows::Foundation::IAsyncAction probe_cloud_version_picker(LibraryGame game,int& stage){
    using namespace Windows::Data::Json;const apartment_context ui;JsonObject review;review.Insert(L"target_id",JsonValue::CreateStringValue(game.id));review.Insert(L"offset",JsonValue::CreateNumberValue(0));review.Insert(L"total",JsonValue::CreateNumberValue(2));JsonArray rows;
    for(const wchar_t digit:{L'1',L'2'}){JsonObject row;row.Insert(L"revision_id",JsonValue::CreateStringValue(std::wstring(64,digit)));row.Insert(L"created_at",JsonValue::CreateStringValue(L"2026-12-01T00:00:00Z"));row.Insert(L"encrypted_bytes",JsonValue::CreateNumberValue(1024));row.Insert(L"current_branch",JsonValue::CreateBooleanValue(true));row.Insert(L"this_device",JsonValue::CreateBooleanValue(digit==L'1'));rows.Append(row);}review.Insert(L"versions",rows);
    stage=46;auto unbound=cloud_version_picker(game,review);unbound.choices.SelectedIndex(0);if(unbound.dialog.IsPrimaryButtonEnabled() || !unbound.dialog.IsSecondaryButtonEnabled())throw_hresult(E_FAIL);
    game.path=L"synthetic-fixture";JsonObject authorized_heads;JsonArray authorized_ids;authorized_ids.Append(JsonValue::CreateStringValue(std::wstring(64,L'1')));authorized_heads.Insert(game.id,authorized_ids);review.Insert(L"expected_heads",authorized_heads);
    auto picker=cloud_version_picker(game,review);if(picker.dialog.DefaultButton()!=ContentDialogButton::Close || picker.dialog.IsPrimaryButtonEnabled() || picker.choices.SelectedIndex()!=-1 || picker.next.IsEnabled() || picker.previous.IsEnabled())throw_hresult(E_FAIL);
    stage=47;const auto showing=picker.dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;picker.choices.SelectedIndex(1);picker.dialog.UpdateLayout();const auto primary=find_fixture_button(picker.dialog,L"Use this cloud save…");if(!primary || !picker.dialog.IsPrimaryButtonEnabled() || !picker.dialog.IsSecondaryButtonEnabled()){picker.dialog.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(primary).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await showing!=ContentDialogResult::Primary || picker.rows.GetObjectAt(picker.choices.SelectedIndex()).GetNamedString(L"revision_id")!=std::wstring(64,L'2'))throw_hresult(E_FAIL);
    stage=48;auto download=cloud_version_picker(game,review);const auto downloading=download.dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;download.choices.SelectedIndex(0);download.dialog.UpdateLayout();const auto secondary=find_fixture_button(download.dialog,L"Review download…");if(!secondary || !download.dialog.IsSecondaryButtonEnabled()){download.dialog.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(secondary).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await downloading!=ContentDialogResult::Secondary || download.rows.GetObjectAt(download.choices.SelectedIndex()).GetNamedString(L"revision_id")!=std::wstring(64,L'1'))throw_hresult(E_FAIL);
    stage=49;review.SetNamedValue(L"total",JsonValue::CreateNumberValue(33));JsonArray page;for(unsigned i=0;i<32;++i)page.Append(rows.GetAt(i%2));review.SetNamedValue(L"versions",page);auto paged=cloud_version_picker(game,review);const auto next=paged.dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;if(!paged.next.IsEnabled() || paged.previous.IsEnabled() || paged.choices.SelectedIndex()!=-1){paged.dialog.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(paged.next).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await next!=ContentDialogResult::None || *paged.direction!=1)throw_hresult(E_FAIL);
    stage=50;review.SetNamedValue(L"offset",JsonValue::CreateNumberValue(32));JsonArray last;last.Append(rows.GetAt(0));review.SetNamedValue(L"versions",last);auto cancelled=cloud_version_picker(game,review);const auto ending=cancelled.dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;const auto close=find_fixture_button(cancelled.dialog,L"Cancel");if(!close || !cancelled.previous.IsEnabled() || cancelled.next.IsEnabled() || cancelled.dialog.IsPrimaryButtonEnabled()){cancelled.dialog.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(close).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await ending!=ContentDialogResult::None || *cancelled.direction!=0 || cancelled.choices.SelectedIndex()!=-1)throw_hresult(E_FAIL);
    stage=51;game.enabled=true;game.path=L"synthetic-fixture";JsonObject heads;JsonArray ids;ids.Append(JsonValue::CreateStringValue(std::wstring(64,L'1')));heads.Insert(game.id,ids);review.SetNamedValue(L"expected_heads",heads);auto local=cloud_version_picker(game,review);const auto choosing=local.dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;if(!local.local.IsEnabled()){local.dialog.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(local.local).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await choosing!=ContentDialogResult::None || *local.direction!=2 || local.choices.SelectedIndex()!=-1)throw_hresult(E_FAIL);
    stage=52;auto confirmation=local_resolution_dialog(game);if(confirmation.DefaultButton()!=ContentDialogButton::Close)throw_hresult(E_FAIL);const auto confirming=confirmation.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;const auto abort=find_fixture_button(confirmation,L"Cancel");if(!abort){confirmation.Hide();throw_hresult(E_FAIL);}Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(abort).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();if(co_await confirming!=ContentDialogResult::None)throw_hresult(E_FAIL);
}
ContentDialog local_resolution_dialog(LibraryGame const& game){
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Use this device's save?"));StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));if(game.steam_conflict_sequence>0)form.Children().Append(label(L"This choice applies to the vault used by this game's Steam shortcut.",14));form.Children().Append(label(L"Upload the current save on this device and make it the version used for future synchronization. After verification, earlier uploads for this game in this vault stop retrying. Their backups and previous cloud versions are kept. Close the game first. If the cloud changes, Saveborne will ask again.",14));dialog.Content(form);dialog.PrimaryButtonText(L"Upload this save");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);return dialog;
}
fire_and_forget confirm_local_cloud_resolution(LibraryGame game,Windows::Data::Json::JsonObject heads){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || profile_job_busy_ || !heads || !heads.Size())co_return;try{cloud_busy_=true;profile_job_busy_=true;update_cloud_controls();auto dialog=local_resolution_dialog(game);const auto answer=co_await dialog.ShowAsync();cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();if(answer==ContentDialogResult::Primary)back_up_game(game,false,false,heads);}catch(...){cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();show_error(L"Cloud choice unavailable",L"Could not confirm your choice. Existing local and cloud saves were kept.");}
}
ContentDialog cloud_resolution_dialog(LibraryGame const& game,Windows::Data::Json::JsonObject const& selected){
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Use this cloud save?"));StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(label((L"Selected backup: "+saveborne::backup_time_caption(selected.GetNamedString(L"created_at"))).c_str(),14));if(game.steam_conflict_sequence>0)form.Children().Append(label(L"This choice applies to the vault used by this game's Steam shortcut.",14));form.Children().Append(label(L"Replace this device's configured saves with this exact cloud version, then use it for future synchronization. Your current local save is backed up first and previous cloud copies are kept. All linked save stores are restored together. The game must be closed. If the cloud changes while you decide, Saveborne will ask again.",14));dialog.Content(form);dialog.PrimaryButtonText(L"Use cloud save");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);return dialog;
}
fire_and_forget confirm_cloud_resolution(LibraryGame game,Windows::Data::Json::JsonObject selected,Windows::Data::Json::JsonObject heads){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || profile_job_busy_ || !heads || !heads.Size())co_return;try{cloud_busy_=true;profile_job_busy_=true;update_cloud_controls();auto dialog=cloud_resolution_dialog(game,selected);const auto answer=co_await dialog.ShowAsync();cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();if(answer==ContentDialogResult::Primary)back_up_game(game,false,false,heads,std::wstring(selected.GetNamedString(L"revision_id")));}catch(...){cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();show_error(L"Cloud choice unavailable",L"Could not confirm your choice. Existing local and cloud saves were kept.");}
}
Windows::Foundation::IAsyncAction choose_game_cloud_version(LibraryGame game,Windows::Data::Json::JsonObject review){
    const auto lifetime=get_strong();if(closing_)co_return;try{const auto rows=review.GetNamedArray(L"versions");const auto total=static_cast<unsigned>(review.GetNamedNumber(L"total"));if(!total || !rows.Size()){show_error(L"No cloud backup versions",L"No authenticated backup version was returned for this game. Existing saves and backups were kept.");co_return;}
        const std::wstring returned{review.GetNamedString(L"target_id")};
        if(returned!=game.review_id()){
            if(!game.can_review_channel() || !game.review_channel.empty() || review.GetNamedNumber(L"offset")!=0
                || returned!=L"dolphin-wii:00010004"+game.id.substr(game.id.size()-8))throw_hresult(E_INVALIDARG);
            game.review_channel=returned;
        }
        auto picker=cloud_version_picker(game,review);cloud_busy_=true;profile_job_busy_=true;update_cloud_controls();set_game_cloud_status(game.id,L"Choose a cloud backup version",1);const auto answer=co_await picker.dialog.ShowAsync();cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();
        if(answer==ContentDialogResult::Primary && picker.choices.SelectedIndex()>=0){if(game.has_save)confirm_cloud_resolution(game,picker.rows.GetObjectAt(picker.choices.SelectedIndex()),review.GetNamedObject(L"expected_heads"));else run_cloud_action(L"download_revision",game,std::wstring(picker.rows.GetObjectAt(picker.choices.SelectedIndex()).GetNamedString(L"revision_id")));}
        else if(answer==ContentDialogResult::Secondary && picker.choices.SelectedIndex()>=0){run_cloud_action(L"download_revision",game,std::wstring(picker.rows.GetObjectAt(picker.choices.SelectedIndex()).GetNamedString(L"revision_id")));}
        else if(*picker.direction==2){confirm_local_cloud_resolution(game,review.GetNamedObject(L"expected_heads"));}
        else if(*picker.direction){const auto offset=*picker.direction<0?(picker.offset>=32?picker.offset-32:0):picker.offset+picker.rows.Size();run_cloud_action(L"versions",game,{}, {},nullptr,offset);}
        else set_game_cloud_status(game.id,L"Cloud version review cancelled · backups retained",1);
    }catch(...){cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();show_error(L"Cloud version review unavailable",L"Could not display this game's verified versions. Existing saves and backups were kept.");}
}
fire_and_forget review_cloud_conflict(LibraryGame game,std::wstring message){
    const auto lifetime=get_strong();if(closing_ || cloud_busy_ || profile_job_busy_)co_return;try{cloud_busy_=true;profile_job_busy_=true;update_cloud_controls();ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Cloud versions need review: "+game.name));dialog.Content(label(message.c_str(),14));dialog.PrimaryButtonText(L"Review cloud versions");dialog.CloseButtonText(L"Later");dialog.DefaultButton(ContentDialogButton::Close);const auto answer=co_await dialog.ShowAsync();cloud_busy_=false;finish_profile_job();if(closing_)co_return;update_cloud_controls();if(answer==ContentDialogResult::Primary)download_game_cloud_backup(game);}catch(...){cloud_busy_=false;finish_profile_job();update_cloud_controls();}
}
std::pair<std::wstring,double> steam_conflict_status(const std::wstring& target){
    std::wstring route;
    double latest=0;
    if(cloud_launch_rows_)for(const auto& item:cloud_launch_rows_){
        const auto row=item.GetObject();
        const auto ids=row.GetNamedArray(L"target_ids");
        if(ids.Size()!=1 || ids.GetStringAt(0)!=target || row.GetNamedNumber(L"sequence")<=latest)continue;
        latest=row.GetNamedNumber(L"sequence");
        route.clear();
        const auto code=row.GetNamedNumber(L"code");
        if(row.GetNamedNumber(L"stage")==6 && (code==55 || code==88) && !row.GetNamedBoolean(L"acknowledged",false))
            route=row.GetNamedString(L"route_id",L"");
    }
    return {route,latest};
}
fire_and_forget download_game_cloud_backup(LibraryGame game,std::optional<saveborne::SteamReview> launch=std::nullopt){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || !profile_mode_)co_return;
    if(!co_await wait_for_profile_work(game.name+L" · cloud backup review queued after the current transfer…"))co_return;
    co_await refresh_cloud_settings();if(closing_)co_return;
    if(!cloud_registration_ || cloud_registration_->code!=0){show_error(L"Google Drive setup needed",L"This build needs Saveborne's Google sign-in registration before it can connect. Your backups and keys were kept.");co_return;}
    if(!cloud_profile_open_ || !cloud_route_rows_ || cloud_routes_.SelectedIndex()<0){show_error(L"Choose cloud storage",L"Connect your Google account and choose its Saveborne vault under Cloud first.");co_return;}
    if(launch){
        try{
            const auto selected=library_list_.SelectedItem();
            const auto index=selected?unbox_value<std::uint32_t>(selected):UINT32_MAX;
            if(index>=library_data_.size() || library_data_[index].id!=game.id)co_return;
            const auto& current=library_data_[index];
            bool valid=false;
            if(cloud_launch_rows_){
                double latest=0;
                for(const auto& item:cloud_launch_rows_){
                    const auto row=item.GetObject();
                    const auto ids=row.GetNamedArray(L"target_ids");
                    bool applies=false;
                    for(const auto& target:ids)if(target.GetString()==game.id)applies=true;
                    if(!applies)continue;
                    const auto sequence=row.GetNamedNumber(L"sequence");
                    if(sequence<latest)continue;
                    valid=sequence>latest && launch->matches(to_string(row.GetNamedString(L"binding_id",L"")),
                        row.GetNamedString(L"route_id",L""),sequence,static_cast<unsigned>(row.GetNamedNumber(L"stage")),
                        static_cast<unsigned>(row.GetNamedNumber(L"code")),row.GetNamedBoolean(L"acknowledged",false),
                        ids.Size(),current.has_save);
                    latest=sequence;
                }
            }
            if(!valid || closing_ || quit_requested_ || profile_job_busy_ || cloud_busy_){
                if(!closing_)targets_note_.Text(L"Steam review changed or is busy. Open cloud versions from the game when ready.");
                co_return;
            }
            game=current;
            game.review_route=game.steam_recovery_route=launch->route;
            if(game.has_save)game.steam_conflict_sequence=launch->sequence;
        }catch(...){targets_note_.Text(L"Could not confirm the Steam vault. Reopen cloud versions from Games.");co_return;}
    }
    // A flyout may predate the Steam check or wait behind another operation.
    // Re-read the game's latest status before using that shortcut's vault.
    // Manual recovery from Cloud already pins the explicitly chosen vault.
    if(game.has_save && game.review_route.empty()){
        const auto [route,sequence]=steam_conflict_status(game.id);
        if(!route.empty()){
            game.steam_recovery_route=route;
            game.review_route=route;
            game.steam_conflict_sequence=sequence;
        }
    }
    if(!game.has_save && game.review_route.empty()){
        std::wstring current;double latest=-1;
        if(cloud_launch_rows_)for(const auto& item:cloud_launch_rows_){
            const auto row=item.GetObject();const auto ids=row.GetNamedArray(L"target_ids");
            if(ids.Size()!=1 || ids.GetStringAt(0)!=game.id || row.GetNamedNumber(L"sequence")<=latest)continue;
            latest=row.GetNamedNumber(L"sequence");
            current.clear();
            if(row.GetNamedNumber(L"stage")==6 && row.GetNamedNumber(L"code")==128 && !row.GetNamedBoolean(L"acknowledged",false))
                current=row.GetNamedString(L"route_id",L"");
        }
        if(!game.steam_recovery_route.empty() && current!=game.steam_recovery_route){
            show_error(L"Launch setup changed",L"Refresh Games and reopen cloud recovery for this game.");co_return;
        }
        game.steam_recovery_route=current;
        game.review_route=current;
    }
    run_cloud_action(L"versions",game);
}
void review_downloaded_save(Windows::Data::Json::JsonObject const& result,const LibraryGame& game,bool deferred){
    const std::wstring path(result.GetNamedString(L"downloaded_snapshot",L""));
    const std::wstring digest(result.GetNamedString(L"downloaded_digest",L""));
    update_cloud_controls();
    if(path.empty() || digest.size()!=64 || digest.find_first_not_of(L"0123456789abcdefABCDEF")!=std::wstring::npos){
        set_game_cloud_status(game.id,L"Cloud download could not be verified",2);
        record_event(L"[ERROR] "+game.name+L" · Missing download verification. Reopen cloud versions.",game.id);
        if(!deferred)show_error(L"Cloud backup unavailable",L"Reopen cloud versions and choose the backup again. Local saves were kept.");
        return;
    }
    set_game_cloud_status(game.id,L"Downloaded · review before restore",1);
    library_summary_.Text(L"Cloud backup downloaded. Review before restoring.");
    record_event(game.name+L" · Cloud backup verified. No saves applied.",game.id);
    if(!deferred)start_drive_recovery(true,std::filesystem::path(path),game.review_id(),digest);
}
Windows::Foundation::IAsyncAction run_cloud_action(std::wstring action,std::optional<LibraryGame> selected_game={},std::wstring snapshot_id={},std::optional<std::uint64_t> budget_bytes={},Windows::Data::Json::JsonObject source=nullptr,unsigned version_offset=0,Windows::Data::Json::JsonObject local_heads=nullptr,std::wstring cloud_revision={},bool batch=false,std::wstring expected_route={}) {
    if(closing_)co_return;
    if(device_setup_probe){cloud_status_.Text(L"Synthetic setup fixture: account sign-in and cloud network actions are disabled.");co_return;}
    const auto lifetime=get_strong();if(closing_)co_return;cloud_last_action_ok_=false;if(profile_job_busy_){cloud_status_.Text(L"Another Saveborne task is finishing. Retry when it completes.");co_return;}
    if(cloud_busy_ || demo_mode || !profile_mode_)co_return;
    if(selected_game && !selected_game->review_route.empty()){
        if(!expected_route.empty() && expected_route!=selected_game->review_route){
            set_game_cloud_status(selected_game->id,L"Vault changed. Reopen cloud versions.",1);co_return;
        }
        expected_route=selected_game->review_route;
    }
    const bool steam_read=selected_game && saveborne::steam_recovery_read(action,selected_game->has_save,
        selected_game->steam_recovery_route,expected_route);
    bool steam_choice=false;
    if(selected_game && selected_game->steam_conflict_sequence>0){
        const auto [current,sequence]=steam_conflict_status(selected_game->id);
        steam_choice=!batch && current==selected_game->steam_recovery_route &&
            saveborne::steam_conflict_action(action,selected_game->has_save,current,expected_route,
                selected_game->steam_conflict_sequence,sequence,local_heads && local_heads.Size());
        if(!steam_choice){
            set_game_cloud_status(selected_game->id,L"Steam review changed. Reopen cloud versions.",1);
            co_return;
        }
    }
    if(steam_read || steam_choice){
        bool available=false;
        if(cloud_route_rows_)for(const auto& item:cloud_route_rows_){
            const auto route=item.GetObject();
            if(route.GetNamedString(L"id")==expected_route && route.GetNamedBoolean(L"matches_current_key") &&
                route.GetNamedString(L"provider")==L"google-drive"){available=true;break;}
        }
        if(!available){
            show_error(L"Steam vault unavailable",L"Open Cloud and reconnect the vault used by this game, or update Launch setup. No other vault was used.");
            co_return;
        }
    }
    if(!steam_read && !steam_choice && !expected_route.empty() && (!cloud_route_rows_ || cloud_routes_.SelectedIndex()<0 ||
        cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id")!=expected_route)){
        if(batch)smart_sync_game_state_=L"review";
        if(selected_game)set_game_cloud_status(selected_game->id,L"Vault changed. Review the selected vault and retry.",1);
        record_event(L"Cloud transfer stopped because the selected vault changed. Local backups were kept.");
        co_return;
    }
    if(!cloud_profile_open_ || !cloud_registration_ || cloud_registration_->code!=0){if(batch)co_return;show_error(L"Cloud setup needed",L"Use Connect Google account on the Cloud page to finish setup.");co_return;}
    try {
        using namespace Windows::Data::Json;
        profile_job_busy_=true;cloud_busy_=true;update_cloud_controls();JsonObject request;std::wstring account;
        const auto account_index=cloud_accounts_.SelectedIndex();if(account_index>=0) account=cloud_account_rows_.GetObjectAt(account_index).GetNamedString(L"account_identity");
        const auto vault_index=cloud_vaults_.SelectedIndex();JsonObject operation;bool create=false;
        const bool retry_upload=action==L"retry_upload";
        std::string retry_scan,retry_target;
        if(retry_upload){
            if(!selected_game || !background_profile_normal() || (batch && expected_route.empty()))throw_hresult(E_INVALIDARG);
            retry_scan=windows_discovery_request();retry_target=to_string(selected_game->id);
        }
        else if(action==L"reconnect"){
            // A different account may be highlighted in Advanced settings.
            // Reauthorize the vault owner without changing the selected route.
            const auto index=cloud_routes_.SelectedIndex();
            if(index>=0 && cloud_route_rows_ && static_cast<std::uint32_t>(index)<cloud_route_rows_.Size()){
                const auto route=cloud_route_rows_.GetObjectAt(index);
                account=route.GetNamedString(L"account_identity");
                if(!expected_route.empty() || route.GetNamedBoolean(L"matches_current_key"))
                    request.Insert(L"expected_route",route.GetNamedValue(L"id"));
            }
            if(account.empty())throw_hresult(E_INVALIDARG);
            request.Insert(L"expected_account",JsonValue::CreateStringValue(account));
            cloud_verified_route_.clear();
        }
        else if(action==L"sign_in") {request=JsonObject();}
        else if(action==L"vault_storage"){
            const auto index=cloud_routes_.SelectedIndex();if(index<0)throw_hresult(E_INVALIDARG);
            request.Insert(L"action",JsonValue::CreateStringValue(L"read_vault_storage"));request.Insert(L"route_id",cloud_route_rows_.GetObjectAt(index).GetNamedValue(L"id"));cloud_budget_used_bytes_.reset();cloud_budget_usage_route_.clear();
        }
        else if(action==L"budget"){
            const auto index=cloud_routes_.SelectedIndex();if(index<0)throw_hresult(E_INVALIDARG);
            request.Insert(L"action",JsonValue::CreateStringValue(L"set_storage_budget"));request.Insert(L"route_id",cloud_route_rows_.GetObjectAt(index).GetNamedValue(L"id"));
            request.Insert(L"limit_bytes",budget_bytes?JsonValue::CreateNumberValue(static_cast<double>(*budget_bytes)):JsonValue::CreateNullValue());
        }
        else if(action==L"sync_game" || action==L"resolve_local" || action==L"resolve_cloud"){
            const auto index=cloud_routes_.SelectedIndex();if(index<0 || !source || snapshot_id.empty() || !selected_game)throw_hresult(E_INVALIDARG);
            request.Insert(L"action",JsonValue::CreateStringValue(action==L"resolve_cloud"?L"resolve_cloud_game":action==L"resolve_local"?L"resolve_local_game":L"synchronize_game"));
            if(steam_choice)request.Insert(L"route_id",JsonValue::CreateStringValue(expected_route));
            else request.Insert(L"route_id",cloud_route_rows_.GetObjectAt(index).GetNamedValue(L"id"));
            request.Insert(L"snapshot_id",JsonValue::CreateStringValue(snapshot_id));request.Insert(L"source",source);if(action!=L"sync_game"){if(!local_heads || !local_heads.Size())throw_hresult(E_INVALIDARG);request.Insert(L"expected_heads",local_heads);}if(action==L"resolve_cloud"){if(cloud_revision.empty())throw_hresult(E_INVALIDARG);request.Insert(L"revision_id",JsonValue::CreateStringValue(cloud_revision));}
        }
        else if(action==L"history" || action==L"download_game" || action==L"download_revision" || action==L"versions" || action==L"upload_game") {
            const auto index=cloud_routes_.SelectedIndex();if(index<0) throw_hresult(E_INVALIDARG);
            request.Insert(L"action",JsonValue::CreateStringValue(action==L"history"?L"refresh_history":action==L"upload_game"?L"publish_game_snapshot":action==L"versions"?L"list_game_versions":action==L"download_revision"?L"download_game_revision":L"download_game_snapshot"));
            if(steam_read || steam_choice)request.Insert(L"route_id",JsonValue::CreateStringValue(expected_route));
            else request.Insert(L"route_id",cloud_route_rows_.GetObjectAt(index).GetNamedValue(L"id"));
            if(action!=L"history"){
                if(!selected_game)throw_hresult(E_INVALIDARG);
                if(!selected_game->review_channel.empty() && (selected_game->has_save || (action!=L"versions" && action!=L"download_revision")))throw_hresult(E_INVALIDARG);
                request.Insert(L"target_id",JsonValue::CreateStringValue(selected_game->review_id()));
                if(action==L"versions" && !version_offset && selected_game->review_channel.empty() && selected_game->can_review_channel())
                    request.Insert(L"disc_id",JsonValue::CreateStringValue(selected_game->title_id));
            }
            if(action==L"versions"){
                selected_game->review_route=std::wstring(request.GetNamedString(L"route_id"));
                if(selected_game->review_route.empty())throw_hresult(E_INVALIDARG);
                request.Insert(L"offset",JsonValue::CreateNumberValue(version_offset));
            }
            if(action==L"download_revision")request.Insert(L"revision_id",JsonValue::CreateStringValue(snapshot_id));
            if(action==L"upload_game"){if(snapshot_id.empty())throw_hresult(E_INVALIDARG);request.Insert(L"snapshot_id",JsonValue::CreateStringValue(snapshot_id));}
        } else {
            if(account.empty()) throw_hresult(E_INVALIDARG);
            if(action==L"storage"){operation.Insert(L"action",JsonValue::CreateStringValue(L"read_storage"));}
            else if(action==L"create") {
                TextBox name;name.Header(box_value(L"New vault name"));name.Text(L"Saveborne");name.MaxLength(120);
                StackPanel content;content.Spacing(12);content.Children().Append(label(L"Create a new Saveborne folder in this account's My Drive. Existing folders and backups are kept. Creation does not select the vault or upload saves.",14));content.Children().Append(name);
                ContentDialog confirm;confirm.XamlRoot(window_.Content().XamlRoot());confirm.Title(box_value(L"Create a cloud vault"));confirm.Content(content);confirm.PrimaryButtonText(L"Create new vault");confirm.CloseButtonText(L"Cancel");confirm.DefaultButton(ContentDialogButton::Close);
                if(co_await confirm.ShowAsync()!=ContentDialogResult::Primary || closing_) {cloud_busy_=false;finish_profile_job();update_cloud_controls();co_return;}
                operation.Insert(L"action",JsonValue::CreateStringValue(L"prepare_vault"));operation.Insert(L"name",JsonValue::CreateStringValue(name.Text()));create=true;
            } else if(action==L"select" || action==L"resume") {
                if(vault_index<0) throw_hresult(E_INVALIDARG);const auto item=cloud_vault_rows_.GetObjectAt(vault_index);
                ContentDialog confirm;confirm.XamlRoot(window_.Content().XamlRoot());confirm.Title(box_value(action==L"select"?L"Use this cloud vault?":L"Resume this prepared vault?"));
                confirm.Content(label(action==L"select"?L"Verify this vault's history with the current recovery key, then select it for future cloud work. Existing routes, keys and backups are retained. No saves are uploaded or applied.":L"Create or reconcile this existing reserved folder ID. No replacement ID is generated and existing backups are kept.",14));confirm.PrimaryButtonText(action==L"select"?L"Verify and select":L"Resume vault creation");confirm.CloseButtonText(L"Cancel");confirm.DefaultButton(ContentDialogButton::Close);
                if(co_await confirm.ShowAsync()!=ContentDialogResult::Primary || closing_) {cloud_busy_=false;finish_profile_job();update_cloud_controls();co_return;}
                operation.Insert(L"action",JsonValue::CreateStringValue(action==L"select"?L"select_vault":L"create_vault"));operation.Insert(L"folder_id",item.GetNamedValue(L"folder_id"));
            } else {operation.Insert(L"action",JsonValue::CreateStringValue(L"list_vaults"));operation.Insert(L"offset",JsonValue::CreateNumberValue(action==L"more"?cloud_next_offset_:0));}
            request.Insert(L"action",JsonValue::CreateStringValue(L"google_setup"));request.Insert(L"account_identity",JsonValue::CreateStringValue(account));request.Insert(L"operation",operation);
        }
        const std::wstring checked_route(request.GetNamedString(L"route_id",L""));
        cloud_cancel_=std::shared_ptr<void>(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);if(!cloud_cancel_) throw_hresult(E_OUTOFMEMORY);
        const auto cancel=cloud_cancel_;auto progress=std::make_shared<CloudUiProgress>();progress->app=get_weak();progress->queue=window_.DispatcherQueue();progress->generation=++cloud_generation_;if(selected_game)progress->target=selected_game->id;
        if(retry_upload && !batch){
            progress->retry_notice=true;
            notifications_.game_name(selected_game->name);
            notifications_.show(saveborne::NativeNotice::saving);
        }
        const auto callback=[](void* context,std::uint32_t incoming_stage,std::uint64_t incoming_bytes,std::uint64_t incoming_total) noexcept {
            try {
                auto state=static_cast<CloudUiProgress*>(context)->shared_from_this();{std::lock_guard lock(state->mutex);const auto now=GetTickCount64();const bool throttle=state->stage==incoming_stage && (!incoming_total || incoming_bytes<incoming_total) && now-state->last_queued<250;state->stage=incoming_stage;state->bytes=incoming_bytes;state->total=incoming_total;if(state->queued || throttle)return;state->queued=true;state->last_queued=now;}
                state->queue.TryEnqueue([state] {
                    std::uint32_t stage;std::uint64_t bytes,total;{std::lock_guard lock(state->mutex);stage=state->stage;bytes=state->bytes;total=state->total;state->queued=false;}
                    const auto app=state->app.get();if(!app || app->closing_ || !app->cloud_busy_ || app->cloud_generation_!=state->generation) return;
                    const wchar_t* text=stage==7?L"Waiting for Google sign-in in your browser…":stage==2?L"Refreshing the selected account…":stage==3?L"Saving protected cloud settings…":stage==6 || stage==13?L"Verifying cloud history…":stage==8 || stage==10?L"Uploading encrypted backup…":stage==9 || stage==12?L"Downloading encrypted backup…":stage==11?L"Verifying cloud data…":L"Checking the selected cloud account and vault…";
                    const auto meter=saveborne::transfer_meter(stage,bytes,total);app->cloud_status_.Text(text);app->cloud_progress_.IsIndeterminate(!meter || meter->indeterminate);if(meter && !meter->indeterminate)app->cloud_progress_.Value(meter->percent);
                    if(state->retry_notice){
                        if(stage==6 || stage==11 || stage==13)app->notifications_.verifying();
                        else if(stage==10 || stage==12)app->notifications_.transfer(bytes,total);
                    }
                    app->set_game_cloud_status(state->target,game_cloud_progress_text(stage,bytes,total),0,meter);
                });
            } catch(...) {}
        };
        cloud_progress_.Visibility(Visibility::Visible);cloud_progress_.IsIndeterminate(true);cloud_status_.Text(L"Starting the requested cloud operation…");if(selected_game)library_summary_.Text((retry_upload?L"Retrying queued upload for ":action==L"sync_game"?L"Synchronizing ":action==L"upload_game"?L"Uploading cloud backup for ":L"Downloading cloud backup for ")+selected_game->name+L"…");update_cloud_controls();
        if(selected_game)set_game_cloud_status(selected_game->id,L"Starting cloud operation…",0,saveborne::TransferMeter{});
        const auto bytes=to_string(request.Stringify());const auto profile=profile_directory();const auto registration=cloud_registration_;const apartment_context ui;
        co_await resume_background();
        saveborne::take_blocking_program();
        auto result=retry_upload?saveborne::retry_pending_launch_sync(profile,retry_target,retry_scan,registration->json,cancel.get(),callback,progress.get(),expected_route):
            (action==L"sign_in" || action==L"reconnect")?saveborne::connect_profile_google(profile,registration->json,bytes,cancel.get(),nullptr,progress.get(),callback):saveborne::profile_cloud_job(profile,registration->json,bytes,cancel.get(),callback,progress.get());
        const auto blocker=saveborne::take_blocking_program();
        std::wstring prepared;
        if(create && result.code==0) {
            prepared=result.json;
            co_await ui;
            if(closing_){++cloud_generation_;cloud_busy_=false;finish_profile_job();cloud_cancel_.reset();co_return;}
            std::string followup_bytes;
            try {
                const auto setup=JsonObject::Parse(prepared).GetNamedObject(L"setup");const auto item=setup.GetNamedArray(L"items").GetObjectAt(0);
                JsonObject followup;followup.Insert(L"action",JsonValue::CreateStringValue(L"google_setup"));followup.Insert(L"account_identity",JsonValue::CreateStringValue(account));JsonObject create_operation;create_operation.Insert(L"action",JsonValue::CreateStringValue(L"create_vault"));create_operation.Insert(L"folder_id",item.GetNamedValue(L"folder_id"));followup.Insert(L"operation",create_operation);
                followup_bytes=to_string(followup.Stringify());
            } catch(...) {result={45,{}};}
            if(!followup_bytes.empty()) {co_await resume_background();result=saveborne::profile_cloud_job(profile,registration->json,followup_bytes,cancel.get(),callback,progress.get());}
        }
        co_await ui;
        // WinUI allows one ContentDialog at a time. Keep this operation owned
        // until the local-play choice closes, then retain any cloud review for
        // later instead of opening another dialog during game handoff.
        while(local_play_confirmation_open_ && !closing_ && !quit_requested_){co_await resume_after(std::chrono::milliseconds(80));co_await ui;}
        const bool defer_dialogs=local_play_deferred_cloud_==cancel;if(defer_dialogs)local_play_deferred_cloud_.reset();
        ++cloud_generation_;cloud_busy_=false;finish_profile_job();cloud_cancel_.reset();if(closing_ || quit_requested_)co_return;cloud_progress_.IsIndeterminate(false);cloud_progress_.Visibility(Visibility::Collapsed);
        if(retry_upload){
            const auto& game=*selected_game;
            if(batch && result.json==saveborne::queued_vault_changed){
                smart_sync_game_state_=L"review";
                set_game_cloud_status(game.id,L"Queued upload needs its original vault",1);
                record_event(L"[WARNING] "+game.name+L" · SmartSync skipped an upload for a different vault.",game.id);
                update_cloud_controls();
                co_return;
            }
            const bool drained=!result.code && result.json==saveborne::no_pending_upload;
            const auto reason=result.code?saveborne::launch_status_text(7,result.code):
                drained?std::wstring(L"No upload pending"):std::wstring(L"Queued upload verified");
            if(!batch){
                notifications_.show(result.code?saveborne::NativeNotice::review:
                    drained?saveborne::NativeNotice::queue_changed:saveborne::NativeNotice::complete,drained,result.code);
                notifications_.game_name({});
            }
            if(!result.code)queued_game_ids_.erase(game.id);
            set_game_cloud_status(game.id,reason,saveborne::launch_severity(result.code));
            library_summary_.Text(game.name+L" \u00b7 "+reason);
            cloud_status_.Text(reason);
            if(!result.code){
                cloud_last_action_ok_=true;
                record_event(game.name+L" \u00b7 "+reason,game.id);
                if(drained)game_cloud_status_sequence_.erase(game.id);
                if(batch)smart_sync_game_state_=drained?L"no_pending_upload":L"upload_verified";
                else refresh_background_activity();
                update_cloud_controls();
                co_return;
            }
            refresh_background_settings(false,true);
        }
        else if(selected_game)set_game_cloud_status(selected_game->id,result.code?(result.code==55?L"Cloud versions need review":result.code==48?L"Cloud operation stopped · backup retained":L"Cloud operation needs attention"):action==L"upload_game"?L"Cloud backup verified":action==L"download_game"?L"Downloaded · review before restore":L"Checking synchronization result",result.code?saveborne::launch_severity(result.code):0);
        if(result.code==0) {cloud_last_action_ok_=true;
            if(action==L"versions" && selected_game){if(!defer_dialogs)co_await choose_game_cloud_version(*selected_game,JsonObject::Parse(result.json).GetNamedObject(L"review_versions"));else{cloud_status_.Text(L"Cloud versions loaded. Open Download cloud backup when ready to review them.");update_cloud_controls();}co_return;}
            if(action==L"vault_storage"){const auto stats=JsonObject::Parse(result.json);cloud_budget_usage_route_=stats.GetNamedString(L"route_id");cloud_budget_used_bytes_=static_cast<std::uint64_t>(stats.GetNamedNumber(L"used_bytes"));cloud_status_.Text(L"Storage figures updated. No transfer is running.");update_cloud_controls();co_return;}
            if(batch && action==L"sync_game" && selected_game){
                const auto outcome=JsonObject::Parse(result.json);
                smart_sync_game_state_=outcome.GetNamedString(L"state");
                const bool rollback=outcome.GetNamedBoolean(L"matches_earlier_backup",false);
                const bool synced=smart_sync_game_state_==L"synchronized";
                const bool recovery=smart_sync_game_state_==L"restore_needs_recovery";
                set_game_cloud_status(selected_game->id,synced?L"Synchronized with cloud":recovery?L"Restore interrupted · recovery required":rollback?L"Local save matches an earlier backup · Review versions":L"Cloud versions need review",synced?0u:recovery?2u:1u);
                const auto message=synced?L"Synchronization verified":recovery?L"Restore interrupted. Review recovery before retrying.":
                    smart_sync_game_state_==L"restored_pending_cloud"?L"Restored locally. Cloud verification pending.":rollback?L"Local save matches an earlier backup. Open Cloud versions to choose which save to keep.":L"Review the cloud versions for this game.";
                record_event(std::wstring(synced?L"[INFO] ":recovery?L"[ERROR] ":L"[WARNING] ")+selected_game->name+L" · "+message,selected_game->id);
                update_cloud_controls();co_return;
            }
            if((action==L"sync_game" || action==L"resolve_local" || action==L"resolve_cloud") && selected_game){
                const auto outcome=JsonObject::Parse(result.json);const auto state=outcome.GetNamedString(L"state");
                if(state==L"restored_pending_cloud" || state==L"restore_needs_recovery"){
                    cloud_last_action_ok_=false;const bool recovery=state==L"restore_needs_recovery";const std::wstring note=recovery?L"Restore was interrupted. The current save location may have changed. The previous local backup and recovery journal were retained. Review recovery before launching the game.":L"The selected cloud save was restored locally, but cloud reconciliation did not finish. Previous local and cloud backups were retained. Review the cloud state before retrying synchronization.";
                    set_game_cloud_status(selected_game->id,recovery?L"Restore interrupted · recovery required":L"Cloud save restored · synchronization incomplete",recovery?2u:1u);co_await refresh_cloud_settings({},note);if(closing_)co_return;library_summary_.Text(note);record_event(recovery?L"Cloud choice requires recovery; no synchronization reported.":L"Cloud choice installed locally; cloud convergence unconfirmed.");if(!defer_dialogs)show_error(recovery?L"Restore needs recovery":L"Cloud save restored; synchronization incomplete",note+L" Status "+std::to_wstring(static_cast<unsigned>(outcome.GetNamedNumber(L"pending_status",111)))+L".");update_cloud_controls();co_return;
                }
                co_await refresh_cloud_settings({},state==L"synchronized"?L"This game's local save and reviewed cloud vault match. Last-sync point verified.":state==L"review_download"?L"Cloud has newer progress. Review its destinations before restoring.":L"Both versions need review. No saves were overwritten.");
                if(closing_)co_return;
                if(state==L"synchronized"){
                    set_game_cloud_status(selected_game->id,L"Synchronized with cloud");
                    // Verification can finish one capture while another remains queued.
                    if(has_login_holds_ || queued_game_ids_.contains(selected_game->id))refresh_background_settings(false,true);
                    library_summary_.Text(steam_choice?L"Local save and Steam shortcut vault verified.":L"Local save and cloud vault verified.");
                    const bool current=note_cloud_history_check(checked_route);
                    record_event(steam_choice?L"Game synchronized with its Steam shortcut vault.":L"Game synchronized with the reviewed cloud vault.");
                    if(current && !defer_dialogs)co_await run_cloud_action(L"vault_storage");}
                else if(state==L"review_download"){review_downloaded_save(outcome,*selected_game,defer_dialogs);co_return;}
                else{
                    const bool rollback=outcome.GetNamedBoolean(L"matches_earlier_backup",false);
                    set_game_cloud_status(selected_game->id,rollback?L"Local save matches an earlier backup · Review versions":L"Save conflict needs review",1);
                    library_summary_.Text(L"Both saves were kept. Review cloud versions before syncing.");
                    if(!defer_dialogs)review_cloud_conflict(*selected_game,rollback?
                        L"This device matches an earlier cloud backup. Choose Use this device’s save to make it current again, or select a cloud version to restore here. Neither copy has been replaced.":
                        L"Choose the save on this device or a cloud backup. You can inspect a backup first. Nothing will be replaced until you confirm.");
                }
                update_cloud_controls();co_return;
            }
            if(action==L"budget"){co_await refresh_cloud_settings({},L"Upload budget saved for this vault on this device. Existing backups were kept.");update_cloud_controls();co_return;}
            if(action==L"storage"){const auto quota=JsonObject::Parse(result.json).GetNamedObject(L"setup").GetNamedObject(L"storage");const auto used=quota.GetNamedNumber(L"used");const auto limit=quota.GetNamedValue(L"limit");const auto gb=[](double bytes){const auto tenths=static_cast<std::uint64_t>(bytes/107374182.4);return std::to_wstring(tenths/10)+L"."+std::to_wstring(tenths%10)+L" GiB";};if(limit.ValueType()==JsonValueType::Number){const auto total=limit.GetNumber();cloud_quota_note_.Text(gb(std::max(0.0,total-used))+L" free");cloud_quota_detail_.Text(gb(used)+L" of "+gb(total)+L" used across Google services");cloud_quota_bar_.Value(total>0?std::min(100.0,100.0*used/total):100);cloud_quota_bar_.Visibility(Visibility::Visible);}else{cloud_quota_note_.Text(gb(used)+L" used");cloud_quota_detail_.Text(L"Google reports no account limit");cloud_quota_bar_.Visibility(Visibility::Collapsed);}cloud_storage_checked_=true;cloud_status_.Text(L"Account storage updated. No transfer is running.");update_cloud_controls();co_return;}
            if(action==L"upload_game" && selected_game){library_summary_.Text(L"Cloud backup verified. Use Launch setup for automatic synchronization on supported games.");co_await refresh_cloud_settings({},L"Encrypted backup and cloud history verified. Local saves were kept.");if(closing_)co_return;note_cloud_history_check(checked_route);record_event(L"Game backup published and verified in the selected cloud vault.");if(!defer_dialogs)co_await run_cloud_action(L"vault_storage");update_cloud_controls();co_return;}
            if((action==L"download_game" || action==L"download_revision") && selected_game){review_downloaded_save(JsonObject::Parse(result.json),*selected_game,defer_dialogs);co_return;}
            record_event(L"Requested cloud setup/history operation completed. No saves applied.");
            if(action==L"reconnect"){
                if(!smart_sync_login_route_.empty() && request.GetNamedString(L"expected_route",L"")==smart_sync_login_route_){
                    smart_sync_login_route_.clear();
                    update_smart_sync_progress(L"Google Drive reconnected. Run SmartSync again to check unfinished games.",0,0);
                }
                const auto resumed=static_cast<unsigned>(JsonObject::Parse(result.json).GetNamedNumber(L"resumed_uploads",0));
                std::wstring notice=L"Google Drive reconnected. Your vault selection was kept.";
                if(resumed){
                    notice+=L" "+std::to_wstring(resumed)+(resumed==1?L" backup queued.":L" backups queued.");
                    bool started=false;
                    if(!isolated_fixture && background_profile_normal()){
                        const auto helper=launch_helper_path();
                        co_await resume_background();
                        const auto settings=saveborne::profile_launch_settings(profile,R"({"action":"background_read"})");
                        if(!settings.code && JsonObject::Parse(settings.json).GetNamedObject(L"policy").GetNamedBoolean(L"enabled"))
                            started=saveborne::start_background_agent(helper,true);
                        co_await ui;
                        if(closing_ || quit_requested_)co_return;
                    }
                    notice+=started?L" Check Activity for results.":L" In Games, select the game and choose Retry queued upload.";
                    refresh_background_activity();
                }else notice+=L" Refresh history to check backups.";
                record_event(notice);
                co_await refresh_cloud_settings(account,notice);
            }
            else if(action==L"sign_in") {const auto connected=JsonObject::Parse(result.json);co_await refresh_cloud_settings(std::wstring(connected.GetNamedString(L"account_identity")),L"Google account connected. Continue with the highlighted button to choose save storage.");}
            else if(action==L"select") refresh_cloud_settings(account,L"Cloud vault verified and selected. Right-click a game to configure synchronized launches.");
            else if(action==L"history") {co_await refresh_cloud_settings({},L"Cloud history verified. Choose Recover Saveborne vault to browse its games.");if(closing_)co_return;note_cloud_history_check(checked_route);}
            else {present_cloud_setup(result.json,action==L"more");cloud_status_.Text(create || action==L"resume"?L"Cloud vault creation completed. Select it explicitly to use it; no saves were uploaded.":L"Vault list verified. Select a vault or create a new one.");}
        } else {
            cloud_verified_route_.clear();if(!prepared.empty())present_cloud_setup(prepared,false);const auto reason=result.code==11 && !blocker.empty()
                ? L"Saveborne detected "+blocker+L". Close it, then retry synchronization. Backups were kept."
                : cloud_error(result.code);
            cloud_status_.Text(reason);
            std::uint32_t stage=0;{std::lock_guard lock(progress->mutex);stage=progress->stage;}
            record_event((saveborne::launch_severity(result.code)==2?std::wstring(L"[ERROR "):std::wstring(L"[WARNING "))+std::to_wstring(result.code)+L"] "+(selected_game?selected_game->name.substr(0,96)+L" · ":std::wstring{})+reason+L" (stage "+std::to_wstring(stage)+L").",selected_game?selected_game->id:std::wstring{});
            if(selected_game && result.code==55){for(auto& game:library_data_)if(game.id==selected_game->id){game.status=L"Cloud versions need review";game.severity=1;}repaint_game_statuses();}
            if(batch){
                smart_sync_game_state_=saveborne::smart_sync_error_state(result.code);
                if(smart_sync_game_state_==L"sign_in" && selected_game)
                    set_game_cloud_status(selected_game->id,L"Reconnect Google Drive, then run SmartSync again",1);
                update_cloud_controls();co_return;
            }
            if((action==L"storage" || action==L"vault_storage") && result.code==140){
                update_cloud_controls();
                cloud_badge_.Text(L"Storage full");
                cloud_provider_note_.Text(L"Free up space in your Google account, then refresh storage.");
                co_return;
            }
            if((action==L"storage" || action==L"vault_storage") && saveborne::offers_drive_sign_in(result.code)){
                update_cloud_controls();
                cloud_badge_.Text(L"Sign-in needed");
                cloud_provider_note_.Text(L"Reconnect Google Drive to check your backups.");
                co_return;
            }
            if(!defer_dialogs && !checked_route.empty() && saveborne::offers_drive_sign_in(result.code)){
                update_cloud_controls();
                const auto index=cloud_routes_.SelectedIndex();
                if(index>=0 && cloud_route_rows_ && static_cast<std::uint32_t>(index)<cloud_route_rows_.Size()){
                    const auto route=cloud_route_rows_.GetObjectAt(index);
                    if(route.GetNamedString(L"id")==checked_route && route.GetNamedBoolean(L"matches_current_key")){
                        ContentDialog login;
                        login.XamlRoot(window_.Content().XamlRoot());
                        login.Title(box_value(L"Sign in to Google Drive again"));
                        login.Content(label(L"Use the Google account that owns this vault. Your backups will stay in place. After signing in, check Activity for queued uploads and retry any unfinished action.",14));
                        login.PrimaryButtonText(L"Sign in again");
                        login.CloseButtonText(L"Later");
                        login.DefaultButton(ContentDialogButton::Close);
                        if(co_await login.ShowAsync()==ContentDialogResult::Primary && !closing_ && !quit_requested_){
                            co_await run_cloud_action(L"reconnect",{},{},{},nullptr,0,nullptr,{},false,checked_route);
                        }
                        co_return;
                    }
                }
            }
            const bool retryable=result.code==44 || result.code==46 || result.code==47 || result.code==53 || result.code==54 || result.code==102 || result.code==109;
            if(!defer_dialogs && (action==L"upload_game" || action==L"sync_game") && selected_game && !snapshot_id.empty() && retryable){
                ContentDialog retry;retry.XamlRoot(window_.Content().XamlRoot());retry.Title(box_value(L"Cloud backup needs attention"));StackPanel form;form.Spacing(12);form.Children().Append(label(cloud_error(result.code).c_str(),14));form.Children().Append(label(L"Your local backup is retained. Retry uses this same backup and resumes its existing upload records; it does not capture your saves again or replace cloud backups.",14));retry.Content(form);retry.PrimaryButtonText(L"Retry this backup");retry.CloseButtonText(L"Later");retry.DefaultButton(ContentDialogButton::Close);
                if(co_await retry.ShowAsync()==ContentDialogResult::Primary && !closing_){run_cloud_action(action,selected_game,snapshot_id,{},source,0,nullptr,{},false,expected_route);co_return;}
            }else if(!defer_dialogs && (result.code==55 || (retry_upload && result.code==88)) && selected_game)review_cloud_conflict(*selected_game,cloud_error(result.code));
            else if(!defer_dialogs && action==L"reconnect" && result.code==45)
                show_error(L"Google account could not be verified",L"Try again with the Google account that owns this vault. Existing sign-in details and backups were kept.");
            else if(!defer_dialogs && result.code!=48)show_error(selected_game?L"Cloud operation: "+selected_game->name:L"Cloud operation needs attention",reason);
        }
        update_cloud_controls();
    } catch(...) {
        if(!batch && action==L"retry_upload"){notifications_.show(saveborne::NativeNotice::review,false,7);notifications_.game_name({});}
        cloud_verified_route_.clear();cloud_busy_=false;finish_profile_job();cloud_cancel_.reset();if(closing_)co_return;cloud_progress_.IsIndeterminate(false);cloud_progress_.Visibility(Visibility::Collapsed);if(selected_game)set_game_cloud_status(selected_game->id,L"Cloud operation interrupted · review Activity",1);cloud_status_.Text(L"Cloud operation interrupted. Completed work may already have changed local or cloud data. Review Activity and retained backups before retrying.");update_cloud_controls();if(!batch && !local_play_confirmation_open_ && !local_play_deferred_cloud_)show_error(L"Cloud setup interrupted",L"The operation could not complete. Prepared records and any completed remote work were retained. Refresh and resume existing work rather than creating a replacement vault.");}
}

fire_and_forget open_cloud_page(){
    const auto lifetime=get_strong();if(closing_)co_return;
    const auto sign_in=std::exchange(cloud_sign_in_requested_,std::nullopt);
    try{co_await refresh_cloud_settings();if(closing_)co_return;
    if(sign_in){
        if(!cloud_profile_open_ || cloud_busy_)co_return;
        // Only highlight the saved connection. SelectionChanged updates controls
        // locally. Consent still requires a click and the default vault stays put.
        int match=-1;
        if(!sign_in->empty() && cloud_route_rows_){
            for(std::uint32_t i=0;i<cloud_route_rows_.Size();++i){
                const auto route=cloud_route_rows_.GetObjectAt(i);
                if(route.GetNamedString(L"id")==*sign_in && route.GetNamedBoolean(L"matches_current_key")
                    && route.GetNamedString(L"provider")==L"google-drive"){
                    match=static_cast<int>(i);
                    break;
                }
            }
        }
        cloud_routes_.SelectedIndex(match);
        if(match<0){
            cloud_badge_.Text(L"Game vault unavailable");
            cloud_status_.Text(L"Check this game's vault in Launch setup. No other vault was used.");
            co_return;
        }
        if(cloud_reconnect_.Visibility()==Visibility::Visible){
            cloud_badge_.Text(L"Sign-in needed");
            cloud_status_.Text(L"Reconnect Google Drive with the account for this game's vault, then retry from Steam.");
            cloud_reconnect_.Focus(FocusState::Programmatic);
        }else cloud_sign_in_.Focus(FocusState::Programmatic);
        co_return;
    }
    // Use the same account/registration/key/route eligibility as explicit actions.
    // A cached route alone is not a signed-in account; opening this page must not
    // turn incomplete setup into an unsolicited failing storage operation.
    if(cloud_list_ && cloud_list_.IsEnabled() && !profile_job_busy_){
        cloud_storage_checked_=false;
        co_await run_cloud_action(L"storage");
        if(closing_ || !cloud_storage_checked_)co_return;
    }
    if(cloud_history_ && cloud_history_.IsEnabled() && !profile_job_busy_)co_await run_cloud_action(L"vault_storage");
    }catch(...){if(!closing_)show_error(L"Cloud status unavailable",L"Could not refresh cloud storage. Existing saves and backups were kept.");}
}
