bool smart_sync_login_matches(){
    if(smart_sync_login_route_.empty() || !cloud_routes_ || !cloud_route_rows_)return false;
    const auto index=cloud_routes_.SelectedIndex();
    if(index<0 || static_cast<std::uint32_t>(index)>=cloud_route_rows_.Size())return false;
    const auto route=cloud_route_rows_.GetObjectAt(index);
    return route.GetNamedString(L"provider")==L"google-drive" &&
        saveborne::smart_sync_reconnect_available(smart_sync_login_route_,route.GetNamedString(L"id"),
            route.GetNamedBoolean(L"matches_current_key",false));
}
void update_smart_sync_progress(std::wstring const& text, unsigned completed, unsigned total) {
    if(closing_)return;
    tray_batch_=smart_sync_running_?text:std::wstring{};
    if(!smart_sync_running_)tray_last_=text;
    update_tray_activity();
    for(const auto& status:{library_smart_sync_status_,cloud_smart_sync_status_}) {
        if(status){status.Text(text);status.Visibility(Visibility::Visible);}
    }
    for(const auto& progress:{library_smart_sync_progress_,cloud_smart_sync_progress_}) {
        if(progress){
            progress.Maximum(static_cast<double>(std::max(1u,total)));
            progress.Value(static_cast<double>(completed));
            progress.IsIndeterminate(smart_sync_running_ && total==0);
            progress.Visibility(smart_sync_running_?Visibility::Visible:Visibility::Collapsed);
        }
    }
    if(library_smart_sync_)library_smart_sync_.IsEnabled(!smart_sync_running_ && !demo_mode && profile_mode_);
    if(cloud_smart_sync_)cloud_smart_sync_.IsEnabled(!smart_sync_running_ && !demo_mode && profile_mode_);
    if(smart_sync_stop_)smart_sync_stop_.Visibility(smart_sync_running_?Visibility::Visible:Visibility::Collapsed);
    if(cloud_smart_sync_stop_)cloud_smart_sync_stop_.Visibility(smart_sync_running_?Visibility::Visible:Visibility::Collapsed);
}
fire_and_forget smart_sync_all_games() {
    const auto lifetime=get_strong();
    if(closing_ || quit_requested_ || smart_sync_running_ || demo_mode || !profile_mode_)co_return;
    // Reserve the batch before its first await: queued clicks must neither
    // create duplicate batches nor leave the user without a cancellation action.
    smart_sync_running_=true;smart_sync_stop_requested_=false;
    smart_sync_login_route_.clear();
    const auto finish=[this](std::wstring const& note,unsigned completed=0,unsigned total=0){
        smart_sync_running_=false;if(closing_)return;
        update_smart_sync_progress(note,completed,total);update_cloud_controls();
    };
    try {
        const apartment_context ui;
        if(smart_sync_stop_)smart_sync_stop_.Label(L"Cancel SmartSync");
        if(cloud_smart_sync_stop_)cloud_smart_sync_stop_.Content(box_value(L"Cancel SmartSync"));
        const bool queued=profile_job_busy_ || cloud_busy_ || target_busy_;
        update_smart_sync_progress(queued?L"SmartSync queued after the current operation. You can keep using the library.":L"Preparing SmartSync…",0,0);
        update_cloud_controls();
        while((profile_job_busy_ || cloud_busy_ || target_busy_) && !closing_ && !quit_requested_ && !smart_sync_stop_requested_){
            co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        }
        if(closing_ || quit_requested_){smart_sync_running_=false;co_return;}
        if(smart_sync_stop_requested_){finish(L"Queued SmartSync cancelled. The current operation continues.");co_return;}
        co_await refresh_cloud_settings();
        if(closing_ || quit_requested_){smart_sync_running_=false;co_return;}
        if(smart_sync_stop_requested_){finish(L"SmartSync cancelled before starting.");co_return;}
        if(!cloud_profile_open_ || !cloud_registration_ || cloud_registration_->code || !cloud_key_ready_ || cloud_routes_.SelectedIndex()<0){
            finish(L"SmartSync needs cloud setup. Open Cloud to connect your account and vault.");
            show_error(L"Set up cloud synchronization",L"Connect Google Drive and select your Saveborne vault under Cloud before using SmartSync.");
            co_return;
        }
        std::vector<std::wstring> targets;
        std::set<std::wstring> observed,eligible;
        for(const auto& game:library_data_){
            observed.insert(game.id);
            if(game.enabled && game.has_save && !game.path.empty() && eligible.insert(game.id).second)targets.push_back(game.id);
        }
        auto skipped=static_cast<unsigned>(observed.size()-eligible.size());
        if(targets.empty()){
            finish(L"No enabled games with local saves are available to synchronize.");
            co_return;
        }
        const auto route=cloud_route_rows_.GetObjectAt(cloud_routes_.SelectedIndex()).GetNamedString(L"id");
        if(route.empty()){finish(L"Select a vault before starting SmartSync.");co_return;}
        const auto profile=profile_directory();
        std::set<std::wstring> retained;
        for(unsigned attempt=0;;++attempt){
            co_await resume_background();
            const auto pending=saveborne::read_upload_queue(profile);
            co_await ui;
            if(closing_ || quit_requested_ || smart_sync_stop_requested_){finish(L"SmartSync cancelled before starting.");co_return;}
            if(pending.code==6 && attempt<3){co_await resume_after(std::chrono::milliseconds(120));co_await ui;continue;}
            if(pending.code){finish(L"Could not read queued uploads. Retry SmartSync after the current operation finishes.");co_return;}
            const auto rows=Windows::Data::Json::JsonObject::Parse(pending.json).GetNamedArray(L"queued_targets");
            for(const auto& item:rows)retained.emplace(item.GetString());
            break;
        }
        if(smart_sync_stop_)smart_sync_stop_.Label(L"Stop after this game");
        if(cloud_smart_sync_stop_)cloud_smart_sync_stop_.Content(box_value(L"Stop after this game"));
        unsigned completed=0,synchronized=0,review=0,failed=0,uploaded=0;
        const auto total=static_cast<unsigned>(targets.size());
        update_cloud_controls();
        bool yielded_to_play=false;
        for(const auto& id:targets){
            if(closing_ || quit_requested_ || smart_sync_stop_requested_)break;
            // Do not spend the rest of the batch capturing saves which the
            // launch helper cannot allow us to synchronize during play.
            co_await resume_background();
            const auto intent=saveborne::launch_host_state(profile,L"launch-request.lock");
            co_await ui;
            if(closing_ || quit_requested_ || smart_sync_stop_requested_)break;
            if(intent==saveborne::LaunchHostState::busy || (play_request_pending_ && !local_play_confirmation_open_)){
                yielded_to_play=true;
                break;
            }
            if(intent==saveborne::LaunchHostState::unavailable){
                finish(L"SmartSync stopped. Could not check game activity. Retry after checking Activity.",completed,total);
                co_return;
            }
            const auto route_index=cloud_routes_.SelectedIndex();
            if(route_index<0 || cloud_route_rows_.GetObjectAt(route_index).GetNamedString(L"id")!=route){
                smart_sync_stop_requested_=true;
                record_event(L"SmartSync stopped because the selected vault changed.");
                break;
            }
            const auto found=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& game){
                return game.id==id && game.enabled && game.has_save && !game.path.empty();
            });
            if(found==library_data_.end() || !found->enabled || !found->has_save || found->path.empty()){
                ++skipped;
                ++completed;
                continue;
            }
            const auto game=*found;
            update_smart_sync_progress(L"SmartSync · "+std::to_wstring(completed+1)+L" of "+std::to_wstring(total)+L" · "+game.name,completed,total);
            smart_sync_game_state_=L"failed";
            co_await back_up_game(game,false,true,nullptr,{},true,retained.contains(id));
            if(closing_)break;
            if(smart_sync_game_state_==L"sign_in"){
                smart_sync_login_route_=route;
                ++failed;
                ++completed;
                break;
            }
            if(smart_sync_game_state_==L"synchronized")++synchronized;
            else if(smart_sync_game_state_==L"upload_verified")++uploaded;
            else if(smart_sync_game_state_==L"review" || smart_sync_game_state_==L"review_download" ||
                    smart_sync_game_state_==L"review_conflict" || smart_sync_game_state_==L"conflict" ||
                    smart_sync_game_state_==L"restored_pending_cloud" || smart_sync_game_state_==L"restore_needs_recovery")++review;
            else if(smart_sync_game_state_==L"cancelled")++skipped;
            else ++failed;
            ++completed;
        }
        smart_sync_running_=false;
        if(closing_)co_return;
        const bool login=!smart_sync_login_route_.empty();
        const auto summary=std::wstring(login?L"SmartSync stopped. Reconnect Google Drive and run SmartSync again. · ":yielded_to_play?L"SmartSync stopped for play. Run again after closing the game. \u00b7 ":smart_sync_stop_requested_?L"SmartSync stopped · ":L"SmartSync finished · ")+
            std::to_wstring(synchronized)+L" synchronized · "+
            (uploaded?std::to_wstring(uploaded)+L" queued uploads verified · ":L"")+std::to_wstring(review)+L" need review · "+
            std::to_wstring(failed)+L" failed · "+std::to_wstring(skipped)+L" skipped"+
            (completed<total?L" · "+std::to_wstring(total-completed)+L" not checked":L"")+
            (review || (failed && !login)?L" · Open flagged games to review":L"");
        finish(summary,completed,total);
        record_event(login?L"[WARNING] "+summary:summary);
        if(!retained.empty())refresh_background_activity();
        else if(has_login_holds_ || !queued_game_ids_.empty())refresh_background_settings(false,true);
        co_await refresh_cloud_settings({},summary);
    }catch(...){
        smart_sync_running_=false;
        if(closing_)co_return;
        finish(L"SmartSync interrupted. Review each game's status and Activity before retrying.");
        record_event(L"SmartSync interrupted; no batch success reported.");
    }
}
