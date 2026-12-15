static std::wstring platform_name(std::wstring const& key) {
    if(key==L"switch")return L"Nintendo Switch";if(key==L"switch-2")return L"Nintendo Switch 2";if(key==L"switch-store")return L"Nintendo Switch / Switch 2";
    if(key==L"wii-u") return L"Wii U";if(key==L"wii") return L"Wii";if(key==L"3ds") return L"Nintendo 3DS";
    if(key==L"psp") return L"PSP";if(key==L"ps3") return L"PlayStation 3";if(key==L"vita") return L"PlayStation Vita";
    if(key==L"n64")return L"Nintendo 64";if(key==L"gamecube")return L"GameCube";if(key==L"ds")return L"Nintendo DS";
    if(key==L"nes")return L"NES";if(key==L"snes")return L"Super Nintendo";if(key==L"gb")return L"Game Boy";if(key==L"gbc")return L"Game Boy Color";if(key==L"gba")return L"Game Boy Advance";
    if(key==L"ps1" || key==L"psx")return L"PlayStation";if(key==L"ps2")return L"PlayStation 2";if(key==L"ps4")return L"PlayStation 4";
    if(key==L"ps5")return L"PlayStation 5";
    if(key==L"xbox")return L"Xbox";if(key==L"xbox-360")return L"Xbox 360";if(key==L"dreamcast")return L"Dreamcast";if(key==L"saturn")return L"Sega Saturn";
    if(!key.empty())return key; // Preserve unfamiliar catalog metadata instead of hiding it.
    return L"Not identified";
}
static std::wstring display_platform(std::wstring key,std::wstring_view runtime){
    // Display fallback only; this never creates a title identity or save authority.
    if(key.empty() && runtime==L"WiiCompiled")key=L"wii";
    return key;
}
void open_game_location(LibraryGame const& game) {
    try {
        const auto folder=game.kind==L"FILE"?std::filesystem::path(game.path).parent_path():std::filesystem::path(game.path);
        saveborne::PinnedLocalDirectory pin;
        if(!pin.open(folder) || reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",folder.c_str(),nullptr,nullptr,SW_SHOWNORMAL))<=32)
            show_error(L"Save location unavailable",L"Could not open this game's local save folder. Its files were not changed.");
    } catch(...) {show_error(L"Save location unavailable",L"Could not open this game's local save folder.");}
}
fire_and_forget load_game_artwork(LibraryGame game) {
    const auto lifetime=get_strong();const auto ticket=++artwork_generation_;
    if(closing_ || !library_artwork_) co_return;
    // Keep an already displayed image for this game until its replacement has
    // decoded. Changing games clears it immediately to avoid showing wrong art.
    const bool replacing=displayed_artwork_game_==game.id && library_artwork_.Source();
    if(!replacing){library_artwork_.Source(nullptr);library_artwork_.Visibility(Visibility::Collapsed);artwork_placeholder_.Visibility(Visibility::Visible);}
    if(game.artwork.empty()) {resolve_artwork(game);co_return;}
    const wchar_t* stage=L"checking the cached image";bool unavailable_cache=false;
    try {
        // Normalize paths written by older builds before passing them to WinRT.
        auto path=std::filesystem::path(game.artwork);path.make_preferred();
        saveborne::PinnedLocalDirectory pin;if(!pin.open(path.parent_path())){const auto attributes=GetFileAttributesW(path.c_str());const auto error=GetLastError();unavailable_cache=attributes==INVALID_FILE_ATTRIBUTES && (error==ERROR_FILE_NOT_FOUND || error==ERROR_PATH_NOT_FOUND);throw_hresult(E_ACCESSDENIED);}
        const auto attributes=GetFileAttributesW(path.c_str());if(attributes==INVALID_FILE_ATTRIBUTES)throw_last_error();if(attributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY))throw_hresult(E_ACCESSDENIED);
        stage=L"opening the cached image";const auto file=co_await Windows::Storage::StorageFile::GetFileFromPathAsync(path.wstring());
        if(closing_ || ticket!=artwork_generation_)co_return;
        const auto properties=co_await file.GetBasicPropertiesAsync();if(closing_ || ticket!=artwork_generation_)co_return;unavailable_cache=properties.Size()==0;if(unavailable_cache || properties.Size()>16*1024*1024)throw_hresult(E_INVALIDARG);
        stage=L"reading the image";const auto stream=co_await file.OpenReadAsync();
        if(closing_ || ticket!=artwork_generation_)co_return;
        Media::Imaging::BitmapImage bitmap;bitmap.DecodePixelWidth(640);
        stage=L"decoding the image";
        co_await bitmap.SetSourceAsync(stream);
        stage=L"displaying the image";
        if(!closing_ && ticket==artwork_generation_) {unavailable_artwork_attempted_.erase(game.id);displayed_artwork_game_=game.id;art_crop_x_=game.crop_x;art_crop_y_=game.crop_y;library_artwork_.Source(bitmap);place_artwork();library_artwork_.Visibility(Visibility::Visible);artwork_placeholder_.Visibility(Visibility::Collapsed);}
    } catch(hresult_error const& error) {if(!closing_ && ticket==artwork_generation_){
        if(unavailable_cache || error.code().value==HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) || error.code().value==HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND)){
            const auto row=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& current){return current.id==game.id && current.artwork==game.artwork && current.crop_x==game.crop_x && current.crop_y==game.crop_y;});
            if(row!=library_data_.end()){
                // Retain the choice/crop until the existing worker commits a
                // replacement. One attempt per failed path avoids retry loops.
                auto [attempt,inserted]=unavailable_artwork_attempted_.try_emplace(game.id,game.artwork);
                if(inserted || attempt->second!=game.artwork){attempt->second=game.artwork;artwork_attempted_.erase(game.id);record_event(L"Cached artwork is unavailable; automatic lookup queued.");}
                resolve_artwork(game);
            }
        }else{const auto reason=std::wstring(stage)+L" ("+std::to_wstring(error.code().value)+L")";record_event(L"Artwork loading failed while "+reason);show_error(L"Artwork could not be displayed",L"Artwork failed while "+reason+L". Any currently displayed image was kept.");}
    }}
    catch(...) {if(!closing_ && ticket==artwork_generation_)record_event(L"Selected artwork could not be decoded; current image retained.");}
}
fire_and_forget edit_game(LibraryGame game,Windows::Data::Json::JsonObject change) {
    const auto lifetime=get_strong();using namespace Windows::Data::Json;
    const auto operation=change.GetNamedString(L"operation");
    const bool presentation=operation==L"rename" || operation==L"artwork";
    if(closing_ || quit_requested_ || presentation_edit_busy_ || demo_mode || workspace_state_!=WorkspaceState::Ready) co_return;
    if(!presentation && !co_await wait_for_profile_work(L"Game settings queued after the current transfer…"))co_return;
    bool owned=false;
    const auto finish=[this,presentation,&owned]{if(!owned)return;owned=false;if(presentation)presentation_edit_busy_=false;else finish_profile_job();};
    try {
        if(change.GetNamedString(L"operation")==L"enabled" && change.GetNamedBoolean(L"enabled")) {
            if(game.id.starts_with(L"xemu:") || game.id.starts_with(L"xenia:") || game.id.starts_with(L"quiver:")) {
                ContentDialog consent;consent.XamlRoot(window_.Content().XamlRoot());consent.Title(box_value(L"Enable this save store?"));
                consent.Content(label(L"This adapter requires explicit opt-in. Confirm that its save scope is correct and configure the game's executable in Properties before backing it up.",14));consent.PrimaryButtonText(L"Enable");consent.CloseButtonText(L"Cancel");
                if(co_await consent.ShowAsync()!=ContentDialogResult::Primary || closing_) co_return;
            }
        }
        if(closing_ || quit_requested_ || presentation_edit_busy_)co_return;
        if(!presentation && !co_await wait_for_profile_work(L"Game settings queued after the current transfer…"))co_return;
        if(presentation)presentation_edit_busy_=true;else profile_job_busy_=true;owned=true;
        const auto directory=profile_directory();const apartment_context ui;const auto edit_bytes=to_string(change.Stringify());
        co_await resume_background();auto result=presentation?saveborne::profile_presentation_edit(directory,edit_bytes):saveborne::profile_target_settings(directory,"{\"action\":\"read\"}");co_await ui;
        if(closing_){finish();co_return;}
        if(!presentation && result.code==0) {
            const auto view=JsonObject::Parse(result.json);JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"edit"));
            request.Insert(L"expected_revision",view.GetNamedObject(L"revision"));request.Insert(L"change",change);
            const auto bytes=to_string(request.Stringify());co_await resume_background();result=saveborne::profile_target_settings(directory,bytes);co_await ui;
        }
        finish();if(closing_)co_return;
        if(result.code!=0) {show_error(L"Game settings not saved",target_settings_error(result.code));co_return;}
        if(operation==L"rename" && change.GetNamedValue(L"name").ValueType()==JsonValueType::String){
            const std::wstring name(change.GetNamedString(L"name"));
            for(auto& row:library_data_)if(row.id==game.id)row.name=name;
            if(target_busy_)inventory_refresh_pending_=true;
            filter_library();record_event(L"Game renamed. Synchronization state unchanged.");co_return;
        }
        if(change.GetNamedString(L"operation")==L"hide"){
            // Remove presentation immediately; hiding does not need another
            // installation/filesystem scan or artwork download.
            hidden_library_ids_.insert(game.id);library_list_.ItemsSource(nullptr);std::erase_if(library_data_,[&](const auto& row){return row.id==game.id;});filter_library();record_event(L"Entry removed from library; save files and backups retained.");co_return;
        }
        if(change.GetNamedString(L"operation")==L"restore_hidden")hidden_library_ids_.erase(std::wstring(change.GetNamedString(L"id")));
        record_event(L"Game settings saved. Save contents unchanged.");
        if(target_busy_) inventory_refresh_pending_=true;else start_target_import({},TargetReadMode::Windows);
    } catch(...) {finish();if(!closing_)show_error(L"Game settings not saved",L"Could not complete the edit. Existing save files were not changed.");}
}
fire_and_forget remove_library_game(LibraryGame game){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;
    try{
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Remove from library?"));StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));form.Children().Append(label(L"Save files and backups stay in place. Synchronization stops for this entry. Restore it later from Games → More → Hidden games.",14));dialog.Content(form);dialog.PrimaryButtonText(L"Remove");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);
    if(co_await dialog.ShowAsync()!=ContentDialogResult::Primary || closing_ || quit_requested_)co_return;using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"hide"));change.Insert(L"id",JsonValue::CreateStringValue(game.id));change.Insert(L"name",JsonValue::CreateStringValue(game.name));edit_game(game,change);
    }catch(...){if(!closing_ && !quit_requested_)show_error(L"Entry was not removed",L"Could not complete the removal confirmation. Close any other Saveborne dialog and try again. Save files and backups were kept.");}
}
fire_and_forget show_hidden_games(){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || !profile_mode_)co_return;
    try{const auto profile=profile_directory();const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");co_await ui;if(closing_)co_return;if(result.code){show_error(L"Hidden games unavailable",target_settings_error(result.code));co_return;}
        const auto hidden=Windows::Data::Json::JsonObject::Parse(result.json).GetNamedObject(L"hidden_targets");std::vector<std::wstring> ids;ComboBox choice;choice.HorizontalAlignment(HorizontalAlignment::Stretch);for(const auto& row:hidden){ids.emplace_back(row.Key());choice.Items().Append(box_value(row.Value().GetString()));}
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Hidden games"));dialog.CloseButtonText(L"Close");dialog.DefaultButton(ContentDialogButton::Close);StackPanel form;form.Spacing(12);form.Children().Append(label(ids.empty()?L"No entries have been removed from the library.":L"Restore an entry with its previous synchronization setting. Save files and backups stay in place.",14));if(!ids.empty()){choice.SelectedIndex(0);form.Children().Append(choice);dialog.PrimaryButtonText(L"Restore");}dialog.Content(form);
        if(co_await dialog.ShowAsync()==ContentDialogResult::Primary && choice.SelectedIndex()>=0){using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"restore_hidden"));change.Insert(L"id",JsonValue::CreateStringValue(ids.at(choice.SelectedIndex())));edit_game(LibraryGame{},change);}
    }catch(...){if(closing_)co_return;show_error(L"Hidden games unavailable",L"Could not read the library settings. Existing files were kept.");}
}
fire_and_forget rename_game(LibraryGame game) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || presentation_edit_busy_ || demo_mode) co_return;
    try{
    TextBox name;name.Text(game.name);name.MaxLength(512);name.Header(box_value(L"Game name"));
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Rename game"));dialog.Content(name);dialog.PrimaryButtonText(L"Rename");dialog.SecondaryButtonText(L"Use detected name");dialog.CloseButtonText(L"Cancel");
    const auto answer=co_await dialog.ShowAsync();if(closing_ || quit_requested_ || answer==ContentDialogResult::None) co_return;
    using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"rename"));change.Insert(L"id",JsonValue::CreateStringValue(game.id));
    change.Insert(L"name",answer==ContentDialogResult::Secondary?JsonValue::CreateNullValue():JsonValue::CreateStringValue(name.Text()));edit_game(game,change);
    }catch(...){if(!closing_ && !quit_requested_)show_error(L"Game was not renamed",L"Could not complete the rename dialog. Close any other Saveborne dialog and try again. Save files were kept.");}
}
fire_and_forget change_local_game_artwork(LibraryGame game,bool reposition=false) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || artwork_edit_busy_)co_return;
    bool owned=false;
    try {
        using namespace Windows::Data::Json;
        std::filesystem::path path(game.artwork);
        if(!reposition){
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());
            for(const auto extension:{L".png",L".jpg",L".jpeg"})picker.FileTypeFilter().Append(extension);
            const auto selected=co_await picker.PickSingleFileAsync();
            if(closing_ || quit_requested_ || !selected)co_return;
            path=std::wstring(selected.Path());
        }
        // Keep the preview and the cached original tied to the same file.
        path.make_preferred();
        saveborne::PinnedLocalDirectory pin;
        HANDLE raw=INVALID_HANDLE_VALUE;
        if(!pin.open(path.parent_path()) || !saveborne::open_relative_file(pin.leaf_handle(),path.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,raw))throw_hresult(E_ACCESSDENIED);
        winrt::handle file_pin{raw};
        LARGE_INTEGER size{};
        if(!GetFileSizeEx(raw,&size) || size.QuadPart<=0 || size.QuadPart>16*1024*1024)throw_hresult(E_INVALIDARG);
        const auto file=co_await Windows::Storage::StorageFile::GetFileFromPathAsync(path.wstring());
        const auto stream=co_await file.OpenReadAsync();
        Media::Imaging::BitmapImage bitmap;bitmap.DecodePixelWidth(640);
        co_await bitmap.SetSourceAsync(stream);
        if(closing_ || quit_requested_)co_return;
        if(bitmap.PixelWidth()<=0 || bitmap.PixelHeight()<=0)throw_hresult(E_INVALIDARG);
        Canvas frame;frame.Width(352);frame.Height(198);
        Media::RectangleGeometry clip;clip.Rect(Windows::Foundation::Rect{0,0,352,198});frame.Clip(clip);
        Image preview;preview.Source(bitmap);frame.Children().Append(preview);
        const bool horizontal=bitmap.PixelWidth()*9>bitmap.PixelHeight()*16;
        Slider slider;slider.Minimum(0);slider.Maximum(100);slider.StepFrequency(1);
        slider.Header(box_value(horizontal?L"Horizontal position":L"Vertical position"));
        slider.Value(reposition?100*(horizontal?game.crop_x:game.crop_y):50);
        auto update=[preview,bitmap,horizontal](double value){
            position_artwork(preview,bitmap,352,198,horizontal?value/100:0.5,horizontal?0.5:value/100);
        };
        update(slider.Value());
        slider.ValueChanged([update](auto const&,auto const& args){update(args.NewValue());});
        StackPanel form;form.Spacing(12);form.Children().Append(frame);
        if(bitmap.PixelWidth()*9!=bitmap.PixelHeight()*16){
            form.Children().Append(slider);
            Button center;center.Content(box_value(L"Center"));center.Click([slider](auto const&,auto const&){slider.Value(50);});
            form.Children().Append(center);
        }
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Position artwork"));
        dialog.Content(form);dialog.PrimaryButtonText(L"Apply artwork");dialog.CloseButtonText(L"Cancel");
        const auto answer=co_await dialog.ShowAsync();
        if(closing_ || quit_requested_ || answer!=ContentDialogResult::Primary)co_return;
        if(artwork_edit_busy_){show_error(L"Artwork busy",L"Wait for the other artwork change to finish and try again.");co_return;}
        auto request=artwork_request(L"local_image",game);
        request.Insert(L"path",JsonValue::CreateStringValue(path.wstring()));
        request.Insert(L"expected_path",JsonValue::CreateStringValue(game.artwork));
        JsonArray previous;previous.Append(JsonValue::CreateNumberValue(game.crop_x));previous.Append(JsonValue::CreateNumberValue(game.crop_y));
        request.Insert(L"expected_crop",previous);
        request.Insert(L"crop_x",JsonValue::CreateNumberValue(horizontal?slider.Value()/100:0.5));
        request.Insert(L"crop_y",JsonValue::CreateNumberValue(horizontal?0.5:slider.Value()/100));
        const auto directory=profile_directory();const auto bytes=to_string(request.Stringify());const apartment_context ui;
        artwork_edit_busy_=true;owned=true;
        co_await resume_background();const auto result=saveborne::profile_media(directory,bytes);co_await ui;
        artwork_edit_busy_=false;owned=false;
        if(closing_ || quit_requested_)co_return;
        if(result.code){show_error(L"Artwork was not changed",artwork_error(result.code));co_return;}
        artwork_attempted_.erase(game.id);apply_artwork_result(game.id,JsonObject::Parse(result.json));
    }catch(...){
        if(owned)artwork_edit_busy_=false;
        if(!closing_ && !quit_requested_)show_error(L"Artwork was not changed",L"Choose a readable local PNG or JPEG up to 16 MB.");
    }
}
fire_and_forget game_properties(LibraryGame game) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_)co_return;
    try{
    const auto text=L"Game\n"+game.name+L"\n\nPlatform\n"+platform_name(game.platform)+L"\n\nTitle ID\n"+game.title_id+L"\n\nSave target ID\n"+game.id+L"\n\nSave location\n"+(game.has_save?game.path:std::wstring(L"No save detected yet"))+(game.rom_path.empty()?std::wstring{}:L"\n\nGame file\n"+game.rom_path);
    const auto details=label(text.c_str(),14);details.IsTextSelectionEnabled(true);ScrollViewer scroll;scroll.MaxHeight(420);scroll.Content(details);
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Properties"));dialog.Content(scroll);dialog.PrimaryButtonText(L"Change save location…");dialog.SecondaryButtonText(L"Game executable…");dialog.CloseButtonText(L"Close");
    dialog.IsPrimaryButtonEnabled(workspace_state_==WorkspaceState::Ready && !demo_mode && game.has_save);dialog.IsSecondaryButtonEnabled(workspace_state_==WorkspaceState::Ready && !demo_mode);
    const auto answer=co_await dialog.ShowAsync();
    if(closing_ || quit_requested_)co_return;
    if(answer==ContentDialogResult::Secondary) {choose_game_executable(game.id);co_return;}
    if(answer!=ContentDialogResult::Primary) co_return;
    using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"path_override"));change.Insert(L"id",JsonValue::CreateStringValue(game.id));change.Insert(L"kind",JsonValue::CreateStringValue(game.kind));
    if(game.kind==L"FILE") {Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L"*");const auto file=co_await picker.PickSingleFileAsync();if(closing_ || quit_requested_ || !file) co_return;change.Insert(L"path",JsonValue::CreateStringValue(file.Path()));}
    else {Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());const auto folder=co_await picker.PickSingleFolderAsync();if(closing_ || quit_requested_ || !folder) co_return;change.Insert(L"path",JsonValue::CreateStringValue(folder.Path()));}
    edit_game(game,change);
    }catch(...){if(!closing_ && !quit_requested_)show_error(L"Properties unavailable",L"Could not open Properties or choose a save location. Existing settings and save files were kept.");}
}
fire_and_forget acknowledge_game_warning(LibraryGame game){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;
    if(update_installing_){targets_note_.Text(L"Finish or cancel update preparation before reviewing a previous warning.");co_return;}
    if(warning_review_pending_.exchange(true)){targets_note_.Text(L"A previous session warning is already queued for review.");co_return;}
    struct PendingReview{std::atomic_bool& flag;~PendingReview(){flag=false;}} pending{warning_review_pending_};
    bool owned=false;const auto finish=[this,&owned]{if(owned){owned=false;finish_profile_job();}};
    try{
        const auto queued_note=game.name+L" · Warning review queued until the current operation finishes…";
        if(!co_await wait_for_profile_work(queued_note))co_return;
        const auto note=targets_note_.Text();if(note==queued_note || note==L"A previous session warning is already queued for review.")targets_note_.Text(L"");
        using namespace Windows::Data::Json;const auto profile=profile_directory();JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",JsonValue::CreateStringValue(game.id));const apartment_context ui;profile_job_busy_=true;owned=true;const auto bytes=to_string(read.Stringify());co_await resume_background();auto result=saveborne::profile_launch_settings(profile,bytes);co_await ui;
        if(closing_ || quit_requested_){finish();co_return;}
        if(!result.code){const auto view=JsonObject::Parse(result.json);const auto status=view.GetNamedObject(L"last_status",nullptr);if(!status || status.GetNamedBoolean(L"acknowledged",false) || status.GetNamedNumber(L"stage")!=6 || status.GetNamedNumber(L"code")==0){finish();refresh_background_activity();co_return;}
            JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"acknowledge_status"));request.Insert(L"target_id",JsonValue::CreateStringValue(game.id));request.Insert(L"expected_binding",view.GetNamedObject(L"binding").GetNamedValue(L"id"));request.Insert(L"expected_status_sequence",status.GetNamedValue(L"sequence"));const auto change=to_string(request.Stringify());co_await resume_background();result=saveborne::hold_pending_launch_sync(profile,change);co_await ui;}
        finish();if(closing_ || quit_requested_)co_return;
        if(result.code){show_error(L"Warning was not dismissed",result.code==6?L"A Saveborne launch or transfer is running. Wait for it to finish before dismissing the previous warning.":L"The recorded warning changed. Refresh Activity and review it again. Existing session records and backups were kept.");co_return;}
        set_game_cloud_status(game.id,L"Previous session warning reviewed");record_event(L"Previous session warning acknowledged for "+game.name.substr(0,96)+L". Failure details, session records and backups retained; no synchronization reported.");refresh_background_activity();
    }catch(...){finish();if(closing_ || quit_requested_)co_return;show_error(L"Warning was not dismissed",L"Could not update the previous warning. Existing records and backups were kept.");}
}
MenuFlyout game_menu(LibraryGame game) {
    MenuFlyout menu;const bool ready=workspace_state_==WorkspaceState::Ready && !demo_mode;
    const auto item=[&menu](const wchar_t* text,auto handler,bool enabled=true) {MenuFlyoutItem entry;entry.Text(text);entry.IsEnabled(enabled);entry.Click(handler);menu.Items().Append(entry);};
    // A retained capture belongs to the original launch vault. Keep its retry
    // separate from comparing a fresh save against the current Cloud selection.
    if(queued_game_ids_.contains(game.id))
        item(L"Retry queued upload",[this,game](auto const&,auto const&){retry_game_upload(game);},
            ready && game.enabled && !game.transfer && !retry_requests_.contains(game.id));
    item(L"Synchronize now",[this,game](auto const&,auto const&){back_up_game(game,false,true);},ready && game.enabled);
    item(L"Back up now",[this,game](auto const&,auto const&){back_up_game(game);},ready && game.enabled);
    if((game.status.starts_with(L"Previous session") || game.status.starts_with(L"Previous launch") || game.status.starts_with(L"Previous sync")) && game.severity)item(L"Dismiss previous session warning",[this,game](auto const&,auto const&){acknowledge_game_warning(game);},ready);
    item(L"Back up to cloud…",[this,game](auto const&,auto const&){back_up_game(game,true);},ready && game.enabled);
    item(L"Backup history",[this,game](auto const&,auto const&){show_backup_history(game.id,game.name);},ready);
    item(game.has_save?L"Download cloud backup…":L"Recover cloud save…",[this,game](auto const&,auto const&){download_game_cloud_backup(game);},ready);
    item(L"Restore backup…",[this,game](auto const&,auto const&){show_backup_history(game.id,game.name);},ready && game.has_save);
    item(L"Open save location",[this,game](auto const&,auto const&){open_game_location(game);},!game.path.empty());
    menu.Items().Append(MenuFlyoutSeparator());
    item(game.has_save?L"Play with cloud sync":L"Play",[this,game](auto const&,auto const&){play_registered_game(game);},ready && (game.enabled || !game.has_save));
    item(L"Play with local saves…",[this,game](auto const&,auto const&){play_registered_game(game,true);},ready && game.has_save && game.enabled);
    item(L"Launch setup…",[this,game](auto const&,auto const&){configure_game_launch(game);},ready && (game.enabled || !game.has_save));
    item(L"Add to Steam…",[this,game](auto const&,auto const&){add_game_to_steam(game);},ready && (game.enabled || !game.has_save));
    if(game.id==L"dolphin:retrorewind")item(game.emulator==L"WiiCompiled"?L"Save and NAND stores…":L"Rating file (VR)…",[this,game](auto const&,auto const&){change_retro_rewind_rating(game);},ready);
    menu.Items().Append(MenuFlyoutSeparator());
    item(L"Change artwork…",[this,game](auto const&,auto const&){change_game_artwork(game);},ready);
    if(!game.artwork.empty())item(L"Position artwork…",[this,game](auto const&,auto const&){change_local_game_artwork(game,true);},ready);
    item(L"Rename…",[this,game](auto const&,auto const&){rename_game(game);},ready);
    item(game.enabled?L"Disable synchronization":L"Enable synchronization",[this,game](auto const&,auto const&) {
        using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"enabled"));change.Insert(L"id",JsonValue::CreateStringValue(game.id));change.Insert(L"enabled",JsonValue::CreateBooleanValue(!game.enabled));edit_game(game,change);
    },ready && game.has_save);
    item(L"Remove from library…",[this,game](auto const&,auto const&){remove_library_game(game);},ready);
    menu.Items().Append(MenuFlyoutSeparator());item(L"Properties",[this,game](auto const&,auto const&){game_properties(game);});return menu;
}
