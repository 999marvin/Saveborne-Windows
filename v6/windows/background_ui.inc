bool background_profile_normal(){return std::filesystem::path(profile_directory()).lexically_normal()==(std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Profile-v6").lexically_normal();}
void display_upload_queue(Windows::Data::Json::JsonObject const& model){
    const auto count=static_cast<unsigned>(model.GetNamedNumber(L"queued_count"));
    const auto targets=model.GetNamedArray(L"queued_targets");
    std::set<std::wstring> queued;
    for(const auto& item:targets)queued.emplace(item.GetString());
    if(queued_game_ids_!=queued){
        queued_game_ids_=std::move(queued);
        repaint_game_statuses();
    }else paint_retry_button();
    const auto enabled=model.GetNamedObject(L"policy").GetNamedBoolean(L"enabled");
    const std::wstring state=!enabled?L"Background retries off":
        saveborne::background_agent_running()?L"Background helper running":L"Background helper stopped";
    const auto login=static_cast<unsigned>(model.GetNamedNumber(L"login_count",0));
    has_login_holds_=login!=0;
    const auto summary=saveborne::upload_queue_summary(count,login);
    background_queue_summary_.Text(summary+L" · "+state);
    tray_queue_=(count || login)?summary+L" - "+state:std::wstring{};
    update_tray_activity();
    background_queue_rows_.Children().Clear();
    if(login){
        Button reconnect;reconnect.Content(box_value(L"Open Cloud to reconnect Google Drive"));
        reconnect.Click([this](auto const&,auto const&){if(!closing_ && !quit_requested_)navigate_device_page(L"cloud");});
        background_queue_rows_.Children().Append(reconnect);
    }
    const auto statuses=model.GetNamedArray(L"queued_status");
    std::uint32_t index=0;
    for(const auto& item:targets){
        const auto last=statuses.GetObjectAt(index++);
        const auto stage=static_cast<unsigned>(last.GetNamedNumber(L"stage"));
        const auto code=static_cast<unsigned>(last.GetNamedNumber(L"code"));
        const std::wstring id(item.GetString());
        const auto game=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& entry){return entry.id==id;});
        const bool available=game!=library_data_.end();
        const auto title=available?game->name:std::wstring(L"Game outside this library");
        Button row;row.HorizontalAlignment(HorizontalAlignment::Stretch);
        row.HorizontalContentAlignment(HorizontalAlignment::Left);row.MinHeight(44);
        StackPanel details;details.Spacing(3);
        details.Children().Append(label(title.c_str(),14));
        auto accessible=L"View queued game "+title;
        if((stage==6 || stage==7) && code){
            const auto text=L"Last attempt: "+saveborne::launch_status_text(stage,code);
            auto reason=label(text.c_str(),13);
            reason.TextWrapping(TextWrapping::Wrap);
            if(!high_contrast_)reason.Foreground(game_status_brush(saveborne::launch_display_severity(stage,code)));
            details.Children().Append(reason);
            accessible+=L". "+text;
        }
        row.Content(details);
        Automation::AutomationProperties::SetName(row,accessible);
        row.IsEnabled(available);
        row.Click([this,id](auto const&,auto const&){
            if(closing_ || quit_requested_)return;
            if(std::none_of(library_data_.begin(),library_data_.end(),[&](const auto& game){return game.id==id;})){
                background_queue_summary_.Text(L"Game list changed. Refresh the queue.");return;
            }
            navigate_device_page(L"games");library_search_.Text(L"");filter_library(id);
            if(const auto selected=library_list_.SelectedItem())library_list_.ScrollIntoView(selected);
        });
        background_queue_rows_.Children().Append(row);
    }
    background_queue_rows_.Visibility((count || login)?Visibility::Visible:Visibility::Collapsed);
}
Border build_background_settings(){
    Border card;card.Padding(Thickness{18,16,18,16});card.CornerRadius(CornerRadius{8,8,8,8});if(!high_contrast_)card.Background(surface(39,39,39));StackPanel content;content.Spacing(10);content.Children().Append(label(L"Background synchronization",20));
    background_enabled_=CheckBox();background_enabled_.Content(box_value(L"Finish queued uploads in the background"));background_notifications_=CheckBox();background_notifications_.Content(box_value(L"Show Windows notifications"));background_metered_=CheckBox();background_metered_.Content(box_value(L"Allow metered connections"));background_startup_=CheckBox();background_startup_.Content(box_value(L"Start with Windows"));
    for(const auto& item:{background_enabled_,background_notifications_,background_metered_,background_startup_}){item.IsEnabled(false);content.Children().Append(item);}
    content.Children().Append(label(L"Closing the window keeps Saveborne in the notification area. Open it again from the tray icon. Choose Quit Saveborne there to stop the app and background retries.",13));
    Button quit;quit.Content(box_value(L"Quit Saveborne"));quit.Click([this](auto const&,auto const&){quit_saveborne();});content.Children().Append(quit);
    content.Children().Append(label(L"Only retained post-game backups are retried. Games are never started, incoming saves are never applied, and conflicts still need your review.",13));
    StackPanel actions;actions.Orientation(Orientation::Horizontal);actions.Spacing(8);background_save_=Button();background_save_.Content(box_value(L"Save preferences"));background_save_.IsEnabled(false);background_save_.Click([this](auto const&,auto const&){save_background_settings();});actions.Children().Append(background_save_);background_retry_=Button();background_retry_.Content(box_value(L"Retry queued uploads"));background_retry_.IsEnabled(false);background_retry_.Click([this](auto const&,auto const&){if(!saveborne::start_background_agent(launch_helper_path()))show_error(L"Background synchronization unavailable",L"Could not start the current background helper. Existing backups were kept.");else refresh_background_settings(false,true);});actions.Children().Append(background_retry_);content.Children().Append(actions);background_status_=label(L"Open Settings to read background preferences.",13);content.Children().Append(background_status_);
    background_queue_summary_=label(L"",14);
    content.Children().Append(background_queue_summary_);
    background_queue_rows_=StackPanel();background_queue_rows_.Spacing(6);
    content.Children().Append(background_queue_rows_);
    background_queue_refresh_=Button();background_queue_refresh_.Content(box_value(L"Refresh queue"));
    background_queue_refresh_.IsEnabled(false);
    background_queue_refresh_.Click([this](auto const&,auto const&){refresh_background_settings(false,true);});
    content.Children().Append(background_queue_refresh_);
    card.Child(content);return card;
}
Windows::Foundation::IAsyncAction refresh_background_settings(bool pending_save=false,bool queue_only=false){
    const auto lifetime=get_strong();if(closing_ || !profile_mode_ || demo_mode || !background_enabled_ || (background_preferences_pending_ && !pending_save))co_return;
    if(workspace_state_==WorkspaceState::MissingProfile){background_status_.Text(L"Set up this device to configure background synchronization.");co_return;}
    if(!background_profile_normal()){background_status_.Text(L"Background synchronization uses the normal Saveborne profile. Reopen normally to configure it.");co_return;}
    const auto generation=++background_refresh_generation_;
    background_queue_refresh_.IsEnabled(false);
    struct FinishQueue {
        Button refresh;std::uint64_t& current;std::uint64_t generation;
        ~FinishQueue(){if(current==generation)try{refresh.IsEnabled(true);}catch(...){}}
    } finish_queue{background_queue_refresh_,background_refresh_generation_,generation};
    try{const auto profile=profile_directory();const apartment_context ui;co_await resume_background();const auto result=saveborne::read_upload_queue(profile);co_await ui;if(closing_ || generation!=background_refresh_generation_ || (background_preferences_pending_ && !pending_save))co_return;if(result.code){background_status_.Text(L"Background settings could not be read. Retry after the current operation finishes.");co_return;}using namespace Windows::Data::Json;const auto model=JsonObject::Parse(result.json),policy=model.GetNamedObject(L"policy");display_upload_queue(model);
        if(queue_only && background_policy_baseline_)co_return;
        background_sequence_=static_cast<std::uint64_t>(model.GetNamedNumber(L"expected_sequence"));background_policy_baseline_=policy;background_enabled_.IsChecked(policy.GetNamedBoolean(L"enabled"));background_notifications_.IsChecked(policy.GetNamedBoolean(L"notifications"));background_metered_.IsChecked(policy.GetNamedBoolean(L"allow_metered"));const auto run=saveborne::agent_run_value(L"Software\\Microsoft\\Windows\\CurrentVersion\\Run",L"SaveborneSync"),owned=saveborne::agent_run_value(L"Software\\Saveborne\\BackgroundStartup",L"Command");background_startup_.IsChecked(!run.empty() && run==owned);for(const auto& item:{background_enabled_,background_notifications_,background_metered_,background_startup_})item.IsEnabled(!background_preferences_pending_);background_save_.IsEnabled(!background_preferences_pending_);background_retry_.IsEnabled(policy.GetNamedBoolean(L"enabled") && !background_preferences_pending_);background_status_.Text(L"");}
    catch(...){if(closing_ || generation!=background_refresh_generation_ || (background_preferences_pending_ && !pending_save))co_return;background_status_.Text(L"Background settings are unavailable. Existing preferences were kept.");}
}
fire_and_forget save_background_settings(){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || !profile_mode_ || !background_save_ || !background_status_)co_return;
    if(background_preferences_pending_.exchange(true)){background_status_.Text(L"Your preferences are already waiting to be saved.");co_return;}
    struct PendingPreferences{std::atomic_bool& flag;~PendingPreferences(){flag=false;}} pending{background_preferences_pending_};
    ++background_refresh_generation_; // Invalidate reads started before these choices were captured.
    bool owned=false;
    const auto finish=[this,&owned]()noexcept{
        if(owned){owned=false;finish_profile_job();}background_preferences_pending_=false;
        if(closing_ || quit_requested_)return;
        try{const bool ready=static_cast<bool>(background_policy_baseline_);for(const auto& item:{background_enabled_,background_notifications_,background_metered_,background_startup_})item.IsEnabled(ready);background_save_.Content(box_value(L"Save preferences"));background_save_.IsEnabled(ready);background_queue_refresh_.IsEnabled(true);background_retry_.IsEnabled(ready && background_policy_baseline_.GetNamedBoolean(L"enabled"));}catch(...){}
    };
    try{
        if(!background_profile_normal() || !background_policy_baseline_ || !background_sequence_){finish();background_status_.Text(L"Refresh background preferences before saving.");co_return;}
        using namespace Windows::Data::Json;
        const bool enabled=background_enabled_.IsChecked().Value(),notify=background_notifications_.IsChecked().Value(),metered=background_metered_.IsChecked().Value(),startup_choice=background_startup_.IsChecked().Value();
        JsonObject policy;policy.Insert(L"enabled",JsonValue::CreateBooleanValue(enabled));policy.Insert(L"notifications",JsonValue::CreateBooleanValue(notify));policy.Insert(L"allow_metered",JsonValue::CreateBooleanValue(metered));
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"background_save"));request.Insert(L"expected_sequence",JsonValue::CreateNumberValue(static_cast<double>(background_sequence_)));request.Insert(L"expected_policy",background_policy_baseline_);request.Insert(L"policy",policy);
        const auto bytes=to_string(request.Stringify());const auto profile=profile_directory();const auto helper=launch_helper_path();
        for(const auto& item:{background_enabled_,background_notifications_,background_metered_,background_startup_})item.IsEnabled(false);background_save_.IsEnabled(false);background_retry_.IsEnabled(false);background_save_.Content(box_value(L"Waiting…"));background_status_.Text(L"Waiting for the current transfer before saving your preferences…");
        const std::wstring queued_note=L"Background preferences queued after the current transfer…";
        if(!co_await wait_for_profile_work(queued_note)){finish();co_return;}
        if(targets_note_.Text()==queued_note)targets_note_.Text(L"");
        profile_job_busy_=true;owned=true;background_save_.Content(box_value(L"Saving…"));background_status_.Text(L"Saving background preferences…");
        const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_launch_settings(profile,bytes);bool startup_ok=false,started=true;
        if(!result.code){startup_ok=saveborne::configure_agent_startup(enabled && startup_choice,helper);if(enabled)started=saveborne::start_background_agent(helper);else saveborne::signal_background_agent(true);}
        co_await ui;if(closing_ || quit_requested_){finish();co_return;}
        if(!result.code){const auto saved=JsonObject::Parse(result.json);background_sequence_=static_cast<std::uint64_t>(saved.GetNamedNumber(L"expected_sequence"));background_policy_baseline_=saved.GetNamedObject(L"policy");}
        co_await refresh_background_settings(true);if(closing_ || quit_requested_){finish();co_return;}
        if(result.code){background_enabled_.IsChecked(enabled);background_notifications_.IsChecked(notify);background_metered_.IsChecked(metered);background_startup_.IsChecked(startup_choice);background_status_.Text(result.code==5?L"Background preferences changed while this save was queued. Your choices are kept; review them and save again.":result.code==6?L"A settings update is finishing. Your choices are kept; retry shortly.":L"Background preferences could not be saved. Your choices are kept; retry when ready.");finish();co_return;}
        if(!startup_ok)background_status_.Text(L"Preferences saved. The Windows startup entry was changed outside Saveborne or could not be updated; its existing value was kept.");else if(!started)background_status_.Text(L"Preferences saved, but the background helper could not start. Queued backups were retained.");else record_event(enabled?L"Background synchronization enabled; retained post-game uploads can retry after the app closes.":L"Background synchronization disabled; retained backups were kept.");finish();
    }catch(...){finish();if(closing_ || quit_requested_)co_return;background_status_.Text(L"Could not finish saving background preferences. Existing settings and backups were kept.");}
}
fire_and_forget ensure_background_sync(){
    const auto lifetime=get_strong();if(closing_ || background_checked_ || demo_mode || isolated_fixture || !profile_mode_ || !background_profile_normal())co_return;background_checked_=true;
    try{const auto profile=profile_directory();const auto helper=launch_helper_path();const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_launch_settings(profile,"{\"action\":\"background_read\"}");if(!result.code && Windows::Data::Json::JsonObject::Parse(result.json).GetNamedObject(L"policy").GetNamedBoolean(L"enabled"))saveborne::start_background_agent(helper);co_await ui;}catch(...){}
}
