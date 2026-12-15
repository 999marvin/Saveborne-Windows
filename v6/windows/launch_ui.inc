// Native per-game launch setup. Steam receives only the opaque launch ID.
static std::wstring launch_setup_error(std::uint32_t code){
    if(code==5)return L"Launch or save settings changed. Close this dialog and reopen setup to review the current settings.";
    if(code==6)return L"These launch settings are busy. Your edits are kept. Retry shortly, or finish this game's active session before changing its setup.";
    if(code==52)return L"Review the vault connection under Cloud, then retry with this version. Existing keys and backups are retained.";
    if(code==49)return L"The configured cloud vault is unavailable or uses a different key. Review Cloud settings first.";
    return L"Could not save launch setup. Choose an existing program and working folder, and check its arguments. Existing settings were kept.";
}
std::filesystem::path launch_helper_path(){std::wstring module(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,module.data(),static_cast<DWORD>(module.size()));if(!size || size>=module.size())throw_hresult(E_FAIL);module.resize(size);return std::filesystem::path(module).parent_path()/L"Saveborne.Launcher.exe";}
static bool launch_id_valid(std::wstring_view id){return id.size()==32 && std::all_of(id.begin(),id.end(),[](wchar_t c){return(c>=L'0'&&c<=L'9')||(c>=L'a'&&c<=L'f');});}
static std::wstring steam_helper_error(saveborne::SteamLauncherInstall status){
    if(status==saveborne::SteamLauncherInstall::different)return L"A cached Saveborne Steam helper failed verification. It was kept and will not be run. No Steam shortcut or save was changed.";
    if(status==saveborne::SteamLauncherInstall::unsafe)return L"Saveborne could not use its Steam helper cache safely. A file or folder failed the safety checks. Existing files were kept; no game needs to be closed for this error.";
    return L"Saveborne could not read or prepare its Steam helper cache. Check that the build contains Saveborne.Steam.exe and that its local application folder is accessible. Existing files and shortcuts were kept.";
}
static bool dolphin_needs_game(std::wstring const& emulator, std::wstring const& program,
                               Windows::Data::Json::JsonArray const& arguments){
    if(emulator!=L"Dolphin" && emulator!=L"Dolphin Wii" && emulator!=L"Dolphin GameCube")return false;
    if(_wcsicmp(std::filesystem::path(program).filename().c_str(),L"Dolphin.exe")!=0)return false;
    for(const auto& item:arguments){
        if(std::wstring(item.GetString()).find_first_not_of(L" \t\r\n")!=std::wstring::npos)return false;
    }
    return true;
}
static Windows::Data::Json::JsonArray parse_game_arguments(std::wstring const& line){
    const auto command=L"saveborne.exe "+line;int count=0;const auto values=CommandLineToArgvW(command.c_str(),&count);if(!values)throw_hresult(E_INVALIDARG);
    Windows::Data::Json::JsonArray args;try{for(int i=1;i<count;++i)args.Append(Windows::Data::Json::JsonValue::CreateStringValue(values[i]));}catch(...){LocalFree(values);throw;}LocalFree(values);return args;
}
Windows::Foundation::IAsyncAction show_steam_launch_details(LibraryGame game,std::wstring id){
    const auto lifetime=get_strong();if(closing_)co_return;if(!launch_id_valid(id))throw_hresult(E_INVALIDARG);
    const auto source=launch_helper_path().parent_path()/L"Saveborne.Steam.exe";const auto legacy=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Launcher"/L"Saveborne.Steam.exe";
    const apartment_context ui;co_await resume_background();const auto installed=saveborne::resolve_steam_launcher(source,legacy);co_await ui;if(closing_)co_return;
    saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::steam_helper_prepared,static_cast<unsigned>(installed.status));
    if(installed.status!=saveborne::SteamLauncherInstall::ready){show_error(L"Steam helper needs attention",steam_helper_error(installed.status));co_return;}const auto helper=installed.path;
    const auto details=L"Name: "+game.name+L"\r\nTarget: \""+helper.wstring()+L"\"\r\nStart in: \""+helper.parent_path().wstring()+L"\"\r\nLaunch options: --launch-id "+id;
    TextBox text;text.IsReadOnly(true);text.AcceptsReturn(true);text.TextWrapping(TextWrapping::Wrap);text.Text(details);
    StackPanel content;content.Spacing(12);content.Children().Append(label(L"For manual setup, add this launcher as a non-Steam game and use these properties. Add to Steam can create the shortcut automatically.",14));content.Children().Append(text);
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Steam launch details"));dialog.Content(content);dialog.PrimaryButtonText(L"Copy details");dialog.CloseButtonText(L"Close");dialog.DefaultButton(ContentDialogButton::Close);
    if(co_await dialog.ShowAsync()==ContentDialogResult::Primary && !closing_){Windows::ApplicationModel::DataTransfer::DataPackage data;data.SetText(details);Windows::ApplicationModel::DataTransfer::Clipboard::SetContent(data);}
}
static std::wstring steam_setup_error(std::uint32_t code){
    switch(code){case 130:return L"Steam started again during setup. Close its client and retry Add to Steam. Existing library entries were kept.";case 135:return L"Saveborne could not verify the Steam installation or client processes. This does not mean Steam is running. Existing library entries were kept.";case 136:return L"Steam did not finish closing within 30 seconds. Wait for it to exit, then retry Add to Steam. Existing library entries were kept.";case 132:return L"The Steam shortcut or Saveborne setup changed. Existing entries were kept. Review the game's Launch setup before retrying.";case 133:return L"Steam setup was interrupted. The original library and pending change were retained. Close Steam and choose Add to Steam again to finish safely.";case 6:return L"Another setup operation is active. Retry after it completes.";default:return L"The Steam shortcut could not be added safely. Existing shortcuts and save data were kept.";}
}
ContentDialog steam_close_prompt(){ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Close Steam to continue?"));dialog.Content(box_value(L"Saveborne needs Steam closed to update its library. Yes will close Steam and its client helpers. Game processes will not be terminated. No leaves Steam and its library untouched."));dialog.PrimaryButtonText(L"Yes");dialog.CloseButtonText(L"No");dialog.DefaultButton(ContentDialogButton::Close);return dialog;}
Windows::Foundation::IAsyncOperation<hstring> automatic_steam_launch(LibraryGame game){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || update_installing_)co_return hstring{};using namespace Windows::Data::Json;const apartment_context ui;
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    const auto profile=profile_directory();const auto normal=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Profile-v6";
    bool setup_profile=std::filesystem::path(profile).lexically_normal()==normal.lexically_normal();
#if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    setup_profile=setup_profile || (isolated_fixture && initial_config.empty()); // Synthetic Steam/library publication only; Play remains normal-profile-only.
#endif
    if(!setup_profile){show_error(L"Launch setup unavailable",L"Reopen Saveborne normally to configure launches in its normal profile.");co_return hstring{};}
    if(game.has_save && game.id==L"dolphin:retrorewind"){
        const auto companion=co_await select_retro_rewind_companion(game);
        if(closing_ || companion.empty())co_return hstring{};
    }
    co_await refresh_cloud_settings();if(closing_)co_return hstring{};if(!cloud_key_ready_ || cloud_routes_.SelectedIndex()<0){show_error(L"Choose cloud storage first",L"Connect your Google account and select your vault under Cloud first. Saveborne will then configure this game's launch automatically.");co_return hstring{};}
    JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"resolve"));request.Insert(L"target_id",JsonValue::CreateStringValue(game.id));request.Insert(L"title_id",JsonValue::CreateStringValue(game.title_id));request.Insert(L"emulator",JsonValue::CreateStringValue(game.emulator));request.Insert(L"save_path",JsonValue::CreateStringValue(game.path));request.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
    if(!game.has_save){
        request.Insert(L"game_file",JsonValue::CreateStringValue(game.rom_path));
        ContentDialog first;first.XamlRoot(window_.Content().XamlRoot());first.Title(box_value(L"Set up before the first save"));first.Content(box_value(game.emulator==L"Quiver"?L"Enable backups for "+game.name+L" once its first save appears. At launch, Saveborne checks Drive. If it finds progress, choose Recover cloud save from the game menu or start locally to create the save folder without uploading.":L"Saveborne will check Drive before starting "+game.name+L". If progress exists, choose Recover cloud save from the game menu. Otherwise, Saveborne will back up the first matching save after play."));first.PrimaryButtonText(game.emulator==L"Quiver"?L"Enable and continue":L"Continue");first.CloseButtonText(L"Cancel");if(co_await first.ShowAsync()!=ContentDialogResult::Primary || closing_)co_return hstring{};
    }
    for(unsigned attempt=0;attempt<5;++attempt){
        const auto bytes=to_string(request.Stringify());if(!co_await wait_for_profile_work(game.name+L" · Launch setup queued after the current transfer…"))co_return hstring{};profile_job_busy_=true;owned=true;co_await resume_background();const auto loaded=saveborne::profile_launch_settings(profile,bytes);co_await ui;finish();if(closing_)co_return hstring{};
        saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::automatic_launch_resolved,loaded.code);
        if(loaded.code){record_event(L"Automatic launch lookup failed (status "+std::to_wstring(loaded.code)+L").");show_error(L"Launch setup unavailable",launch_setup_error(loaded.code));co_return hstring{};}
        const auto model=JsonObject::Parse(loaded.json),proposal=model.GetNamedObject(L"proposal");const auto state=proposal.GetNamedString(L"state");
        if(state==L"choose_program"){
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.CommitButtonText(game.emulator==L"Quiver"?L"Use this game program":L"Use this emulator");picker.FileTypeFilter().Append(L".exe");const auto file=co_await picker.PickSingleFileAsync();if(closing_ || !file)co_return hstring{};request.Insert(L"program",JsonValue::CreateStringValue(file.Path()));continue;
        }
        if(state==L"choose_game"){
            ContentDialog missing;missing.XamlRoot(window_.Content().XamlRoot());missing.Title(box_value(L"Locate the game once"));missing.Content(box_value(L"Saveborne could not identify a unique game file in the emulator's configured folders. Choose the file for "+game.name+L"; launch options will be filled in automatically."));missing.PrimaryButtonText(L"Choose game file…");missing.CloseButtonText(L"Cancel");if(co_await missing.ShowAsync()!=ContentDialogResult::Primary || closing_)co_return hstring{};
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());for(const auto extension:{L".nsp",L".xci",L".nup",L".nro",L".nca",L".wua",L".wud",L".wux",L".rpx",L".iso",L".gcm",L".rvz",L".wbfs",L".wia",L".dol",L".elf"})picker.FileTypeFilter().Append(extension);const auto file=co_await picker.PickSingleFileAsync();if(closing_ || !file)co_return hstring{};request.Insert(L"game_file",JsonValue::CreateStringValue(file.Path()));continue;
        }
        if(state==L"choose_version"){
            const auto candidates=proposal.GetNamedArray(L"candidates");ComboBox files;files.HorizontalAlignment(HorizontalAlignment::Stretch);files.MaxWidth(520);for(const auto& item:candidates){const std::wstring path(item.GetString());ComboBoxItem row;row.Content(box_value(std::filesystem::path(path).filename().wstring()));ToolTipService::SetToolTip(row,box_value(path));files.Items().Append(row);}files.SelectedIndex(-1);
            StackPanel content;content.Spacing(12);content.Children().Append(label(L"Several matching game files were found. Choose which copy should launch.",14));content.Children().Append(files);ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(game.name));dialog.Content(content);dialog.PrimaryButtonText(L"Use this copy");dialog.CloseButtonText(L"Cancel");dialog.IsPrimaryButtonEnabled(false);auto changed=files.SelectionChanged(auto_revoke,[dialog,files](auto const&,auto const&){dialog.IsPrimaryButtonEnabled(files.SelectedIndex()>=0);});if(co_await dialog.ShowAsync()!=ContentDialogResult::Primary || closing_ || files.SelectedIndex()<0)co_return hstring{};request.Insert(L"game_file",candidates.GetAt(files.SelectedIndex()));continue;
        }
        if(state!=L"ready"){if(game.has_save)co_await configure_game_launch(game,true);else show_error(L"Launch setup unavailable",L"This game file could not be matched to the selected emulator. Choose a supported game file and refresh the library.");co_return hstring{};}
        const bool existing=model.GetNamedValue(L"binding").ValueType()==JsonValueType::Object;const auto previous=existing?model.GetNamedObject(L"binding"):JsonObject{};
        JsonObject change;change.Insert(L"action",JsonValue::CreateStringValue(L"save"));change.Insert(L"target_id",model.GetNamedValue(L"command_target"));change.Insert(L"name",JsonValue::CreateStringValue(game.name));change.Insert(L"expected_policy",model.GetNamedValue(L"expected_policy"));change.Insert(L"expected_binding",existing?previous.GetNamedValue(L"id"):JsonValue::CreateNullValue());change.Insert(L"expected_fingerprint",existing?previous.GetNamedValue(L"fingerprint"):JsonValue::CreateNullValue());
        // A saved local-only binding has a null route. Upgrading it for Steam
        // uses the explicitly selected vault; an existing cloud route is kept
        // and still validated by the core, including its key context.
        const auto previous_route=existing?previous.GetNamedValue(L"route_id"):JsonValue::CreateNullValue();
        for(const auto key:{L"executable",L"arguments",L"working_directory"})change.Insert(key,proposal.GetNamedValue(key));change.Insert(L"route_id",previous_route.ValueType()==JsonValueType::String?previous_route:cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedValue(L"id"));change.Insert(L"allow_offline",JsonValue::CreateBooleanValue(existing && previous.GetNamedBoolean(L"allow_offline",false)));change.Insert(L"receive_before_play",JsonValue::CreateBooleanValue(existing?previous.GetNamedBoolean(L"receive_before_play",false):true));
        if(!game.has_save){JsonObject rom;rom.Insert(L"scan",request.GetNamedValue(L"scan"));rom.Insert(L"path",game.emulator==L"Quiver"?proposal.GetNamedValue(L"executable"):request.GetNamedValue(L"game_file"));rom.Insert(L"enable_first_save_sync",JsonValue::CreateBooleanValue(game.emulator==L"Quiver"));change.Insert(L"rom",rom);if(!existing)change.Insert(L"allow_offline",JsonValue::CreateBooleanValue(true));}
        const auto saving=to_string(change.Stringify());if(!co_await wait_for_profile_work(game.name+L" · Launch setup queued after the current transfer…"))co_return hstring{};profile_job_busy_=true;owned=true;co_await resume_background();const auto saved=saveborne::profile_launch_settings(profile,saving);co_await ui;finish();if(closing_)co_return hstring{};saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::automatic_launch_saved,saved.code);if(saved.code){record_event(L"Automatic launch setup failed (status "+std::to_wstring(saved.code)+L").");show_error(L"Launch setup unavailable",launch_setup_error(saved.code));co_return hstring{};}record_event(L"Launch setup resolved automatically from configured game folders.");co_return JsonObject::Parse(saved.json).GetNamedObject(L"binding").GetNamedString(L"id");
    }
    show_error(L"Steam setup needs attention",L"The chosen files could not be matched to this game. Review its Launch setup. Existing saves were kept.");co_return hstring{};
}
Windows::Foundation::IAsyncAction add_game_to_steam(LibraryGame game,std::wstring binding_id=L""){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || (game.has_save && !game.enabled))co_return;if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;ContentDialog artwork_progress{nullptr},steam_wait{nullptr};
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    try{
        using namespace Windows::Data::Json;const auto profile=profile_directory();const apartment_context ui;
        // A fresh device has no reviewed companion binding yet. Complete the
        // existing save-store setup before publishing a shortcut that would
        // otherwise fail its first pre-play capture with PairedSaveRequired.
        if(game.has_save && game.id==L"dolphin:retrorewind"){
            const auto companion=co_await select_retro_rewind_companion(game);
            if(closing_ || companion.empty())co_return;
        }
        if (binding_id.empty()) {
            JsonObject lookup;
            lookup.Insert(L"action", JsonValue::CreateStringValue(L"steam_shortcut"));
            lookup.Insert(L"target_id", JsonValue::CreateStringValue(game.id));
            lookup.Insert(L"emulator", JsonValue::CreateStringValue(game.emulator));
            if(game.id.starts_with(L"dolphin-wii:00010004"))lookup.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
            if (!game.has_save) lookup.Insert(L"rom_path", JsonValue::CreateStringValue(game.rom_path));
            const auto bytes = to_string(lookup.Stringify());
            if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;
            co_await resume_background();
            const auto result = saveborne::profile_launch_settings(profile, bytes);
            co_await ui;
            finish();
            if (closing_) co_return;
            if (result.code) {
                record_event(L"Steam shortcut lookup failed (status " + std::to_wstring(result.code) + L").");
                const auto message = result.code == 6
                    ? std::wstring(L"Saveborne is updating this profile. Try Add to Steam again in a moment.")
                    : launch_setup_error(result.code);
                show_error(L"Steam setup unavailable", message);
                co_return;
            }
            const auto lookup_result=JsonObject::Parse(result.json);
            if(game.has_save && (lookup_result.GetNamedBoolean(L"repair_program",false) || lookup_result.GetNamedBoolean(L"repair_arguments",false))){
                co_await configure_game_launch(game,true);
                co_return;
            }
            const auto id = lookup_result.GetNamedValue(L"binding_id");
            if (id.ValueType() == JsonValueType::String) binding_id = id.GetString();
            else binding_id = std::wstring(co_await automatic_steam_launch(game));
            if (closing_ || binding_id.empty()) co_return;
        }
        if(!launch_id_valid(binding_id))throw_hresult(E_INVALIDARG);
        const auto legacy=isolated_fixture?profile/L"FixtureLauncher/Saveborne.Steam.exe":std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Launcher"/L"Saveborne.Steam.exe";const auto source=launch_helper_path().parent_path()/L"Saveborne.Steam.exe";
        if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;co_await resume_background();const auto installed=saveborne::resolve_steam_launcher(source,legacy);co_await ui;finish();if(closing_)co_return;saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::steam_helper_prepared,static_cast<unsigned>(installed.status));if(installed.status!=saveborne::SteamLauncherInstall::ready){show_error(L"Steam helper needs attention",steam_helper_error(installed.status));co_return;}const auto helper=installed.path;
        auto roots=isolated_fixture?std::vector<std::wstring>{}:saveborne::steam_installation_roots();JsonArray accounts;
        for(unsigned attempt=0;attempt<2;++attempt){JsonArray paths;for(const auto& root:roots)paths.Append(JsonValue::CreateStringValue(root));JsonObject scan;scan.Insert(L"roots",paths);const auto bytes=to_string(scan.Stringify());if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;co_await resume_background();const auto result=saveborne::discover_profile_steam_accounts(profile,bytes);co_await ui;finish();if(closing_)co_return;if(result.code){show_error(L"Steam setup unavailable",steam_setup_error(result.code));co_return;}accounts=JsonArray::Parse(result.json);if(accounts.Size())break;
            ContentDialog missing;missing.XamlRoot(window_.Content().XamlRoot());missing.Title(box_value(L"Choose your Steam installation"));missing.Content(box_value(L"No Steam user folders were found. Choose the folder containing Steam.exe. Sign in to Steam once if this is a new installation."));missing.PrimaryButtonText(L"Choose folder…");missing.CloseButtonText(L"Cancel");if(attempt || co_await missing.ShowAsync()!=ContentDialogResult::Primary || closing_)co_return;Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());const auto folder=co_await picker.PickSingleFolderAsync();if(closing_ || !folder)co_return;roots={std::wstring(folder.Path())};
        }
        ComboBox choice;choice.Header(box_value(L"Steam account"));choice.HorizontalAlignment(HorizontalAlignment::Stretch);
        for(const auto& item:accounts){const auto row=item.GetObject();ComboBoxItem entry;const auto install=std::wstring(row.GetNamedString(L"installation"));entry.Content(box_value(L"Steam user "+std::wstring(row.GetNamedString(L"user_directory_name"))+L" · "+std::filesystem::path(install).filename().wstring()));ToolTipService::SetToolTip(entry,box_value(install));choice.Items().Append(entry);}choice.SelectedIndex(accounts.Size()==1?0:-1);
        StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(choice);form.Children().Append(label(L"Add a shortcut that checks cloud saves before play and protects progress after exit. Existing Steam games stay in place.",14));
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Add to Steam"));dialog.Content(form);dialog.PrimaryButtonText(L"Add to Steam");dialog.SecondaryButtonText(L"Manual details");dialog.CloseButtonText(L"Cancel");dialog.IsPrimaryButtonEnabled(choice.SelectedIndex()>=0);dialog.DefaultButton(ContentDialogButton::Primary);auto changed=choice.SelectionChanged(auto_revoke,[dialog,choice](auto const&,auto const&){dialog.IsPrimaryButtonEnabled(choice.SelectedIndex()>=0);});
        if(accounts.Size()>1){const auto answer=co_await dialog.ShowAsync();if(closing_)co_return;if(answer==ContentDialogResult::Secondary){co_await show_steam_launch_details(game,binding_id);co_return;}if(answer!=ContentDialogResult::Primary || choice.SelectedIndex()<0)co_return;}const auto account=accounts.GetObjectAt(choice.SelectedIndex());JsonObject request;request.Insert(L"account_id",account.GetNamedValue(L"instance_id"));request.Insert(L"binding_id",JsonValue::CreateStringValue(binding_id));request.Insert(L"title",JsonValue::CreateStringValue(game.name));request.Insert(L"wrapper",JsonValue::CreateStringValue(helper.wstring()));
        JsonObject target;target.Insert(L"id",JsonValue::CreateStringValue(game.id));target.Insert(L"name",JsonValue::CreateStringValue(game.name));target.Insert(L"title_id",JsonValue::CreateStringValue(game.title_id));target.Insert(L"platform",JsonValue::CreateStringValue(game.platform));JsonObject media;media.Insert(L"action",JsonValue::CreateStringValue(L"steam_assets"));media.Insert(L"target",target);const auto media_bytes=to_string(media.Stringify());
        if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;
        artwork_progress=ContentDialog();artwork_progress.XamlRoot(window_.Content().XamlRoot());artwork_progress.Title(box_value(L"Preparing Steam artwork"));StackPanel progress_content;progress_content.Spacing(12);progress_content.Children().Append(label(game.name.c_str(),18));ProgressRing ring;ring.IsActive(true);ring.Width(32);ring.Height(32);progress_content.Children().Append(ring);progress_content.Children().Append(label(L"Checking cached images and downloading missing artwork. Existing Steam artwork stays in place.",14));artwork_progress.Content(progress_content);artwork_progress.CloseButtonText(L"Cancel");const auto finished=std::make_shared<bool>(false),cancelled=std::make_shared<bool>(false);auto closing=artwork_progress.Closing(auto_revoke,[finished,cancelled](auto const&,auto const&){if(!*finished)*cancelled=true;});const auto displaying=artwork_progress.ShowAsync();
        co_await resume_background();const auto fetched=saveborne::profile_media(profile,media_bytes);co_await ui;finish();if(closing_)co_return;*finished=true;artwork_progress.Hide();co_await displaying;if(closing_)co_return;if(*cancelled){record_event(L"Steam setup cancelled before shortcut publication.");co_return;}std::wstring media_status=L"unavailable";
        if(fetched.code==0){const auto cached=JsonObject::Parse(fetched.json);request.Insert(L"artwork",cached.GetNamedArray(L"assets"));media_status=cached.GetNamedString(L"status");}const auto bytes=to_string(request.Stringify());
        if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;co_await resume_background();auto result=closing_?saveborne::ProfileJobResult{48,{}}:saveborne::publish_profile_steam(profile,bytes);co_await ui;finish();if(closing_)co_return;
        if(result.code==130){if(!co_await wait_for_profile_work(game.name+L" · Steam setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;const auto close=steam_close_prompt();if(co_await close.ShowAsync()!=ContentDialogResult::Primary || closing_ || quit_requested_)co_return;
            steam_wait=ContentDialog();steam_wait.XamlRoot(window_.Content().XamlRoot());steam_wait.Title(box_value(L"Waiting for Steam to exit"));StackPanel waiting;waiting.Spacing(12);ProgressBar wait_bar;wait_bar.IsIndeterminate(true);waiting.Children().Append(wait_bar);waiting.Children().Append(label(L"Waiting for Steam and its client helpers to close before adding the shortcut. This can take up to 30 seconds. Game processes are left running.",14));steam_wait.Content(waiting);const auto showing=steam_wait.ShowAsync();
            const auto installation=std::filesystem::path(std::wstring(account.GetNamedString(L"installation")));co_await resume_background();if(!closing_){const auto closed=saveborne::close_steam_for_setup(installation);if(closed==0){if(!closing_)result=saveborne::publish_profile_steam(profile,bytes);}else result={closed,{}};}co_await ui;finish();if(closing_)co_return;steam_wait.Hide();co_await showing;if(closing_)co_return;
        }
        if(result.code){show_error(L"Steam setup needs attention",steam_setup_error(result.code));co_return;}record_event(L"Game shortcut added to Steam; launch ID only, existing entries retained.");const auto completed=JsonObject::Parse(result.json);const bool artwork_ready=media_status==L"ready" && completed.GetNamedNumber(L"artwork_failed",1)==0;
        std::wstring message=L"The game was added to Steam.";
        message+=artwork_ready?L" Steam artwork is ready; existing custom artwork was preserved.":L" Some Steam artwork is unavailable. Configure SteamGridDB under Settings or choose artwork, then use Add to Steam again.";show_error(L"Added to Steam",message);
    }catch(...){finish();if(closing_)co_return;if(artwork_progress)artwork_progress.Hide();if(steam_wait)steam_wait.Hide();show_error(L"Steam setup unavailable",L"Could not finish Steam setup. Existing files and save data were retained.");}
}
Windows::Foundation::IAsyncAction save_launch_setup(LibraryGame game,std::shared_ptr<Windows::Data::Json::JsonObject> model,TextBox program,TextBox args,TextBox directory,CheckBox offline,CheckBox receive,TextBlock notice,std::wstring route_id,std::shared_ptr<bool> saved,std::filesystem::path profile,ContentDialogButtonClickEventArgs event){
    const auto lifetime=get_strong();using namespace Windows::Data::Json;
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
            const auto deferral=event.GetDeferral();try{
                if(closing_ || quit_requested_){deferral.Complete();co_return;}
                if(profile_job_busy_ || cloud_busy_ || update_installing_){event.Cancel(true);notice.Text(L"Another Saveborne operation is finishing. Your edits are kept; retry when it completes.");deferral.Complete();co_return;}
                if(_wcsicmp(std::filesystem::path(std::wstring(program.Text())).extension().c_str(),L".exe")!=0){event.Cancel(true);notice.Text(L"Choose the actual Windows .exe file. The file picker includes its full filename and extension.");deferral.Complete();co_return;}
                JsonObject change;change.Insert(L"action",JsonValue::CreateStringValue(L"save"));change.Insert(L"target_id",model->GetNamedValue(L"command_target"));change.Insert(L"name",JsonValue::CreateStringValue(game.name));change.Insert(L"expected_policy",model->GetNamedValue(L"expected_policy"));
                if(model->GetNamedValue(L"binding").ValueType()==JsonValueType::Object){const auto previous=model->GetNamedObject(L"binding");change.Insert(L"expected_binding",previous.GetNamedValue(L"id"));change.Insert(L"expected_fingerprint",previous.GetNamedValue(L"fingerprint"));}else{change.Insert(L"expected_binding",JsonValue::CreateNullValue());change.Insert(L"expected_fingerprint",JsonValue::CreateNullValue());}
                const auto parsed=parse_game_arguments(std::wstring(args.Text()));
                if(game.id==L"dolphin:retrorewind"){
                    const auto name=std::filesystem::path(std::wstring(program.Text())).filename();
                    const bool setup=_wcsicmp(name.c_str(),L"WiiCompiled-Setup.exe")==0;
                    if(setup || _wcsicmp(name.c_str(),L"WheelWizard.exe")==0 || _wcsicmp(name.c_str(),L"WheelWizardWindows.exe")==0){
                        bool empty=true;
                        for(const auto& item:parsed)if(std::wstring(item.GetString()).find_first_not_of(L" \t\r\n")!=std::wstring::npos)empty=false;
                        if(empty){
                            event.Cancel(true);
                            notice.Text(setup?L"Enter --launch-retro or choose RetroRewind.exe directly.":L"Choose RetroRewind.exe directly or enter the launcher's game arguments.");
                            deferral.Complete();co_return;
                        }
                    }
                }
                if(dolphin_needs_game(game.emulator,std::wstring(program.Text()),parsed)){
                    event.Cancel(true);notice.Text(L"Use Insert game file to choose the game Dolphin should start.");deferral.Complete();co_return;
                }
                saveborne::GameCommand command;command.executable=std::wstring(program.Text());command.working_directory=std::wstring(directory.Text());for(const auto& item:parsed)command.arguments.emplace_back(std::wstring(item.GetString()));static_cast<void>(saveborne::game_command_line(command));
                change.Insert(L"executable",JsonValue::CreateStringValue(program.Text()));change.Insert(L"arguments",parsed);change.Insert(L"working_directory",JsonValue::CreateStringValue(directory.Text()));change.Insert(L"route_id",JsonValue::CreateStringValue(route_id));change.Insert(L"allow_offline",JsonValue::CreateBooleanValue(offline.IsChecked()&&offline.IsChecked().Value()));change.Insert(L"receive_before_play",JsonValue::CreateBooleanValue(receive.IsChecked()&&receive.IsChecked().Value()));JsonArray held;for(const auto& item:model->GetNamedArray(L"reviewable_sessions",JsonArray{}))held.Append(item.GetObject().GetNamedValue(L"id"));change.Insert(L"hold_sessions",held);const auto bytes=to_string(change.Stringify());
                saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::launch_setup_saving,0);profile_job_busy_=true;owned=true;notice.Text(L"Saving protected launch setup…");const apartment_context ui;co_await resume_background();const auto result=saveborne::hold_pending_launch_sync(profile,bytes);co_await ui;finish();if(closing_){deferral.Complete();co_return;}saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::launch_setup_result,result.code);
                if(result.code){event.Cancel(true);notice.Text(launch_setup_error(result.code));}else{*model=JsonObject::Parse(result.json);*saved=true;record_event(L"Per-game launch setup saved in the protected profile.");}
            }catch(...){finish();if(!closing_){event.Cancel(true);notice.Text(L"Launch setup could not be saved. Check the program, working folder and arguments.");}}deferral.Complete();

}
static Button find_fixture_button(DependencyObject root,std::wstring_view caption=L"Save fixture"){
    if(const auto button=root.try_as<Button>();button && unbox_value_or<hstring>(button.Content(),L"")==caption)return button;
    for(int i=0;i<Media::VisualTreeHelper::GetChildrenCount(root);++i)if(const auto found=find_fixture_button(Media::VisualTreeHelper::GetChild(root,i),caption))return found;return nullptr;
}
static void launch_editor_draft(TextBox program,TextBox args,TextBox directory,CheckBox offline,CheckBox receive,TextBlock notice,bool unfinished){
    program.IsReadOnly(false);args.IsReadOnly(false);directory.IsReadOnly(false);offline.IsEnabled(true);receive.IsEnabled(true);
    if(unfinished)notice.Text(L"You can edit these fields. Saving checks that no Saveborne launch or transfer is running, and retains unfinished checks or transfers for review. Existing backups and cloud copies are kept.");
}
Windows::Foundation::IAsyncAction probe_launch_save_error(std::filesystem::path profile){
    using namespace Windows::Data::Json;const apartment_context ui;
    TextBox program,args,directory;program.Text(saveborne::current_executable());directory.Text(profile.wstring());CheckBox offline,receive;TextBlock notice;
    program.IsReadOnly(true);args.IsReadOnly(true);directory.IsReadOnly(true);offline.IsEnabled(false);receive.IsEnabled(false);launch_editor_draft(program,args,directory,offline,receive,notice,true);args.Text(L"--editable-draft");
    if(program.IsReadOnly() || args.IsReadOnly() || directory.IsReadOnly() || !offline.IsEnabled() || !receive.IsEnabled() || args.Text()!=L"--editable-draft")throw_hresult(E_FAIL);
    auto model=std::make_shared<JsonObject>(JsonObject::Parse(L"{\"binding\":null,\"command_target\":\"dolphin:fixture\",\"expected_policy\":\"stale\"}"));auto saved=std::make_shared<bool>(false);
    StackPanel form;form.Children().Append(program);form.Children().Append(args);form.Children().Append(directory);form.Children().Append(offline);form.Children().Append(receive);form.Children().Append(notice);
    LibraryGame game;game.id=L"dolphin:fixture";game.name=L"Synthetic launch";game.enabled=true;
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Content(form);dialog.PrimaryButtonText(L"Save fixture");dialog.CloseButtonText(L"Cancel");
    dialog.PrimaryButtonClick([this,game,model,program,args,directory,offline,receive,notice,saved,profile](auto const&,ContentDialogButtonClickEventArgs const& event){save_launch_setup(game,model,program,args,directory,offline,receive,notice,L"fixture-route",saved,profile,event);});
    finish_profile_job();const auto showing=dialog.ShowAsync();co_await resume_after(std::chrono::milliseconds(30));co_await ui;window_.Content().as<FrameworkElement>().UpdateLayout();
    const auto button=find_fixture_button(dialog);if(!button){dialog.Hide();throw_hresult(E_FAIL);}
    const auto peer=Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button);peer.GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    for(unsigned i=0;i<200 && (notice.Text()!=launch_setup_error(5) || profile_job_busy_);++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    const bool held=notice.Text()==launch_setup_error(5) && !*saved && !profile_job_busy_ && showing.Status()==Windows::Foundation::AsyncStatus::Started;
    dialog.Hide();co_await showing;if(!held)throw_hresult(E_FAIL);
}
Windows::Foundation::IAsyncAction insert_launch_game_file(TextBox args,TextBlock notice){
    const auto lifetime=get_strong();if(closing_)co_return;try{
        const std::wstring before(args.Text());const auto start=static_cast<size_t>(args.SelectionStart()),length=static_cast<size_t>(args.SelectionLength());
        Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L"*");const auto file=co_await picker.PickSingleFileAsync();if(closing_ || !file)co_return;
        saveborne::GameCommand one;one.executable=L"saveborne.exe";one.arguments.emplace_back(std::wstring(file.Path()));const auto full=saveborne::game_command_line(one);one.arguments.clear();const auto prefix=saveborne::game_command_line(one);auto value=full.substr(prefix.size()+1);
        if(start>before.size() || length>before.size()-start || args.Text()!=before){notice.Text(L"Arguments changed while choosing the file. Select its insertion point and try again.");co_return;}
        if(start && !iswspace(before[start-1]))value=L" "+value;if(start+length<before.size() && !iswspace(before[start+length]))value+=L" ";
        const auto text=before.substr(0,start)+value+before.substr(start+length);if(text.size()>16384){notice.Text(L"The resulting arguments are too long. Shorten them and retry.");co_return;}
        args.Text(text);args.SelectionStart(static_cast<int>(start+value.size()));args.SelectionLength(0);notice.Text(L"Full file path inserted, including its extension. Existing options were kept.");
    }catch(...){if(closing_)co_return;notice.Text(L"Could not choose the game file. Existing arguments were kept.");}
}
Windows::Foundation::IAsyncOperation<bool> retry_game_upload(LibraryGame game){
    const auto lifetime=get_strong();
    if(closing_ || quit_requested_ || demo_mode || !profile_mode_ || game.id.empty() ||
        !retry_requests_.insert(game.id).second)co_return false;
    const auto release=[this,&game]()noexcept{
        retry_requests_.erase(game.id);
        try{paint_retry_button();}catch(...){}
    };
    struct FinishRetry{decltype(release)& call;~FinishRetry(){call();}} finish{release};
    try{
        paint_retry_button();
        const auto note=game.name+L" \u00b7 Upload retry queued after the current operation\u2026";
        if(!co_await wait_for_profile_work(note))co_return false;
        if(!cloud_profile_open_ || !cloud_registration_ || cloud_registration_->code)co_await refresh_cloud_settings();
        if(!co_await wait_for_profile_work(note))co_return false;
        co_await run_cloud_action(L"retry_upload",game);
        co_return !closing_ && !quit_requested_ && cloud_last_action_ok_;
    }catch(...){
        if(!closing_)show_error(L"Upload retry unavailable",L"Review the upload queue in Settings. Existing backups were kept.");
        co_return false;
    }
}
Windows::Foundation::IAsyncAction configure_game_launch(LibraryGame game,bool continue_steam=false,std::shared_ptr<std::wstring> resume_play={}){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;if(!co_await wait_for_profile_work(L"Launch setup queued after the current transfer…"))co_return;
    bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
    struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
    if(!game.has_save){const auto id=std::wstring(co_await automatic_steam_launch(game));if(!closing_ && continue_steam && !id.empty())co_await add_game_to_steam(game,id);co_return;}

    if(!game.enabled)co_return;
    try{
        saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::launch_setup_open,0);
        const auto expected_profile=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Profile-v6";
        if(std::filesystem::path(profile_directory()).lexically_normal()!=expected_profile.lexically_normal()){show_error(L"Launch setup unavailable",L"The launcher uses the normal Saveborne profile. Reopen Saveborne normally to configure launches.");co_return;}
        co_await refresh_cloud_settings();if(closing_)co_return;if(!cloud_key_ready_ || cloud_routes_.SelectedIndex()<0){show_error(L"Choose cloud storage first",L"Connect your Google account and select your paired Saveborne vault under Cloud first.");co_return;}
        using namespace Windows::Data::Json;JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",JsonValue::CreateStringValue(game.id));
        const bool recomp=game.id==L"dolphin:retrorewind" && game.emulator==L"WiiCompiled";
        if(recomp){
            read.Insert(L"action",JsonValue::CreateStringValue(L"resolve"));
            read.Insert(L"title_id",JsonValue::CreateStringValue(game.title_id));
            read.Insert(L"emulator",JsonValue::CreateStringValue(game.emulator));
            read.Insert(L"save_path",JsonValue::CreateStringValue(game.path));
        }
        if(recomp || game.id.starts_with(L"dolphin-wii:00010004"))read.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
        const auto request=to_string(read.Stringify());const auto profile=profile_directory();const apartment_context ui;
        if(!co_await wait_for_profile_work(game.name+L" · Launch setup queued after the current transfer…"))co_return;profile_job_busy_=true;owned=true;co_await resume_background();auto loaded=saveborne::profile_launch_settings(profile,request);co_await ui;finish();if(closing_)co_return;
        if(loaded.code){show_error(L"Launch setup unavailable",launch_setup_error(loaded.code));co_return;}
        auto model=std::make_shared<JsonObject>(JsonObject::Parse(loaded.json));JsonObject binding;
        const bool existing=model->GetNamedValue(L"binding").ValueType()==JsonValueType::Object;if(existing)binding=model->GetNamedObject(L"binding");
        const bool repair=existing && !binding.GetNamedBoolean(L"program_ready",true);
        std::wstring executable=existing?std::wstring(binding.GetNamedString(L"executable")):model->GetNamedValue(L"executable_hint").ValueType()==JsonValueType::String?std::wstring(model->GetNamedString(L"executable_hint")):L"";
        const std::wstring retro_program(model->GetNamedString(L"retro_program",L""));
        if(!existing && !retro_program.empty())executable=retro_program;
        if(executable.empty()){Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L".exe");const auto file=co_await picker.PickSingleFileAsync();if(closing_ || !file)co_return;executable=std::wstring(file.Path());}
        std::wstring route_id(cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id"));if(existing && binding.GetNamedValue(L"route_id").ValueType()==JsonValueType::String)route_id=std::wstring(binding.GetNamedString(L"route_id"));
        TextBox program;program.Header(box_value(L"Game or emulator program"));program.MaxLength(32767);program.Text(executable);
        TextBox args;args.Header(box_value(L"Launch arguments (for example, the game file)"));args.MaxLength(16384);
        if(existing){saveborne::GameCommand command;command.executable=L"saveborne.exe";for(const auto& item:binding.GetNamedArray(L"arguments"))command.arguments.emplace_back(std::wstring(item.GetString()));const auto full=saveborne::game_command_line(command);command.arguments.clear();const auto prefix=saveborne::game_command_line(command);if(full.size()>prefix.size())args.Text(full.substr(prefix.size()+1));}
        TextBox directory;directory.Header(box_value(L"Start in"));directory.MaxLength(32767);directory.Text(existing?std::wstring(binding.GetNamedString(L"working_directory")):std::filesystem::path(executable).parent_path().wstring());
        CheckBox receive;receive.Content(box_value(L"Download newer cloud saves before play"));receive.IsChecked(existing?binding.GetNamedBoolean(L"receive_before_play",false):true);
        CheckBox offline;offline.Content(box_value(L"Allow play offline and queue synchronization"));offline.IsChecked(existing && binding.GetNamedBoolean(L"allow_offline"));
        TextBlock notice=label(L"",13);StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(label(L"Choose the actual game or emulator, rather than a persistent launcher. Saveborne checks cloud state before play and synchronizes after its game process tree exits. Incoming saves use the reviewed save locations and retain previous saves for recovery. Conflicts always require review.",14));form.Children().Append(program);form.Children().Append(args);form.Children().Append(directory);form.Children().Append(receive);form.Children().Append(offline);form.Children().Append(notice);
        if(repair){
            InfoBar warning;warning.Severity(InfoBarSeverity::Warning);warning.IsClosable(false);
            warning.Title(L"Check the program and Start in folder");
            warning.Message(continue_steam?L"Saveborne could not access one of these paths. Update the paths and save to continue adding this game to Steam.":
                L"Saveborne could not access one of these paths. Update the paths and save before playing again.");
            warning.IsOpen(true);form.Children().Append(warning);
        }
        const bool active=model->GetNamedBoolean(L"session_active",false);const bool retryable=model->GetNamedArray(L"retryable_sessions").Size()>0;launch_editor_draft(program,args,directory,offline,receive,notice,active);
        if(retryable){
            const auto count=model->GetNamedArray(L"retryable_sessions").Size();
            notice.Text(std::to_wstring(count)+(count==1?L" unfinished sync. ":L" unfinished syncs. ")+
                L"Choose Retry synchronization to upload again. Save setup keeps these backups for review and stops their automatic retries. Then launch again.");
        }
        if(recomp){
            if(existing && binding.GetNamedBoolean(L"repair_arguments",false)){
                form.Children().Append(label(L"The launcher has no game selected. Choose RetroRewind.exe directly or use --launch-retro with WiiCompiled-Setup.exe.",14));
            }
            if(!retro_program.empty()){
                Button direct;direct.Content(box_value(L"Use installed RetroRewind.exe"));
                ToolTipService::SetToolTip(direct,box_value(retro_program));
                direct.Click([program,args,directory,retro_program](auto const&,auto const&){
                    program.Text(retro_program);args.Text(L"");
                    directory.Text(std::filesystem::path(retro_program).parent_path().wstring());
                });
                form.Children().InsertAt(4,direct);
            }
        }else{
            Button game_file;game_file.Content(box_value(L"Insert game file…"));game_file.Click([this,args,notice](auto const&,auto const&){insert_launch_game_file(args,notice);});form.Children().InsertAt(4,game_file);
        }
        auto saved=std::make_shared<bool>(false);ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Launch setup"));dialog.Content(form);dialog.PrimaryButtonText(resume_play?L"Save and play":L"Save setup");dialog.SecondaryButtonText(active && retryable?L"Retry synchronization":L"Choose program…");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);
        dialog.PrimaryButtonClick([this,game,model,program,args,directory,offline,receive,notice,route_id,saved,profile](auto const&,ContentDialogButtonClickEventArgs const& event){save_launch_setup(game,model,program,args,directory,offline,receive,notice,route_id,saved,profile,event);});
        for(;;){const auto result=co_await dialog.ShowAsync();if(closing_)co_return;
            if(result==ContentDialogResult::Secondary){
            if(active && retryable){
                if(co_await retry_game_upload(game))co_await configure_game_launch(game,continue_steam,resume_play);
                co_return;
            }
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L".exe");const auto file=co_await picker.PickSingleFileAsync();if(closing_)co_return;if(file){
                const auto next=std::filesystem::path(std::wstring(file.Path()));
                const auto previous=std::filesystem::path(std::wstring(program.Text()));
                if(_wcsicmp(previous.c_str(),next.c_str())!=0){
                    if(repair && _wcsicmp(previous.filename().c_str(),next.filename().c_str())==0){
                        notice.Text(L"Program moved. Check the existing arguments before saving.");
                    }else{
                        args.Text(L"");notice.Text(recomp?L"Check the program before saving. RetroRewind.exe needs no arguments.":L"Program changed. Choose the game file or enter its launch arguments again.");
                    }
                }
                program.Text(file.Path());directory.Text(next.parent_path().wstring());
            }continue;}break;}
        if(!closing_ && *saved && !resume_play && !continue_steam && game.launch_setup_needed)
            targets_note_.Text(L"Launch settings saved. Retry from Steam to check the updated command.");
        if(!closing_ && *saved && resume_play)
            *resume_play=model->GetNamedObject(L"binding").GetNamedString(L"id");
        // Saving launch arguments never changes Steam's library or closes Steam.
        // Only a setup explicitly entered from Add to Steam resumes that action.
        if(!closing_ && *saved && continue_steam)co_await add_game_to_steam(game,std::wstring(model->GetNamedObject(L"binding").GetNamedString(L"id")));
    }catch(...){finish();if(closing_)co_return;show_error(L"Launch setup unavailable",L"Could not open or save this game's launch setup. Existing settings were kept.");}
}
fire_and_forget play_registered_game(LibraryGame game,bool local_only=false){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || (game.has_save && !game.enabled))co_return;
    if(update_installing_){targets_note_.Text(L"Saveborne is preparing an update. Finish or cancel it before choosing Play.");co_return;}
    if(play_request_pending_.exchange(true)){targets_note_.Text(L"A game launch is already waiting. Let the current request finish before choosing Play again.");co_return;}
    struct PendingPlay{std::atomic_bool& flag;std::shared_ptr<void>& deferred;~PendingPlay(){deferred.reset();flag=false;}} pending{play_request_pending_,local_play_deferred_cloud_};
    bool owns_profile_work=false;
    const auto finish_read=[this,&owns_profile_work]{if(owns_profile_work){owns_profile_work=false;finish_profile_job();}};
    try{
    const auto normal=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Profile-v6";
    if(std::filesystem::path(profile_directory()).lexically_normal()!=normal.lexically_normal()){show_error(L"Game could not be launched",L"Reopen Saveborne normally to launch games from its normal profile.");co_return;}
    if(local_only && (profile_job_busy_ || cloud_busy_) && !(cloud_busy_ && cloud_cancel_)){
        const std::wstring wait_note=L"Finishing the current operation before choosing local play…";
        if(!co_await wait_for_profile_work(wait_note))co_return;
        if(targets_note_.Text()==wait_note)targets_note_.Text(L"");
    }
    if(local_only){
        // Hold the exact token shown in this choice. Completion or replacement
        // while the dialog is open must never cancel a later operation.
        const auto active_cancel=cloud_busy_?cloud_cancel_:std::shared_ptr<void>{};
        const bool active_batch=active_cancel && smart_sync_running_;
        local_play_confirmation_open_=true;struct ChoiceOpen{bool& flag;~ChoiceOpen(){flag=false;}} open{local_play_confirmation_open_};
        ContentDialog choice;choice.XamlRoot(window_.Content().XamlRoot());choice.Title(box_value(L"Play with local saves?"));
        StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(label(L"Use this device's current saves and skip cloud downloads and uploads for this session. A local backup will still be created after the game closes. Cloud versions will stay unresolved.",14));
        if(active_cancel){form.Children().Append(label(L"A cloud operation is running. Stop it at a safe checkpoint, or let it finish before playing. Existing backups and unfinished uploads are kept.",14));choice.PrimaryButtonText(L"Stop & play");choice.SecondaryButtonText(L"Wait & play");}
        else choice.PrimaryButtonText(L"Play with local saves");
        choice.Content(form);choice.CloseButtonText(L"Cancel");choice.DefaultButton(ContentDialogButton::Close);
        const auto answer=co_await choice.ShowAsync();if(closing_ || quit_requested_ || answer==ContentDialogResult::None)co_return;
        if(active_cancel && cloud_busy_ && cloud_cancel_==active_cancel)local_play_deferred_cloud_=active_cancel;
        if(answer==ContentDialogResult::Primary && active_cancel && cloud_busy_ && cloud_cancel_==active_cancel){
            if(active_batch && smart_sync_running_)smart_sync_stop_requested_=true;
            saveborne_cloud_cancel_request(active_cancel.get());cloud_status_.Text(L"Stopping the current cloud operation before local play…");
            record_event(L"Local play requested stopping the current cloud operation. Existing backups and unfinished uploads retained.");
        }
    }
    const auto queued_note=game.name+(local_only?L" · Waiting for active work before local play…":L" · Play queued until the current operation finishes…");
    if(!co_await wait_for_profile_work(queued_note))co_return;
    const auto note=targets_note_.Text();
    if(note==queued_note || note==L"A game launch is already waiting. Let the current request finish before choosing Play again.")targets_note_.Text(L"");
    using namespace Windows::Data::Json;
    JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"read"));request.Insert(L"target_id",JsonValue::CreateStringValue(game.id));
    if(game.id.starts_with(L"dolphin-wii:00010004"))request.Insert(L"scan",JsonObject::Parse(to_hstring(windows_discovery_request())));
    const auto bytes=to_string(request.Stringify());const auto profile=profile_directory();const apartment_context ui;
    profile_job_busy_=true;owns_profile_work=true;
    co_await resume_background();const auto result=saveborne::profile_launch_settings(profile,bytes);co_await ui;
    finish_read();if(closing_ || quit_requested_)co_return;
    if(result.code){show_error(L"Game could not be launched",launch_setup_error(result.code));co_return;}
    const auto state=JsonObject::Parse(result.json);std::wstring id;
    const bool registered=state.GetNamedValue(L"binding").ValueType()==JsonValueType::Object;
    const bool repair=registered && !state.GetNamedObject(L"binding").GetNamedBoolean(L"program_ready",true);
    const bool missing_game=registered && dolphin_needs_game(game.emulator,
        std::wstring(state.GetNamedObject(L"binding").GetNamedString(L"executable")),
        state.GetNamedObject(L"binding").GetNamedArray(L"arguments"));
    const bool missing_arguments=registered && state.GetNamedObject(L"binding").GetNamedBoolean(L"repair_arguments",false);
    if((repair || missing_arguments || (missing_game && local_only)) && game.has_save){
        auto updated=std::make_shared<std::wstring>();
        co_await configure_game_launch(game,false,updated);
        if(closing_ || quit_requested_ || updated->empty())co_return;
        id=*updated;
    }else if(!registered || repair || missing_game){
        id=std::wstring(co_await automatic_steam_launch(game));if(closing_ || quit_requested_ || id.empty())co_return;
    }else id=state.GetNamedObject(L"binding").GetNamedString(L"id");
    if(!launch_id_valid(id))throw_hresult(E_INVALIDARG);
    const auto helper=launch_helper_path();saveborne::PinnedLocalDirectory pin;if(!pin.open(helper.parent_path()))throw_hresult(E_FAIL);
    const auto arguments=L"--launch-id "+id+(local_only?L" --local-only":L"");
    if(reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",helper.c_str(),arguments.c_str(),helper.parent_path().c_str(),SW_SHOWNORMAL))<=32)throw_hresult(E_FAIL);
    record_event(L"Registered game launch handed to the guarded session helper.");
    }catch(...){finish_read();if(closing_ || quit_requested_)co_return;show_error(L"Game could not be launched",L"The registered launch could not be started. Review Launch setup for this game.");}
}
