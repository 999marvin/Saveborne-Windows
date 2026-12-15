// Queue failures from explicit actions; keep undeliverable alerts in Activity.
// No secrets or raw exception text.
fire_and_forget show_error(std::wstring title,std::wstring message) {
    const auto lifetime=get_strong();
    if(closing_ || quit_requested_)co_return;
    if(error_messages_.size()>=8) co_return;
    if(std::find(error_messages_.begin(),error_messages_.end(),std::make_pair(title,message))==error_messages_.end())
        error_messages_.emplace_back(std::move(title),std::move(message));
    if(error_dialog_visible_) co_return;
    error_dialog_visible_=true;
    try {
        while(!closing_ && !quit_requested_ && !error_messages_.empty()) {
            const auto entry=error_messages_.front();
            if(!window_.Content() || !window_.Content().XamlRoot()) break;
            ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());
            dialog.Title(box_value(entry.first));dialog.Content(label(entry.second.c_str(),14));
            dialog.CloseButtonText(L"Close");dialog.DefaultButton(ContentDialogButton::Close);
            co_await dialog.ShowAsync();
            if(closing_ || quit_requested_)break;
            if(!error_messages_.empty() && error_messages_.front()==entry)error_messages_.pop_front();
        }
    } catch(...) {}
    // Another native dialog may reject ShowAsync. Retain its sanitized message
    // in the bounded session log instead of silently discarding the whole queue.
    if(!closing_ && !quit_requested_)try{
        for(const auto& entry:error_messages_)record_event(L"[WARNING] "+entry.first+L" · "+entry.second);
    }catch(...){}
    error_messages_.clear();
    error_dialog_visible_=false;
}
ContentDialog profile_setup_prompt(ComboBox& choice) {
    ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Set up Saveborne"));
    StackPanel content;content.Spacing(12);
    content.Children().Append(label(L"Choose how this device will protect your backups.",14));
    choice=ComboBox();choice.HorizontalAlignment(HorizontalAlignment::Stretch);
    choice.Items().Append(box_value(L"Join an existing vault with a pairing code"));
    choice.Items().Append(box_value(L"Start a new vault"));choice.SelectedIndex(0);
    content.Children().Append(choice);
    content.Children().Append(label(L"On your configured device, open Pairing → Connect another device. Enter its code here, then sign in to Google Drive and choose the same vault. Your encryption key is transferred securely during pairing; no key file is needed. Choose Start a new vault for your first device.",14));
    dialog.Content(content);dialog.PrimaryButtonText(L"Continue");dialog.CloseButtonText(L"Cancel");dialog.DefaultButton(ContentDialogButton::Close);return dialog;
}
static std::wstring profile_setup_error(std::uint32_t code) {
    if(code==5)return L"A Saveborne profile already exists here. It was kept, including its original recovery key. Setup cannot replace an existing profile.";
    return profile_job_error(code);
}
fire_and_forget set_up_saveborne() {
    const auto lifetime=get_strong();if(profile_job_busy_ || demo_mode || error_dialog_visible_ || workspace_state_!=WorkspaceState::MissingProfile) co_return;
    try {
        profile_job_busy_=true;
        ComboBox choice{nullptr};const auto confirm=profile_setup_prompt(choice);
        if(co_await confirm.ShowAsync()!=ContentDialogResult::Primary) {finish_profile_job();co_return;}
        if(closing_){finish_profile_job();co_return;}
        if(choice.SelectedIndex()==0){finish_profile_job();connect_device_by_code();co_return;}
        targets_note_.Text(L"Setting up Saveborne on this device…");
        const auto directory=profile_directory();const apartment_context ui;
        co_await resume_background();const auto result=saveborne::create_profile(directory);co_await ui;
        finish_profile_job();
        if(closing_)co_return;
        if(result.code==0) {
            profile_mode_=true;config_path_.clear();targets_note_.Text(L"Saveborne is ready for local backups. Open Cloud to connect your account.");
            record_event(L"Protected Saveborne setup completed.");start_target_import({},TargetReadMode::Windows);
            navigate_device_page(L"cloud");
        } else {targets_note_.Text(profile_setup_error(result.code));show_error(L"Saveborne setup failed",profile_setup_error(result.code));}
    } catch(...) {finish_profile_job();show_error(L"Saveborne setup failed",L"Could not create the profile. Existing files were kept.");}
}
