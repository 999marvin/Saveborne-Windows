// App-owned XAML integration checks. No external input, accounts or real saves.
static ContentDialog fixture_dialog_in(DependencyObject root){
    if(const auto dialog=root.try_as<ContentDialog>())return dialog;
    for(int i=0;i<Media::VisualTreeHelper::GetChildrenCount(root);++i)
        if(const auto dialog=fixture_dialog_in(Media::VisualTreeHelper::GetChild(root,i)))return dialog;
    return nullptr;
}
ContentDialog fixture_open_dialog(){
    for(const auto& popup:Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(window_.Content().XamlRoot()))
        if(const auto dialog=fixture_dialog_in(popup.Child()))return dialog;
    return nullptr;
}
static void fixture_invoke(ContentDialog dialog,std::wstring_view caption){
    dialog.UpdateLayout();const auto button=find_fixture_button(dialog,caption);
    if(!button)throw_hresult(E_FAIL);
    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button)
        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
}
Windows::Foundation::IAsyncAction probe_parallel_library_actions(int& stage){
    using namespace Windows::Data::Json;const apartment_context ui;
    workspace_state_=WorkspaceState::Ready;navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));
    LibraryGame active;active.id=L"custom:active-ui";active.name=L"Synthetic active transfer";active.enabled=true;
    LibraryGame other=active;other.id=L"custom:other-ui";other.name=L"Synthetic other game";
    library_data_={active,other};filter_library();
    profile_job_busy_=true;cloud_busy_=true;
    stage=54;rename_game(other);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    auto dialog=fixture_open_dialog();if(!dialog || unbox_value_or<hstring>(dialog.Title(),L"")!=L"Rename game")throw_hresult(E_FAIL);
    dialog.Content().as<TextBox>().Text(L"Renamed while synchronizing");fixture_invoke(dialog,L"Rename");
    for(unsigned i=0;i<500 && (presentation_edit_busy_ || library_data_[1].name!=L"Renamed while synchronizing");++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    if(presentation_edit_busy_ || !profile_job_busy_ || !cloud_busy_ || library_data_[1].name!=L"Renamed while synchronizing")throw_hresult(E_FAIL);
    const auto profile=profile_directory();co_await resume_background();
    const auto persisted=saveborne::profile_media(profile,"{\"action\":\"labels\",\"ids\":[\"custom:other-ui\"]}");co_await ui;
    if(persisted.code || JsonObject::Parse(persisted.json).GetNamedArray(L"labels").GetObjectAt(0).GetNamedString(L"name")!=L"Renamed while synchronizing")throw_hresult(E_FAIL);
    stage=55;show_backup_history(other.id,other.name);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    dialog=fixture_open_dialog();if(!dialog || !profile_job_busy_ || !cloud_busy_)throw_hresult(E_FAIL);
    fixture_invoke(dialog,L"Close");co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    if(fixture_open_dialog() || !profile_job_busy_ || !cloud_busy_ || history_read_busy_)throw_hresult(E_FAIL);
    stage=56;const auto image=std::filesystem::path(saveborne::current_executable()).parent_path()/L"assets"/L"mario-kart.png";
    JsonObject art;art.Insert(L"operation",JsonValue::CreateStringValue(L"artwork"));art.Insert(L"id",JsonValue::CreateStringValue(other.id));art.Insert(L"path",JsonValue::CreateStringValue(image.wstring()));
    const auto art_bytes=to_string(art.Stringify());co_await resume_background();const auto seeded=saveborne::profile_presentation_edit(profile,art_bytes);co_await ui;if(seeded.code)throw_hresult(E_FAIL);
    change_game_artwork(other);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    dialog=fixture_open_dialog();if(!dialog || unbox_value_or<hstring>(dialog.Title(),L"")!=L"Change artwork")throw_hresult(E_FAIL);
    WebView2 web{nullptr};bool search=false;for(const auto& child:dialog.Content().as<StackPanel>().Children()){
        if(const auto view=child.try_as<WebView2>())web=view;
        if(child.try_as<AutoSuggestBox>())search=true;
    }
    if(!web || !search)throw_hresult(E_FAIL);
    bool rendered=false;
    for(unsigned i=0;i<200 && !rendered;++i){
        co_await resume_after(std::chrono::milliseconds(100));co_await ui;
        if(const auto core=web.CoreWebView2())rendered=co_await core.ExecuteScriptAsync(L"document.querySelector('nav') !== null")==L"true";
    }
    if(!rendered || !profile_job_busy_ || !cloud_busy_)throw_hresult(E_FAIL);
    co_await web.CoreWebView2().ExecuteScriptAsync(L"window.chrome.webview.postMessage(JSON.stringify({action:'reset'})); true");
    for(unsigned i=0;i<200 && !dialog.IsPrimaryButtonEnabled();++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    if(!dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);fixture_invoke(dialog,L"Apply artwork");
    for(unsigned i=0;i<500 && (fixture_open_dialog() || artwork_edit_busy_);++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    co_await resume_background();const auto reset=saveborne::profile_media(profile,"{\"action\":\"cached\",\"target\":{\"id\":\"custom:other-ui\",\"name\":\"Synthetic other game\",\"title_id\":\"\",\"platform\":\"\"}}");co_await ui;
    if(reset.code || !JsonObject::Parse(reset.json).GetNamedString(L"path").empty())throw_hresult(E_FAIL);
    if(fixture_open_dialog() || !profile_job_busy_ || !cloud_busy_ || artwork_edit_busy_)throw_hresult(E_FAIL);
    cloud_busy_=false;finish_profile_job();
}
Window interaction_supervisor_{nullptr};
Windows::Foundation::IAsyncAction probe_recovery_game_picker(int& stage){
    const apartment_context ui;stage=90;startup_error=290;
    std::vector<std::pair<LibraryGame,std::wstring>> entries;
    for(unsigned i=0;i<64;++i){LibraryGame game;game.id=L"cemu:synthetic-"+std::to_wstring(i);game.name=i==63?L"Last matched game":L"Game "+std::to_wstring(i);entries.emplace_back(game,L"Backup recorded on another device");}
    const auto picker=vault_recovery_picker(std::move(entries));const auto shown=picker.dialog.ShowAsync();
    co_await resume_after(std::chrono::milliseconds(80));co_await ui;picker.choices.UpdateLayout();
    if(picker.dialog.IsPrimaryButtonEnabled() || picker.choices.Items().Size()!=64 || picker.choices.ActualHeight()>321)throw_hresult(E_FAIL);
    stage=91;startup_error=291;picker.choices.ScrollIntoView(picker.choices.Items().GetAt(63));co_await resume_after(std::chrono::milliseconds(80));co_await ui;picker.choices.UpdateLayout();
    const auto last=picker.choices.ContainerFromIndex(63).try_as<ListViewItem>();if(!last || std::abs(last.ActualHeight()-64)>1)throw_hresult(E_FAIL);
    stage=92;startup_error=292;picker.search.Text(L"last matched");co_await resume_after(std::chrono::milliseconds(30));co_await ui;
    if(picker.choices.Items().Size()!=1 || picker.visible->size()!=1 || picker.visible->at(0)!=63 || picker.choices.Height()!=64 || picker.dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);
    picker.choices.SelectedIndex(0);co_await resume_after(std::chrono::milliseconds(20));co_await ui;
    if(!picker.dialog.IsPrimaryButtonEnabled() || picker.rows->at(picker.visible->at(0)).first.id!=L"cemu:synthetic-63")throw_hresult(E_FAIL);
    stage=93;startup_error=293;picker.search.Text(L"no matching fixture");co_await resume_after(std::chrono::milliseconds(30));co_await ui;
    if(picker.choices.Items().Size() || picker.dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);
    fixture_invoke(picker.dialog,L"Cancel");if(co_await shown!=ContentDialogResult::None)throw_hresult(E_FAIL);startup_error=0;
}
Windows::Foundation::IAsyncAction probe_device_pairing_host(int& stage){
    using namespace Windows::Data::Json;const apartment_context ui;
    const auto profile=profile_directory(),root=profile.parent_path(),other=root/L"PairedDevice";
    const auto read=[](auto const& path){std::ifstream input(saveborne::native_local_path(path),std::ios::binary);if(!input)throw_hresult(E_FAIL);return std::vector<char>{std::istreambuf_iterator<char>(input),{}};};
    const auto source_key=read(profile/L"profile-key.dpapi");
    const bool previous=device_setup_probe;device_setup_probe=true;
    struct RestoreMode{bool old;~RestoreMode(){App::device_setup_probe=old;}} restore{previous};
    const auto invoke=[](FrameworkElement element){Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(element).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();};
    const auto wait_code=[&]() -> Windows::Foundation::IAsyncAction {
        for(unsigned i=0;i<500 && device_pairing_code_.Text().empty();++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
        if(!valid_short_device_code(device_pairing_code_.Text()) || device_pairing_code_box_.Visibility()!=Visibility::Visible || !profile_job_busy_ || !device_enrollment_view_ || device_enrollment_view_->finished)throw_hresult(E_FAIL);
    };
    const auto wait_finished=[&]() -> Windows::Foundation::IAsyncAction {
        for(unsigned i=0;i<500 && (profile_job_busy_ || !device_enrollment_view_->finished);++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
        if(profile_job_busy_ || !device_enrollment_view_->finished || device_enrollment_cancel_ || device_pairing_code_box_.Visibility()!=Visibility::Collapsed || !device_pairing_code_.Text().empty() || device_enrollment_view_->timer.IsRunning())throw_hresult(E_FAIL);
    };
    stage=71;startup_error=271;navigation_.SelectedItem(navigation_.MenuItems().GetAt(2));update_device_pairing_controls();
    invoke(device_pairing_start_);co_await wait_code();
    stage=72;startup_error=272;SensitiveDeviceRequest request;JsonObject model;model.Insert(L"code",JsonValue::CreateStringValue(device_pairing_code_.Text()));model.Insert(L"device",JsonValue::CreateStringValue(L"Synthetic handheld"));model.Insert(L"consent",JsonValue::CreateBooleanValue(true));JsonArray interfaces;interfaces.Append(JsonValue::CreateStringValue(L"127.0.0.1"));model.Insert(L"interfaces",interfaces);request.value=to_string(model.Stringify());
    co_await resume_background();const auto joined=saveborne::create_profile_from_device_code(other,request.value,nullptr);co_await ui;
    if(joined.code)throw_hresult(E_FAIL);co_await wait_finished();
    if(device_pairing_status_.Text()!=L"Paired with Synthetic handheld. Sign in to Google Drive on that device and choose this same vault. It appears in cloud backups after its first upload." || read(profile/L"profile-key.dpapi")!=source_key || read(other/L"profile-key.dpapi")==source_key)throw_hresult(E_FAIL);
    stage=73;startup_error=273;co_await resume_background();const auto first=saveborne::export_profile_recovery_key(profile,root/L"pairing-host.key",true),second=saveborne::export_profile_recovery_key(other,root/L"pairing-device.key",true);co_await ui;
    if(first.code || second.code || read(root/L"pairing-host.key")!=read(root/L"pairing-device.key"))throw_hresult(E_FAIL);
    stage=74;startup_error=274;invoke(device_pairing_start_);co_await wait_code();invoke(device_pairing_cancel_);co_await wait_finished();
    stage=75;startup_error=275;invoke(device_pairing_start_);co_await wait_code();navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));co_await wait_finished();
    if(read(profile/L"profile-key.dpapi")!=source_key)throw_hresult(E_FAIL);startup_error=0;
}
Windows::Foundation::IAsyncAction probe_device_pairing_join(int& stage){
    const apartment_context ui;stage=76;startup_error=276;
    const auto source=profile_directory(),root=source.parent_path(),destination=root/L"JoinedThroughUi";
    const auto original_profile=initial_profile;const bool original_mode=device_setup_probe;device_setup_probe=true;
    struct RestoreMode{bool old;~RestoreMode(){App::device_setup_probe=old;}} restore{original_mode};
    struct HostState{std::mutex mutex;SensitiveDeviceCode code;std::atomic<bool> finished=false;std::uint32_t result=7;};
    struct Host{std::shared_ptr<HostState> state=std::make_shared<HostState>();std::shared_ptr<void> cancel{saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy};std::jthread worker;~Host(){if(cancel)saveborne_cloud_cancel_request(cancel.get());if(worker.joinable())worker.join();}} host;
    if(!host.cancel)throw_hresult(E_OUTOFMEMORY);
    host.worker=std::jthread([state=host.state,cancel=host.cancel,source]{
        const auto ready=[](void* context,const wchar_t* code,std::size_t count)noexcept->std::uint32_t{try{auto& value=*static_cast<HostState*>(context);std::lock_guard lock(value.mutex);value.code.value.assign(code,count);return 0;}catch(...){return 1;}};
        state->result=saveborne::share_profile_device_code(source,R"({"ip":"127.0.0.1","device":"Synthetic desktop","consent":true,"short_code":true})",cancel.get(),ready,state.get()).code;state->finished=true;
    });
    initial_profile=destination.wstring();update_workspace_state(WorkspaceState::MissingProfile);navigation_.SelectedItem(navigation_.MenuItems().GetAt(2));
    bool ready=false;for(unsigned i=0;i<500 && !ready;++i){
        {std::lock_guard lock(host.state->mutex);if(!host.state->code.value.empty()){device_pairing_input_.Text(host.state->code.value);ready=true;}}
        if(!ready){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    }
    if(!ready){startup_error=host.state->finished?1000+host.state->result:279;throw_hresult(E_FAIL);}
    // TextChanged is dispatched by XAML; allow the real validation handler to
    // enable Connect before invoking its automation peer.
    co_await resume_after(std::chrono::milliseconds(30));co_await ui;
    startup_error=280;if(!device_pairing_connect_.IsEnabled() || std::filesystem::exists(destination))throw_hresult(E_FAIL);
    stage=77;startup_error=277;Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(device_pairing_connect_).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    for(unsigned i=0;i<1000 && (profile_job_busy_ || !device_enrollment_view_ || !device_enrollment_view_->finished || !host.state->finished);++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    if(profile_job_busy_ || !device_enrollment_view_->finished || !host.state->finished || host.state->result || workspace_state_!=WorkspaceState::Ready || !device_pairing_input_.Text().empty() || navigation_.SelectedItem()!=navigation_.MenuItems().GetAt(1) || device_pairing_status_.Text()!=L"Device connected. Continue in Cloud to sign in and choose your existing vault.")throw_hresult(E_FAIL);
    stage=78;startup_error=278;const auto read=[](auto const& path){std::ifstream input(saveborne::native_local_path(path),std::ios::binary);if(!input)throw_hresult(E_FAIL);return std::vector<char>{std::istreambuf_iterator<char>(input),{}};};
    co_await resume_background();const auto exported=saveborne::export_profile_recovery_key(destination,root/L"pairing-joined.key",true);co_await ui;
    if(exported.code || read(root/L"pairing-host.key")!=read(root/L"pairing-joined.key") || read(source/L"profile-key.dpapi")==read(destination/L"profile-key.dpapi"))throw_hresult(E_FAIL);
    initial_profile=original_profile;update_workspace_state(WorkspaceState::Ready);navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));startup_error=0;
}
Windows::Foundation::IAsyncAction probe_queued_smart_sync(int& stage){
    const apartment_context ui;stage=61;startup_error=261;
    profile_job_busy_=true;cloud_busy_=true;
    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(library_smart_sync_)
        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    if(!smart_sync_running_ || library_smart_sync_.IsEnabled() || smart_sync_stop_.Visibility()!=Visibility::Visible || library_smart_sync_status_.Text().empty())throw_hresult(E_FAIL);
    stage=63;startup_error=263;
    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(smart_sync_stop_)
        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    for(unsigned i=0;i<100 && smart_sync_running_;++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    stage=62;startup_error=262;if(smart_sync_running_ || !profile_job_busy_ || !cloud_busy_ || !library_smart_sync_.IsEnabled() || smart_sync_stop_.Visibility()!=Visibility::Collapsed || cloud_cancel_ || library_smart_sync_status_.Text()!=L"Queued SmartSync cancelled. The current operation continues.")throw_hresult(E_FAIL);
    cloud_busy_=false;finish_profile_job();startup_error=0;
}
static TextBox fixture_textbox(DependencyObject root,std::wstring_view placeholder){
    if(const auto field=root.try_as<TextBox>();field && field.PlaceholderText()==placeholder)return field;
    for(int i=0;i<Media::VisualTreeHelper::GetChildrenCount(root);++i)
        if(const auto field=fixture_textbox(Media::VisualTreeHelper::GetChild(root,i),placeholder))return field;
    return nullptr;
}
Windows::Foundation::IAsyncOperation<ContentDialog> await_fixture_dialog(std::wstring title){
    const apartment_context ui;
    for(unsigned i=0;i<500;++i){
        if(const auto dialog=fixture_open_dialog();dialog && unbox_value_or<hstring>(dialog.Title(),L"")==title)co_return dialog;
        co_await resume_after(std::chrono::milliseconds(10));co_await ui;
    }
    co_return nullptr;
}
Windows::Foundation::IAsyncAction probe_recovery_destinations(std::filesystem::path root){
    const apartment_context ui;const auto destination=root/L"SecondDeviceSaves/NewEmulator/user/saves/new-slot.sav";
    const auto source=root/L"CachyOS/slot.sav";
    const auto read=[](auto const& path){std::ifstream input(saveborne::native_local_path(std::filesystem::path(path)),std::ios::binary);if(!input)throw_hresult(E_FAIL);return std::vector<char>{std::istreambuf_iterator<char>(input),{}};};
    const auto original=read(source),key=read(profile_directory()/L"profile-key.dpapi"),cipher=read(fixture_snapshot);
    startup_error=471;auto review=co_await await_fixture_dialog(L"Review save destinations");
    if(!review || review.IsPrimaryButtonEnabled() || std::filesystem::exists(destination))throw_hresult(E_FAIL);
    fixture_invoke(review,L"Choose save location…");
    startup_error=472;auto setup=co_await await_fixture_dialog(L"Set up save location");if(!setup)throw_hresult(E_FAIL);
    const auto field=fixture_textbox(setup,L"Full local save filename");if(!field)throw_hresult(E_FAIL);
    field.Text(destination.wstring());fixture_invoke(setup,L"Save locations");
    startup_error=473;review=co_await await_fixture_dialog(L"Review save destinations");
    if(!review || !review.IsPrimaryButtonEnabled() || std::filesystem::exists(destination.parent_path()))throw_hresult(E_FAIL);
    fixture_invoke(review,L"Restore selected games");
    startup_error=474;
    for(unsigned i=0;i<500 && (profile_job_busy_ || target_busy_);++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    if(profile_job_busy_ || target_busy_ || cloud_status_.Text()!=L"Selected saves restored. Previous saves and the downloaded backup were retained.")throw_hresult(E_FAIL);
    if(read(destination)!=original || read(source)!=original || read(fixture_snapshot)!=cipher || read(profile_directory()/L"profile-key.dpapi")!=key)throw_hresult(E_FAIL);
}
Windows::Foundation::IAsyncAction probe_tray_lifecycle(int& stage){
    const apartment_context ui;HWND native{};check_hresult(window_.as<::IWindowNative>()->get_WindowHandle(&native));
    GUID unique{};check_hresult(CoCreateGuid(&unique));tray_=std::make_unique<saveborne::TrayIcon>(unique);
    const auto weak=get_weak();
    stage=57;startup_error=200+stage;if(!tray_->install(native,[weak]{if(const auto app=weak.get())app->show_main_window();},[]{},
        [weak]{if(const auto app=weak.get())app->quit_saveborne();},[]{}))throw_hresult(E_FAIL);
    SendMessageW(native,WM_CLOSE,0,0);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    if(closing_ || IsWindowVisible(native) || !tray_->available())throw_hresult(E_FAIL);
    // Exercise our own shell-notification handler, without targeting a taskbar
    // on another monitor or injecting external input.
    stage=58;startup_error=200+stage;SendMessageW(native,WM_APP+0x534,0,MAKELPARAM(NIN_SELECT,1));
    co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    if(closing_ || !IsWindowVisible(native))throw_hresult(E_FAIL);
    const auto point=window_.AppWindow().Position();interaction_supervisor_=Window();
    interaction_supervisor_.Title(L"Saveborne · Synthetic UI test supervisor");
    interaction_supervisor_.Content(label(L"Checking synthetic Quit. No real saves or accounts are in use.",14));
    interaction_supervisor_.AppWindow().MoveAndResize({point.X+12,point.Y+12,520,160});interaction_supervisor_.Activate();show_main_window();
    LibraryGame game;game.id=L"custom:other-ui";game.name=L"Synthetic review";
    stage=59;startup_error=200+stage;review_cloud_conflict(game,L"Synthetic review only; no cloud connection.");
    co_await resume_after(std::chrono::milliseconds(80));co_await ui;
    auto dialog=fixture_open_dialog();if(!dialog || !cloud_busy_ || !profile_job_busy_)throw_hresult(E_FAIL);
    wchar_t hidden[2]{};
    if(GetEnvironmentVariableW(L"SAVEBORNE_UI_QUIT_HIDDEN",hidden,2)==1 && hidden[0]==L'1'){
        SendMessageW(native,WM_CLOSE,0,0);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        if(closing_ || IsWindowVisible(native))throw_hresult(E_FAIL);
    }
    const auto closed=std::make_shared<bool>(false),expected=std::make_shared<bool>(true);window_.Closed([this,closed,expected](auto const&,auto const&){
        *closed=true;
        // The last WinUI window can end its message loop before an awaiting
        // continuation resumes. Validate the actual terminal state here too.
        if(*expected && closing_ && quit_requested_ && !cloud_busy_ && !profile_job_busy_)startup_error=0;
    });
    stage=60;startup_error=200+stage;quit_saveborne();
    for(unsigned i=0;i<200 && !*closed;++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
    if(!*closed){*expected=false;dialog.Hide();throw_hresult(E_FAIL);}
    if(!closing_ || !quit_requested_ || cloud_busy_ || profile_job_busy_)throw_hresult(E_FAIL);
    tray_.reset();
}

Windows::Foundation::IAsyncAction probe_artwork_copy_dialog(int& stage){
    const apartment_context ui;stage=80;startup_error=280;
    if(profile_job_busy_ || device_pairing_artwork_.IsChecked().Value())throw_hresult(E_FAIL);
    workspace_state_=WorkspaceState::Ready;navigation_.SelectedItem(navigation_.MenuItems().GetAt(4));
    configure_artwork();auto settings=co_await await_fixture_dialog(L"SteamGridDB artwork");
    if(!settings || settings.SecondaryButtonText()!=L"Copy from device...")throw_hresult(E_FAIL);
    fixture_invoke(settings,L"Copy from device...");
    stage=81;startup_error=281;auto dialog=co_await await_fixture_dialog(L"Copy artwork from device");
    if(!dialog || dialog.IsPrimaryButtonEnabled() || profile_job_busy_)throw_hresult(E_FAIL);
    const auto code=fixture_textbox(dialog.Content().as<DependencyObject>(),L"000 000");if(!code || code.MaxLength()!=7)throw_hresult(E_FAIL);
    code.Text(L"12345");co_await resume_after(std::chrono::milliseconds(30));co_await ui;if(dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);
    code.Text(L"001 234");co_await resume_after(std::chrono::milliseconds(30));co_await ui;if(!dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);
    code.Text(L"");co_await resume_after(std::chrono::milliseconds(30));co_await ui;if(dialog.IsPrimaryButtonEnabled())throw_hresult(E_FAIL);
    wchar_t inspect[2]{};if(GetEnvironmentVariableW(L"SAVEBORNE_ARTWORK_COPY_UI_INSPECT",inspect,2)==1 && inspect[0]==L'1'){co_await resume_after(std::chrono::seconds(30));co_await ui;}
    fixture_invoke(dialog,L"Cancel");co_await resume_after(std::chrono::milliseconds(80));co_await ui;if(fixture_open_dialog() || profile_job_busy_ || device_enrollment_cancel_)throw_hresult(E_FAIL);
    const auto directory=profile_directory();co_await resume_background();const auto result=saveborne::profile_media(directory,R"({"action":"settings"})");co_await ui;
    if(result.code || Windows::Data::Json::JsonObject::Parse(result.json).GetNamedBoolean(L"configured"))throw_hresult(E_FAIL);
    navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));startup_error=0;
}

saveborne::ProfileJobResult artwork_probe_response(LibraryGame const& game){
    const auto count=++artwork_probe_calls_[game.id];
    if(game.id.starts_with(L"custom:lookup-a-") && count==1 && artwork_probe_mode_<3){if(artwork_probe_mode_==1)return {103,{}};return {0,L"{\"status\":\"key_required\",\"path\":\"\"}"};}
    Windows::Data::Json::JsonObject result;result.Insert(L"status",Windows::Data::Json::JsonValue::CreateStringValue(L"cached"));result.Insert(L"path",Windows::Data::Json::JsonValue::CreateStringValue((std::filesystem::path(saveborne::current_executable()).parent_path()/L"assets"/L"mario-kart.png").wstring()));return {0,std::wstring(result.Stringify())};
}
Windows::Foundation::IAsyncAction probe_artwork_followup(int& stage){
    const apartment_context ui;workspace_state_=WorkspaceState::Ready;profile_mode_=true;navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));
    for(unsigned mode=0;mode<5;++mode){
        stage=90+mode;startup_error=290+mode;artwork_probe_mode_=mode;artwork_probe_calls_.clear();artwork_attempted_.clear();if(artwork_fetch_busy_)throw_hresult(E_FAIL);
        LibraryGame first;first.id=L"custom:lookup-a-"+std::to_wstring(mode);first.name=L"Synthetic first artwork";first.enabled=true;
        LibraryGame second=first;second.id=L"custom:lookup-b-"+std::to_wstring(mode);second.name=L"Synthetic selected artwork";LibraryGame skipped=first;skipped.id=L"custom:lookup-c-"+std::to_wstring(mode);
        library_list_.ItemsSource(nullptr);library_data_={first,second,skipped};filter_library();
        for(unsigned i=0;i<100 && !artwork_fetch_busy_;++i){co_await resume_after(std::chrono::milliseconds(5));co_await ui;}
        if(!artwork_fetch_busy_)throw_hresult(E_FAIL);
        if(mode!=2){if(mode==4){library_data_[0].artwork=(std::filesystem::path(saveborne::current_executable()).parent_path()/L"assets"/L"mario-kart.png").wstring();library_data_[0].crop_x=0.2;}library_list_.SelectedIndex(2);library_list_.SelectedIndex(1);}else{artwork_attempted_.clear();load_game_artwork(first);}
        const auto expected=mode!=2?second.id:first.id;
        for(unsigned i=0;i<600 && (artwork_fetch_busy_ || displayed_artwork_game_!=expected || !library_artwork_.Source());++i){co_await resume_after(std::chrono::milliseconds(10));co_await ui;}
        if(artwork_fetch_busy_ || displayed_artwork_game_!=expected || !library_artwork_.Source() || artwork_probe_calls_[skipped.id]!=0 || artwork_probe_calls_[expected]!=(mode!=2?1u:2u))throw_hresult(E_FAIL);
        if(mode==4 && library_data_[0].crop_x!=0.2)throw_hresult(E_FAIL);
    }
    wchar_t inspect[2]{};if(GetEnvironmentVariableW(L"SAVEBORNE_ARTWORK_LOOKUP_UI_INSPECT",inspect,2)==1 && inspect[0]==L'1'){co_await resume_after(std::chrono::seconds(15));co_await ui;}
    startup_error=0;
}
