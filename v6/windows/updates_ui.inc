// Independent compact updater. It never uses the save/profile busy lane.
void update_probe_checkpoint(unsigned stage)noexcept{
    #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    if(update_probe)try{
        startup_error=500+stage;
        std::ofstream trace(std::filesystem::temp_directory_path()/(L"saveborne-update-ui-"+std::to_wstring(GetCurrentProcessId())+L".log"),std::ios::app);
        trace<<stage<<'\n';trace.flush();
    }catch(...){}
    #else
    (void)stage;
    #endif
}
struct UpdateView {
    Window window{nullptr};TextBlock status{nullptr},percent{nullptr};ProgressBar bar{nullptr};
    Button action{nullptr},cancel{nullptr};
    Microsoft::UI::Dispatching::DispatcherQueueTimer timer{nullptr};
    std::shared_ptr<void> cancellation;saveborne::UpdateProgress progress;
    Windows::Data::Json::JsonObject release{nullptr};std::filesystem::path installer;
    bool active=true,busy=false,cancelling=false;
};
std::shared_ptr<UpdateView> update_view_;
bool update_busy_=false,update_installing_=false;
static std::wstring update_error(std::uint32_t code){switch(code){
    case 200:return L"GitHub could not provide the release. Try again later or open the releases page.";
    case 201:return L"The download could not connect or stalled. Check your connection and retry.";
    case 202:return L"No verified installer is available from this release. Open the release page for details.";
    case 203:return L"Cancelled.";
    case 204:return L"The update folder could not be used. Existing files were kept.";
    case 205:return L"The installer did not pass verification. It will not be run. Retry the download.";
    default:return L"The update could not finish. You can retry or download from GitHub.";
}}
std::filesystem::path update_directory(){return std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Updates";}
void cancel_update()noexcept{if(const auto state=update_view_){if(state->cancellation)saveborne_cloud_cancel_request(state->cancellation.get());}}
void open_updates(){
    bool synthetic_update=false;
    #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    synthetic_update=update_probe;
    #endif
    if(closing_ || quit_requested_ || demo_mode || (isolated_fixture && !synthetic_update))return;
    if(update_view_ && update_view_->active){update_view_->window.Activate();return;}
    update_probe_checkpoint(101);
    auto state=std::make_shared<UpdateView>();update_view_=state;state->window=Window();state->window.Title(L"Saveborne update");
    update_probe_checkpoint(102);
    StackPanel content;content.Spacing(12);content.Padding(Thickness{18,16,18,16});content.RequestedTheme(window_.Content().as<FrameworkElement>().ActualTheme());
    state->status=label(L"Check for a newer Saveborne preview.",14);content.Children().Append(state->status);
    state->bar=ProgressBar();state->bar.Minimum(0);state->bar.Maximum(100);state->bar.Value(0);content.Children().Append(state->bar);
    state->percent=label(L"",13);state->percent.HorizontalAlignment(HorizontalAlignment::Center);content.Children().Append(state->percent);
    Grid actions;actions.ColumnSpacing(8);for(unsigned i=0;i<2;++i){ColumnDefinition col;col.Width(GridLength{1,GridUnitType::Star});actions.ColumnDefinitions().Append(col);}
    state->action=Button();state->action.Content(box_value(L"Check for updates"));state->action.HorizontalAlignment(HorizontalAlignment::Stretch);
    state->cancel=Button();state->cancel.Content(box_value(L"Close"));state->cancel.HorizontalAlignment(HorizontalAlignment::Stretch);Grid::SetColumn(state->cancel,1);actions.Children().Append(state->action);actions.Children().Append(state->cancel);content.Children().Append(actions);
    ScrollViewer scroll;scroll.Content(content);scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);state->window.Content(scroll);
    update_probe_checkpoint(104);
    const auto weak=get_weak();const std::weak_ptr<UpdateView> view=state;
    state->action.Click([weak,view](auto const&,auto const&){if(const auto app=weak.get())if(const auto current=view.lock()){if(!current->installer.empty())app->install_update(current);else app->run_update(current);}});
    state->cancel.Click([view](auto const&,auto const&){if(const auto current=view.lock()){if(current->busy){current->cancelling=true;if(current->timer)current->timer.Stop();if(current->cancellation)saveborne_cloud_cancel_request(current->cancellation.get());current->status.Text(L"Cancelling…");current->cancel.IsEnabled(false);}else current->window.Close();}});
    state->window.Closed([weak,view](auto const&,auto const&){if(const auto current=view.lock()){current->active=false;if(current->timer)current->timer.Stop();if(current->cancellation)saveborne_cloud_cancel_request(current->cancellation.get());current->window=nullptr;}if(const auto app=weak.get())if(app->update_view_==view.lock())app->update_view_.reset();});
    update_probe_checkpoint(105);
    if(auto presenter=state->window.AppWindow().Presenter().try_as<Microsoft::UI::Windowing::OverlappedPresenter>())presenter.IsMaximizable(false);
    state->window.Activate();update_probe_checkpoint(106);HWND owner{},child{};window_.as<::IWindowNative>()->get_WindowHandle(&owner);state->window.as<::IWindowNative>()->get_WindowHandle(&child);SetWindowLongPtrW(child,GWLP_HWNDPARENT,reinterpret_cast<LONG_PTR>(owner));
    const double scale=static_cast<double>(GetDpiForWindow(owner))/96.0;int width=static_cast<int>(500*scale),height=static_cast<int>(290*scale);
    MONITORINFO monitor{sizeof(monitor)};if(GetMonitorInfoW(MonitorFromWindow(owner,MONITOR_DEFAULTTONEAREST),&monitor)){const auto area=monitor.rcWork;width=std::min<int>(width,area.right-area.left);height=std::min<int>(height,area.bottom-area.top);const auto x=static_cast<std::int32_t>(area.left+std::max<LONG>(0,(area.right-area.left-width)/2));const auto y=static_cast<std::int32_t>(area.top+std::max<LONG>(0,(area.bottom-area.top-height)/2));state->window.AppWindow().MoveAndResize(Windows::Graphics::RectInt32{x,y,width,height});}
    state->timer=state->window.DispatcherQueue().CreateTimer();state->timer.Interval(std::chrono::milliseconds(100));state->timer.Tick([view](auto const&,auto const&){if(const auto current=view.lock();current && current->active && current->busy && !current->cancelling){const auto total=current->progress.total.load(),bytes=current->progress.bytes.load();if(total){const auto percentage=std::min<std::uint64_t>(100,bytes*100/total);current->bar.IsIndeterminate(false);current->bar.Value(static_cast<double>(percentage));current->percent.Text(std::to_wstring(percentage)+L"%");if(bytes==total)current->status.Text(L"Verifying download…");}}});
    update_probe_checkpoint(107);
}
fire_and_forget run_update(std::shared_ptr<UpdateView> state){
    if(isolated_fixture)co_return;
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || !state->active)co_return;
    if(update_busy_){state->status.Text(L"The previous update request is finishing. Retry shortly.");co_return;}
    update_busy_=true;state->busy=true;state->cancelling=false;state->action.IsEnabled(false);state->cancel.Content(box_value(L"Cancel"));state->cancel.IsEnabled(true);
    const bool downloading=static_cast<bool>(state->release);state->status.Text(downloading?L"Downloading Saveborne…":L"Checking GitHub releases…");state->bar.IsIndeterminate(!downloading);state->percent.Text(L"");state->progress.bytes.store(0);state->progress.total.store(0);state->timer.Start();
    try{using namespace Windows::Data::Json;
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(downloading?L"download":L"check"));if(downloading)request.Insert(L"update",state->release);
        const auto bytes=std::make_shared<saveborne::UpdateSecret>();bytes->value=to_string(request.Stringify());request.Clear();
        state->cancellation=std::shared_ptr<void>(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);const auto cancel=state->cancellation;const auto directory=update_directory();const apartment_context ui;
        co_await resume_background();const auto result=saveborne::update_request(directory,bytes->value,cancel.get(),&state->progress);co_await ui;
        update_busy_=false;state->busy=false;state->timer.Stop();state->cancellation.reset();if(closing_ || !state->active)co_return;
        state->bar.IsIndeterminate(false);state->cancel.Content(box_value(L"Close"));state->cancel.IsEnabled(true);state->action.IsEnabled(true);
        if(result.code){state->status.Text(update_error(result.code));state->action.Content(box_value(downloading?L"Retry download":L"Check again"));co_return;}
        const auto model=JsonObject::Parse(result.json);
        if(downloading){state->installer=std::filesystem::path(std::wstring(model.GetNamedString(L"path")));state->bar.Value(100);state->percent.Text(L"100%");state->status.Text(L"Download verified. Ready to install.");state->action.Content(box_value(L"Install and close"));}
        else if(model.GetNamedValue(L"update").ValueType()==JsonValueType::Null){state->status.Text(L"No newer Windows installer is available.");state->percent.Text(L"Version "+model.GetNamedString(L"current"));state->action.Content(box_value(L"Check again"));}
        else{state->release=model.GetNamedObject(L"update");state->status.Text(L"Saveborne "+state->release.GetNamedString(L"version")+L" is available.");state->action.Content(box_value(L"Download update"));}
    }catch(...){update_busy_=false;state->busy=false;if(state->timer)state->timer.Stop();if(!closing_ && state->active){state->bar.IsIndeterminate(false);state->status.Text(update_error(7));state->action.IsEnabled(true);state->cancel.IsEnabled(true);state->cancel.Content(box_value(L"Close"));}}
}
fire_and_forget install_update(std::shared_ptr<UpdateView> state){
    if(isolated_fixture)co_return;
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || update_busy_ || update_installing_ || !state->active)co_return;
    if(profile_job_busy_ || cloud_busy_ || play_request_pending_ || warning_review_pending_ || background_preferences_pending_ || presentation_edit_busy_ || artwork_edit_busy_ || history_read_busy_ || catalog_refresh_busy_ || target_busy_){state->status.Text(L"Finish the current Saveborne operation before installing. The download is kept.");co_return;}
    update_installing_=true;state->busy=true;state->action.IsEnabled(false);state->cancel.IsEnabled(false);state->status.Text(L"Checking installer and active sessions…");
    try{using namespace Windows::Data::Json;JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"verify"));request.Insert(L"update",state->release);request.Insert(L"path",JsonValue::CreateStringValue(state->installer.wstring()));const auto bytes=to_string(request.Stringify());const auto directory=update_directory();const auto profile=profile_mode_?std::filesystem::path(profile_directory()):std::filesystem::path{};const apartment_context ui;
        co_await resume_background();const auto result=saveborne::update_request(directory,bytes,nullptr);const bool idle=profile.empty() || (saveborne::launch_host_state(profile)==saveborne::LaunchHostState::idle && saveborne::launch_host_state(profile,L"launch-request.lock")==saveborne::LaunchHostState::idle);co_await ui;
        if(closing_ || quit_requested_ || !state->active){update_installing_=false;co_return;}
        if(result.code || !idle){state->status.Text(result.code?update_error(result.code):L"A game session is active. Close the game before installing; the download is kept.");}
        else{saveborne::signal_background_agent(true);for(unsigned wait=0;wait<100 && saveborne::background_agent_running();++wait){co_await resume_after(std::chrono::milliseconds(50));co_await ui;}if(!state->active || closing_ || quit_requested_){update_installing_=false;co_return;}
            if(saveborne::background_agent_running())state->status.Text(L"Background synchronization is finishing. Retry installation shortly.");
            else if(profile_job_busy_ || cloud_busy_ || play_request_pending_ || warning_review_pending_ || background_preferences_pending_ || presentation_edit_busy_ || artwork_edit_busy_ || history_read_busy_ || catalog_refresh_busy_ || target_busy_ || (profile_mode_ && saveborne::launch_host_state(profile)!=saveborne::LaunchHostState::idle))state->status.Text(L"Saveborne work started while checking. Retry when it finishes.");
            else{SHELLEXECUTEINFOW info{sizeof(info)};info.fMask=SEE_MASK_NOASYNC|SEE_MASK_FLAG_NO_UI;info.lpVerb=L"open";info.lpFile=state->installer.c_str();info.nShow=SW_SHOWNORMAL;if(ShellExecuteExW(&info)){update_installing_=false;state->busy=false;state->window.Close();quit_saveborne();co_return;}state->status.Text(L"Windows could not open the installer. The verified download is kept; retry when ready.");}
        }
    }catch(...){if(!closing_ && state->active)state->status.Text(update_error(7));}
    update_installing_=false;state->busy=false;if(!closing_ && state->active){state->action.IsEnabled(true);state->cancel.IsEnabled(true);}
}
Border build_update_settings(){
    Border card;card.Padding(Thickness{20,18,20,18});card.CornerRadius(CornerRadius{8,8,8,8});if(!high_contrast_)card.Background(surface(39,39,39));
    StackPanel content;content.Spacing(12);content.Children().Append(label(L"Saveborne updates",20));const auto version_label=L"Preview "+std::wstring(SAVEBORNE_VERSION);content.Children().Append(label(version_label.c_str(),14));
    Button check;check.Content(box_value(L"Check for updates…"));check.Click([this](auto const&,auto const&){open_updates();});content.Children().Append(check);
    HyperlinkButton releases;releases.Content(box_value(L"View releases on GitHub"));releases.NavigateUri(Windows::Foundation::Uri(L"https://github.com/999marvin/Saveborne-Windows/releases"));content.Children().Append(releases);card.Child(content);return card;
}
