// Explicit local pairing. Codes never enter Activity, banners or the clipboard.
struct SensitiveDeviceRequest {bool verify=false;std::string value;~SensitiveDeviceRequest(){if(!value.empty())SecureZeroMemory(value.data(),value.size());}};
struct SensitiveDeviceCode {std::wstring value;~SensitiveDeviceCode(){if(!value.empty())SecureZeroMemory(value.data(),value.size()*sizeof(wchar_t));}};
struct DeviceEnrollmentView {
    winrt::weak_ref<App> app;Microsoft::UI::Dispatching::DispatcherQueue queue{nullptr};
    Microsoft::UI::Dispatching::DispatcherQueueTimer timer{nullptr};std::shared_ptr<void> cancel;
    bool active=true,finished=false,expired=false,sharing=false;
    std::uint64_t focus_after_cancel=0;ULONGLONG expires=0;
};
static std::wstring device_code_error(std::uint32_t code){switch(code){
    case 160:return L"Choose Connect to allow pairing.";
    case 161:return L"Enter the six-digit code shown on your other device.";
    case 162:return L"Connect both devices to the same local network.";
    case 163:return L"Could not connect or verify the code. Check the code, keep the other pairing card open, use the same local network and check Saveborne's Windows firewall permission.";
    case 164:return L"The code did not match. Check it on your other device and try again.";
    case 165:return L"This code expired. Generate a new code on your other device.";
    case 166:return L"Pairing cancelled. Your existing settings and saves were kept.";
    case 167:return L"Too many connection attempts. Generate a new code.";
    case 168:return L"Confirmation was interrupted. Check setup on the new device before retrying; an existing profile will not be replaced.";
    case 170:return L"No artwork key was offered. On the other device, configure SteamGridDB artwork, select Include artwork settings and generate a new code.";
    case 171:return L"These devices use different vault keys. Both profiles were kept. Check the selected vault under Cloud on each device.";
    case 169:return L"This device's name could not be used. Existing settings were kept.";
    default:return profile_setup_error(code);
}}
static hstring enrollment_device_name(){wchar_t name[MAX_COMPUTERNAME_LENGTH+1]{};DWORD length=static_cast<DWORD>(std::size(name));return GetComputerNameW(name,&length)?hstring(name):hstring(L"Windows device");}
static bool valid_short_device_code(std::wstring_view value){
    if(value.size()!=6 && !(value.size()==7 && value[3]==L' '))return false;
    for(std::size_t index=0;index<value.size();++index)if(!(value.size()==7 && index==3) && (value[index]<L'0' || value[index]>L'9'))return false;return true;
}
void update_device_pairing_controls(){
    if(closing_ || !device_pairing_host_)return;
    const bool ready=profile_mode_ && workspace_state_==WorkspaceState::Ready,missing=workspace_state_==WorkspaceState::MissingProfile;
    const bool busy=device_enrollment_view_ && !device_enrollment_view_->finished;
    device_pairing_host_.Visibility(ready?Visibility::Visible:Visibility::Collapsed);device_pairing_join_.Visibility((missing || ready) && !busy?Visibility::Visible:Visibility::Collapsed);
    device_pairing_setup_.Visibility(!ready && !missing?Visibility::Visible:Visibility::Collapsed);
    device_pairing_start_.IsEnabled(ready && !busy && !profile_job_busy_ && !demo_mode);
    device_pairing_artwork_.IsEnabled(ready && !busy && !profile_job_busy_ && !demo_mode);
    device_pairing_switch_.Visibility(busy && device_enrollment_view_->sharing && device_enrollment_view_->active?Visibility::Visible:Visibility::Collapsed);
    device_pairing_start_.Visibility(busy?Visibility::Collapsed:Visibility::Visible);
    device_pairing_connect_.Content(box_value(ready?L"Verify pairing":L"Connect"));
    device_pairing_connect_.IsEnabled((missing || ready) && !busy && !profile_job_busy_ && !demo_mode && valid_short_device_code(device_pairing_input_.Text()));
    device_pairing_input_.IsEnabled(!busy);device_pairing_cancel_.Visibility(busy?Visibility::Visible:Visibility::Collapsed);device_pairing_progress_.IsActive(busy);device_pairing_progress_.Visibility(busy?Visibility::Visible:Visibility::Collapsed);
}
void switch_to_device_code_entry(){
    const auto view=device_enrollment_view_;
    if(closing_ || !view || !view->sharing || !view->active || view->finished)return;
    cancel_device_pairing();
    view->focus_after_cancel=device_pairing_generation_;
}
void cancel_device_pairing(){
    ++device_pairing_generation_;
    const auto view=device_enrollment_view_;if(!view || view->finished)return;view->active=false;if(view->timer)view->timer.Stop();saveborne_cloud_cancel_request(view->cancel.get());
    if(!closing_){device_pairing_code_.Text(L"");device_pairing_code_box_.Visibility(Visibility::Collapsed);device_pairing_status_.Text(L"Cancelling pairing…");device_pairing_cancel_.IsEnabled(false);device_pairing_switch_.Visibility(Visibility::Collapsed);}
}
fire_and_forget run_device_enrollment(std::shared_ptr<DeviceEnrollmentView> view,std::shared_ptr<SensitiveDeviceRequest> request,bool sharing){
    const auto lifetime=get_strong();
    try{
        const auto profile=profile_directory();const apartment_context ui;
        const auto ready=[](void* context,const wchar_t* text,std::size_t length)noexcept->std::uint32_t{
            try{if(!text || length!=7 || text[3]!=L' ')return 1;auto state=*static_cast<std::shared_ptr<DeviceEnrollmentView>*>(context);auto code=std::make_shared<SensitiveDeviceCode>();code->value.assign(text,length);
                return state->queue.TryEnqueue([state,code]{if(const auto app=state->app.get())if(!app->closing_ && state->active && !state->finished && app->device_enrollment_view_==state){app->device_pairing_code_.Text(code->value);app->device_pairing_code_box_.Visibility(Visibility::Visible);state->expires=GetTickCount64()+300000;app->device_pairing_status_.Text(L"Waiting for another device · expires in 5:00");state->timer.Start();}})?0u:1u;
            }catch(...){return 1;}
        };
        co_await resume_background();const auto result=sharing?saveborne::share_profile_device_code(profile,request->value,view->cancel.get(),ready,&view):request->verify?saveborne::verify_profile_device_code(profile,request->value,view->cancel.get()):saveborne::create_profile_from_device_code(profile,request->value,view->cancel.get());request.reset();co_await ui;
        view->finished=true;if(view->timer)view->timer.Stop();if(device_enrollment_cancel_==view->cancel)device_enrollment_cancel_.reset();finish_profile_job();if(closing_)co_return;
        device_pairing_code_.Text(L"");device_pairing_code_box_.Visibility(Visibility::Collapsed);device_pairing_cancel_.IsEnabled(true);
        // A successful atomic profile commit remains successful even if Cancel
        // or navigation won the race to this UI continuation. Never invite the
        // user to repeat enrollment over that newly protected profile.
        // Only switch direction once the listener has stopped. A late successful
        // connection or an uncertain receipt must keep its own result.
        if(result.code==166 && view->focus_after_cancel && view->focus_after_cancel==device_pairing_generation_ && view==device_enrollment_view_){
            update_device_pairing_controls();
            device_pairing_status_.Text(L"Enter the six digits shown on your other device.");
            device_pairing_input_.Focus(FocusState::Programmatic);
            co_return;
        }
        if(!view->active && result.code && result.code!=168){device_pairing_status_.Text(view->expired?L"This code expired. Generate a new code whenever you're ready.":L"Pairing cancelled. Generate a new code whenever you're ready.");update_device_pairing_controls();co_return;}
        if(result.code){device_pairing_status_.Text(device_code_error(result.code));update_device_pairing_controls();co_return;}
        const auto enrollment=Windows::Data::Json::JsonObject::Parse(result.json);const bool artwork=enrollment.GetNamedBoolean(L"artwork_copied",false);
        const auto peer=enrollment.GetNamedString(L"device",L"your other device");
        if(device_pairing_last_)device_pairing_last_.Text(L"Last paired with "+peer);
        if(enrollment.GetNamedBoolean(L"verified_existing",false)){
            const bool confirmed=enrollment.GetNamedBoolean(L"confirmed_to_host",false);
            const auto drive=enrollment.GetNamedString(L"drive_check",L"unchecked");
            const wchar_t* message=L"Vault keys match. Update both devices and verify again to compare Drive folders.";
            if(!confirmed)message=L"Vault keys match. Confirmation was interrupted. Generate a fresh code on the other device and try again.";
            else if(drive==L"same")message=L"Vault keys and selected Google Drive folder match. Use Cloud to check the latest backups.";
            else if(drive==L"different")message=L"Vault keys match, but the selected Google accounts or folders differ. Open Cloud on both devices and choose the same existing vault before syncing.";
            else if(drive==L"local_missing")message=L"Vault keys match. Open Cloud here, sign in and choose the same existing vault as your other device.";
            else if(drive==L"peer_missing")message=L"Vault keys match. On your other device, open Cloud and choose this device's existing vault.";
            else if(drive==L"both_missing")message=L"Vault keys match. Open Cloud on both devices and choose the same Google Drive vault.";
            device_pairing_status_.Text(message);
            record_event(message);
        }
        else if(sharing){device_pairing_status_.Text(artwork?L"Connected to "+peer+L". Artwork settings were copied. Google Drive sign-in stays separate.":L"Paired with "+peer+L". Sign in to Google Drive on that device and choose this same vault. It appears in cloud backups after its first upload.");record_event(artwork?L"Device confirmed connection and artwork settings. Google account credentials and saves were not transferred.":L"A new device confirmed pairing. Google account credentials and saves were not transferred.");}
        else{profile_mode_=true;config_path_.clear();update_workspace_state(WorkspaceState::Ready);device_pairing_input_.Text(L"");const bool confirmed=Windows::Data::Json::JsonObject::Parse(result.json).GetNamedBoolean(L"confirmed_to_host");device_pairing_status_.Text(confirmed?L"Device connected. Continue in Cloud to sign in and choose your existing vault.":L"This device was set up, but confirmation was interrupted. Keep this profile and continue in Cloud; do not pair again.");record_event(L"Device paired with independent protected settings. Cloud sign-in and vault verification are still required.");if(!navigation_probe)start_target_import({},TargetReadMode::Windows);navigate_device_page(L"cloud");}
        update_device_pairing_controls();
    }catch(...){view->finished=true;if(view->timer)view->timer.Stop();if(device_enrollment_cancel_==view->cancel)device_enrollment_cancel_.reset();finish_profile_job();if(!closing_){device_pairing_code_.Text(L"");device_pairing_code_box_.Visibility(Visibility::Collapsed);device_pairing_status_.Text(L"Pairing could not finish. Check setup on the new device before retrying. Existing profiles and saves were kept.");device_pairing_cancel_.IsEnabled(true);update_device_pairing_controls();}}
}
void begin_device_enrollment(std::shared_ptr<SensitiveDeviceRequest> request,bool sharing){
    auto view=std::make_shared<DeviceEnrollmentView>();view->app=get_weak();view->queue=window_.DispatcherQueue();view->timer=view->queue.CreateTimer();view->timer.Interval(std::chrono::seconds(1));
    view->cancel=std::shared_ptr<void>(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);if(!view->cancel)throw_hresult(E_OUTOFMEMORY);
    const auto weak=get_weak();const std::weak_ptr<DeviceEnrollmentView> state=view;
    view->timer.Tick([weak,state](auto const&,auto const&){if(const auto app=weak.get())if(const auto current=state.lock())if(!app->closing_ && current->active && !current->finished){const auto now=GetTickCount64();if(now>=current->expires){current->expired=true;app->cancel_device_pairing();return;}const auto remaining=(current->expires-now+999)/1000;app->device_pairing_status_.Text(L"Waiting for another device · expires in "+std::to_wstring(remaining/60)+L":"+(remaining%60<10?L"0":L"")+std::to_wstring(remaining%60));}});
    view->sharing=sharing;
    if(sharing)device_pairing_input_.Text(L"");
    device_enrollment_view_=view;device_enrollment_cancel_=view->cancel;profile_job_busy_=true;device_pairing_cancel_.IsEnabled(true);device_pairing_status_.Text(sharing?L"Generating your pairing code…":L"Finding and authenticating your other device…");update_device_pairing_controls();run_device_enrollment(view,std::move(request),sharing);
}
fire_and_forget share_device_code(){
    const auto lifetime=get_strong();if(closing_ || demo_mode || (isolated_fixture && !device_setup_probe) || profile_job_busy_ || error_dialog_visible_ || peer_dialog_open_ || workspace_state_!=WorkspaceState::Ready)co_return;
    try{const auto generation=device_pairing_generation_;profile_job_busy_=true;device_pairing_status_.Text(L"Finding your local network…");update_device_pairing_controls();const apartment_context ui;co_await resume_background();const auto addresses=device_setup_probe?std::vector<std::wstring>{L"127.0.0.1"}:saveborne::device_enrollment_addresses();co_await ui;finish_profile_job();if(closing_)co_return;if(generation!=device_pairing_generation_){update_device_pairing_controls();co_return;}
        if(addresses.empty()){device_pairing_status_.Text(L"Connect to your local network, then try again.");update_device_pairing_controls();co_return;}
        Windows::Data::Json::JsonObject model;model.Insert(L"ip",Windows::Data::Json::JsonValue::CreateStringValue(addresses.front()));model.Insert(L"device",Windows::Data::Json::JsonValue::CreateStringValue(enrollment_device_name()));model.Insert(L"consent",Windows::Data::Json::JsonValue::CreateBooleanValue(true));model.Insert(L"short_code",Windows::Data::Json::JsonValue::CreateBooleanValue(true));const auto artwork=device_pairing_artwork_.IsChecked();model.Insert(L"include_artwork",Windows::Data::Json::JsonValue::CreateBooleanValue(artwork && artwork.Value()));auto request=std::make_shared<SensitiveDeviceRequest>();request->value=to_string(model.Stringify());begin_device_enrollment(std::move(request),true);
    }catch(...){finish_profile_job();if(!closing_){device_pairing_status_.Text(L"Could not start pairing. Existing keys and saves were kept.");update_device_pairing_controls();}}
}
fire_and_forget join_using_short_code(){
    const auto lifetime=get_strong();if(closing_ || demo_mode || (isolated_fixture && !device_setup_probe) || profile_job_busy_ || (workspace_state_!=WorkspaceState::MissingProfile && !(profile_mode_ && workspace_state_==WorkspaceState::Ready)) || !valid_short_device_code(device_pairing_input_.Text()))co_return;
    #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    const bool fixture_loopback=device_setup_probe && navigation_probe;
    #else
    constexpr bool fixture_loopback=false;
    #endif
    if(device_setup_probe && !fixture_loopback){device_pairing_status_.Text(L"Synthetic fixture: connection submission is disabled. No network request or profile creation was made.");co_return;}
    try{const auto generation=device_pairing_generation_;auto request=std::make_shared<SensitiveDeviceRequest>();Windows::Data::Json::JsonObject model;request->verify=workspace_state_==WorkspaceState::Ready;
        if(request->verify)model.Insert(L"verify_only",Windows::Data::Json::JsonValue::CreateBooleanValue(true));
        model.Insert(L"code",Windows::Data::Json::JsonValue::CreateStringValue(device_pairing_input_.Text()));device_pairing_input_.Text(L"");model.Insert(L"device",Windows::Data::Json::JsonValue::CreateStringValue(enrollment_device_name()));model.Insert(L"consent",Windows::Data::Json::JsonValue::CreateBooleanValue(true));request->value=to_string(model.Stringify());profile_job_busy_=true;update_device_pairing_controls();const apartment_context ui;co_await resume_background();const auto addresses=fixture_loopback?std::vector<std::wstring>{L"127.0.0.1"}:saveborne::device_enrollment_addresses();co_await ui;finish_profile_job();if(closing_)co_return;if(generation!=device_pairing_generation_){update_device_pairing_controls();co_return;}
        if(addresses.empty()){device_pairing_status_.Text(L"Connect both devices to the same local network, then try again.");update_device_pairing_controls();co_return;}
        model=Windows::Data::Json::JsonObject::Parse(to_hstring(request->value));Windows::Data::Json::JsonArray interfaces;for(const auto& ip:addresses)interfaces.Append(Windows::Data::Json::JsonValue::CreateStringValue(ip));model.Insert(L"interfaces",interfaces);request->value=to_string(model.Stringify());begin_device_enrollment(std::move(request),false);
    }catch(...){finish_profile_job();if(!closing_){device_pairing_status_.Text(L"Could not connect. Existing profiles and saves were kept.");update_device_pairing_controls();}}
}
void connect_device_by_code(){navigate_device_page(L"devices");update_device_pairing_controls();if(workspace_state_==WorkspaceState::MissingProfile)device_pairing_input_.Focus(FocusState::Programmatic);}
