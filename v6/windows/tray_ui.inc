void show_main_window(){
    if(closing_)return;
    window_.AppWindow().Show();window_.Activate();
    HWND handle{};if(SUCCEEDED(window_.as<::IWindowNative>()->get_WindowHandle(&handle))){
        if(IsIconic(handle))ShowWindowAsync(handle,SW_RESTORE);SetForegroundWindow(handle);
    }
}
void prepare_window_close()noexcept{
    if(closing_)return;
    cancel_update();
    try{if(update_view_ && update_view_->active)update_view_->window.Close();}catch(...){}
    closing_=true;++cloud_generation_;++activity_generation_;++live_transfer_generation_;++target_generation_;++artwork_generation_;
    if(inventory_cancel_)inventory_cancel_->store(true);
    if(cloud_cancel_)saveborne_cloud_cancel_request(cloud_cancel_.get());
    if(device_enrollment_cancel_)saveborne_cloud_cancel_request(device_enrollment_cancel_.get());
    bool moved=false;
    try{if(const auto selected=navigation_.SelectedItem().try_as<Control>())moved=selected.Focus(FocusState::Programmatic);
        if(!moved){navigation_.IsTabStop(true);moved=navigation_.Focus(FocusState::Programmatic);}}
    catch(...){}
    saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::close_prepared,moved?0u:ERROR_NOT_READY);
}
void dismiss_dialogs_for_quit()noexcept{
    try{
        if(!window_.Content() || !window_.Content().XamlRoot())return;
        std::vector<ContentDialog> dialogs;
        const auto collect=[&dialogs](auto&& self,DependencyObject root)->void{
            if(const auto dialog=root.try_as<ContentDialog>()){dialogs.push_back(dialog);return;}
            for(int i=0;i<Media::VisualTreeHelper::GetChildrenCount(root);++i)self(self,Media::VisualTreeHelper::GetChild(root,i));
        };
        for(const auto& popup:Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(window_.Content().XamlRoot()))collect(collect,popup.Child());
        for(const auto& dialog:dialogs)try{dialog.Hide();}catch(...){}
    }catch(...){}
}
fire_and_forget quit_saveborne(){
    const auto lifetime=get_strong();if(closing_ || quit_requested_)co_return;
    quit_requested_=true;smart_sync_stop_requested_=true;
    cancel_update();
    error_messages_.clear();dismiss_dialogs_for_quit();
    if(tray_)tray_->tooltip(L"Saveborne — finishing active work before quitting");
    if(inventory_cancel_)inventory_cancel_->store(true);
    if(cloud_cancel_)saveborne_cloud_cancel_request(cloud_cancel_.get());
    if(device_enrollment_cancel_)saveborne_cloud_cancel_request(device_enrollment_cancel_.get());
    if(!isolated_fixture && !navigation_probe && !demo_mode)saveborne::signal_background_agent(true);
    const apartment_context ui;
    // Local capture and protected commits must finish before destroying XAML.
    while(!closing_ && (profile_job_busy_ || cloud_busy_ || play_request_pending_ || warning_review_pending_ || background_preferences_pending_ || presentation_edit_busy_ || artwork_edit_busy_ || history_read_busy_ || catalog_refresh_busy_ || target_busy_ || update_busy_ || update_installing_)){
        co_await resume_after(std::chrono::milliseconds(50));co_await ui;
    }
    if(!isolated_fixture && !navigation_probe && !demo_mode)saveborne::signal_background_agent(true);
    dismiss_dialogs_for_quit();
    if(!closing_){prepare_window_close();window_.Close();}
}
void update_tray_activity(){
    if(!tray_ || closing_ || quit_requested_)return;
    std::wstring_view transfer,title;
    for(const auto& game:library_data_){
        if(!game.transfer)continue;
        transfer=game.status;title=game.name;break;
    }
    tray_->tooltip(saveborne::tray_activity_tip(transfer,title,tray_batch_,tray_queue_,tray_last_));
}
void open_upload_queue(){
    if(closing_ || quit_requested_)return;
    show_main_window();
    const auto selected=navigation_.SelectedItem().try_as<NavigationViewItem>();
    if(selected && unbox_value_or<hstring>(selected.Tag(),L"")==L"settings")refresh_background_settings(false,true);
    else navigate_device_page(L"settings");
    const auto weak=get_weak();
    window_.DispatcherQueue().TryEnqueue([weak]{
        if(const auto app=weak.get())try{
            if(!app->closing_ && !app->quit_requested_ && app->background_queue_summary_)
                app->background_queue_summary_.StartBringIntoView();
        }catch(...){}
    });
}
void install_tray(HWND window){
    if(demo_mode || isolated_fixture || navigation_probe || cloud_setup_probe || !initial_profile.empty() || !initial_config.empty())return;
    tray_=std::make_unique<saveborne::TrayIcon>();const auto weak=get_weak();
    if(!tray_->install(window,
        [weak]{if(const auto app=weak.get())app->show_main_window();},
        [weak]{if(const auto app=weak.get()){app->show_main_window();app->smart_sync_all_games();}},
        [weak]{if(const auto app=weak.get())app->quit_saveborne();},
        [weak]{if(const auto app=weak.get()){app->session_ending_=true;app->quit_requested_=true;}},
        [weak]{if(const auto app=weak.get())app->open_upload_queue();}
    ))record_event(L"The notification-area icon is unavailable. Closing the window will exit Saveborne; existing background preferences still apply.");
}
