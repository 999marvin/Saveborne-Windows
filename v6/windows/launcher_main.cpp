#include "launcher_job.h"
#include "location_inventory.h"
#include <Windows.h>
#include <shlobj.h>
#include <shellapi.h>
#include <roapi.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <stdexcept>
#include <vector>
#include <thread>
#include "native_notifications.h"
#include "main_instance.h"
#include "runtime_locator.h"
#include "background_agent.h"
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
#include <MddBootstrap.h>
#endif
#pragma comment(linker,"/manifestdependency:\"type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'\"")
namespace {
constexpr int review_choice=101,local_choice=102;
int held_launch_choice(std::uint32_t code,const std::wstring& game){
    if(saveborne::offers_launch_setup(code)){
        const auto reason=saveborne::launch_status_text(6,code);
        const auto text=game+(game.empty()?L"":L"\n\n")+reason+L"\n\nOpen Saveborne and select this game for Launch setup?";
        return MessageBoxW(nullptr,text.c_str(),L"Check launch settings",MB_YESNO|MB_ICONWARNING|MB_SETFOREGROUND)==IDYES?review_choice:IDCANCEL;
    }
    const bool sign_in=saveborne::offers_drive_sign_in(code);
    if(sign_in || saveborne::offers_cloud_review(code)){
        const TASKDIALOG_BUTTON buttons[]{
            {review_choice,sign_in?L"Open Cloud\nChoose Reconnect Google Drive, then retry from Steam.":L"Review cloud saves\nOpen this game's backup list in Saveborne. Nothing is replaced until you confirm."},
            {local_choice,L"Play locally this time\nSkip downloads and uploads. Cloud progress stays unchanged."}
        };
        TASKDIALOGCONFIG dialog{};
        dialog.cbSize=sizeof(dialog);dialog.pszWindowTitle=L"Saveborne";
        dialog.dwFlags=TDF_USE_COMMAND_LINKS|TDF_ALLOW_DIALOG_CANCELLATION;
        dialog.dwCommonButtons=TDCBF_CANCEL_BUTTON;
        dialog.pszMainInstruction=sign_in?L"Google Drive needs sign-in":code==128?L"Cloud progress found on first launch":L"Choose which save to keep";
        const auto description=game+(game.empty()?L"":L"\n\n")+(sign_in?
            L"Saveborne could not check for newer progress. Your local save may be older than the copy in Google Drive.":code==128?
            L"No local save was found. Choose a cloud backup and review where to restore it before playing.":
            L"Local and cloud progress need review. Open Saveborne to compare the versions before playing.");
        dialog.pszContent=description.c_str();
        dialog.pButtons=buttons;dialog.cButtons=2;dialog.nDefaultButton=review_choice;
        int choice=IDCANCEL;
        if(SUCCEEDED(TaskDialogIndirect(&dialog,&choice,nullptr,nullptr)))return choice;
    }
    const auto prompt=game+(game.empty()?L"":L"\n\n")+saveborne::local_play_prompt(code);
    return MessageBoxW(nullptr,prompt.c_str(),L"Play with local saves?",MB_YESNO|MB_DEFBUTTON2|MB_ICONWARNING|MB_SETFOREGROUND)==IDYES?local_choice:IDCANCEL;
}

std::wstring known_folder(REFKNOWNFOLDERID id) {
    PWSTR value=nullptr;const auto status=SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&value);
    std::wstring result;if(SUCCEEDED(status) && value) result=value;CoTaskMemFree(value);
    if(result.empty()) throw std::runtime_error("Known folder unavailable");return result;
}
const wchar_t* message(std::uint32_t code) noexcept {
    switch(code) {
    case 1:return L"This shortcut is not a valid Saveborne launch registration. Open Saveborne to review it.";
    case 6:return L"A game session or settings operation is already active. Check Saveborne before trying again.";
    case 21:case 22:return L"Saveborne could not open its existing profile safely. Open Saveborne and finish setup first.";
    case 48:return L"The operation stopped. The session and any captured backup were kept. Open Saveborne to review or retry.";
    case 80:return L"This registration requires a configured cloud connection or an approved local offline policy. Open Saveborne to review the registration.";
    case 81:return L"Windows could not start the registered game. Open Saveborne to review its executable and working folder.";
    case 139:return L"An interrupted restore affects this game. Open Cloud in Saveborne and choose Finish interrupted recovery before playing.";
    case 138:return L"Saveborne could not confirm the backup or upload for this session. Check Backup history and Activity before continuing on another device.";
    case 82:return L"Saveborne could not confirm the launch state. The game may still be running. Check it before retrying; automatic backup was held.";
    case 83:return L"Saveborne could not verify that every game process exited. Automatic backup was held. Check the game and review the session in Saveborne.";
    case 84:return L"This Saveborne launch registration was not found. Open Saveborne to review the shortcut.";
    case 85:return L"Saveborne could not verify the registered save folders or confirm that their writers were closed. The game was not started.";
    case 86:return L"The game closed, but Saveborne held its backup for review. Open Saveborne to inspect the session. No synchronization was reported.";
    case 87:return L"Saveborne retained a backup but could not finish attaching it to this session. Keep the backup and review the session before retrying. No synchronization was reported.";
    case 88:case 55:return L"Local and cloud saves need review before this session can continue. Backups and any downloaded save were retained. Open Saveborne and review this game's cloud backup.";
    case 129:return L"This build is missing Google sign-in. Install a build with Google Drive support.";
    case 128:return L"Cloud progress exists for this game. Choose Recover cloud save in the Saveborne game menu.";
    case 126:return L"Your cloud save could not be downloaded. Reconnect and launch again to get your progress.";
    case 127:return L"Saveborne could not check Google Drive. Reconnect and launch again.";
    case 117:return L"The game file moved or is missing. Check the game file in Launch setup.";
    case 119:return L"The game exited with an error before Saveborne found a save. No backup was created or uploaded. Launch again and save in the game.";
    case 118:return L"An unfinished sync is holding the previous game path. Open Launch setup and choose Retry synchronization. To keep the backup for review instead, choose Save setup. Then launch again.";
    case 109:return L"Cloud history is still changing after rechecking. Keep your local and cloud backups, wait a moment, then retry synchronization in Saveborne.";
    case 140:return L"Google storage is full. Free up space in your Google account, then retry the upload in Saveborne.";
    case 110:return L"The cloud upload budget is reached. The local backup was retained. Open Cloud in Saveborne to review the budget.";
    case 130:return L"The local save or setup changed after capture. Saveborne kept the backup. Close the game, check its save location and choose Synchronize now in Saveborne.";
    case 111:return L"Saveborne held the incoming save for recovery review. The game was not started. Keep the retained backup and recovery files, and open this game's backup history before retrying.";
    case 41:return L"This build needs a valid Google Drive app registration.";
    case 40:case 42:case 43:return L"Open Saveborne and reconnect the configured Google account before launching with cloud synchronization.";
    case 44:return L"Cloud storage could not be reached. The session and any captured backup were retained. Open Saveborne to review or retry.";
    default:return L"Saveborne could not complete this launch operation. Open Saveborne to review the session before retrying.";
    }
}
}
int WINAPI wWinMain(HINSTANCE,HINSTANCE,PWSTR,int) {
    try {
        int count=0;wchar_t** raw=CommandLineToArgvW(GetCommandLineW(),&count);
        if(!raw) return 1;
        std::vector<std::wstring> arguments;try {for(int i=1;i<count;++i) arguments.emplace_back(raw[i]);} catch(...) {LocalFree(raw);throw;}LocalFree(raw);
        const auto binding=saveborne::parse_launch_arguments(arguments);
        bool local_only=binding && arguments.size()==3;
        const bool agent=arguments.size()==1 && arguments[0]==L"--background-sync";
        const bool progress_test=arguments.size()==1 && arguments[0]==L"--notification-progress-probe";
        const bool notification_test=arguments.size()==1 && (arguments[0]==L"--notification-probe" || progress_test);
#if !defined(SAVEBORNE_ENABLE_UI_PROBES) || SAVEBORNE_ENABLE_UI_PROBES != 1
        // Developer probes must refuse before runtime/notification initialization,
        // forwarding, profile access or any possible foreground activation.
        if(notification_test)return ERROR_NOT_SUPPORTED;
#endif
        const bool notification_activation=!arguments.empty() && std::wstring_view(arguments[0]).starts_with(L"----AppNotificationActivated:");
        if(!binding && !agent && !notification_activation && !notification_test) {MessageBoxW(nullptr,message(1),L"Saveborne",MB_OK|MB_ICONERROR);return 1;}
        if(agent){const auto current=saveborne::current_runtime();wchar_t self[32768]{};const auto size=GetModuleFileNameW(nullptr,self,32768);if(current && size && size<32768 && _wcsicmp(self,current->launcher.c_str())!=0)return saveborne::start_background_agent(current->launcher)?0:7;}
        if(binding){if(const auto forwarded=saveborne::forward_current_launcher(std::wstring(binding->begin(),binding->end()),saveborne::runtime_registry_key,local_only))return *forwarded;}
        const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init)) throw std::runtime_error("Apartment unavailable");
        struct Cleanup {~Cleanup(){winrt::clear_factory_cache();RoUninitialize();}} cleanup;
        struct RuntimeScope{bool ready=false;RuntimeScope(){
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
            const PACKAGE_VERSION minimum{};ready=SUCCEEDED(MddBootstrapInitialize2(0x00010008,L"",minimum,MddBootstrapInitializeOptions_None));
#endif
        }~RuntimeScope(){
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
            if(ready){winrt::clear_factory_cache();MddBootstrapShutdown();}
#endif
        }} runtime;
        const auto open_app=[] {if(saveborne::activate_existing_main())return;std::wstring path(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,path.data(),static_cast<DWORD>(path.size()));if(!size || size>=path.size())return;path.resize(size);const auto runtime=saveborne::current_runtime();const auto app=runtime?runtime->application:std::filesystem::path(path).parent_path()/L"Saveborne.exe";std::thread([app]{const auto init=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);if(SUCCEEDED(init)){ShellExecuteW(nullptr,L"open",app.c_str(),nullptr,app.parent_path().c_str(),SW_SHOWNORMAL);CoUninitialize();}}).join();};
        saveborne::NativeNotifications notifications;if(runtime.ready)notifications.start(open_app);
        if(notification_activation){open_app();return 0;}
        if(notification_test)return (progress_test?notifications.probe_progress():notifications.show(saveborne::NativeNotice::test,true))?0:ERROR_NOT_SUPPORTED;
        using namespace winrt::Windows::Data::Json;
        JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(known_folder(FOLDERID_Documents)));
        locations.Insert(L"roaming",JsonValue::CreateStringValue(known_folder(FOLDERID_RoamingAppData)));
        const auto local=known_folder(FOLDERID_LocalAppData);locations.Insert(L"local",JsonValue::CreateStringValue(local));locations.Insert(L"home",JsonValue::CreateStringValue(known_folder(FOLDERID_Profile)));
        JsonArray quiver;for(const auto& path:saveborne::quiver_data_roots()) quiver.Append(JsonValue::CreateStringValue(path));
        JsonObject selected;selected.Insert(L"discovered-quiver",quiver);locations.Insert(L"selected",selected);
        JsonObject scan;scan.Insert(L"locations",locations);
        wchar_t computer[MAX_COMPUTERNAME_LENGTH+1]{};DWORD length=MAX_COMPUTERNAME_LENGTH+1;
        if(!GetComputerNameW(computer,&length)) throw std::runtime_error("Device unavailable");
        std::wstring module(32768,L'\0');const auto module_length=GetModuleFileNameW(nullptr,module.data(),static_cast<DWORD>(module.size()));if(!module_length || module_length>=module.size())throw std::runtime_error("Module unavailable");module.resize(module_length);
        auto registration=saveborne::read_google_application_registration(std::filesystem::path(module).parent_path()/L"Saveborne.Google.json");if(registration->code==96)registration=saveborne::read_google_application_registration(std::filesystem::path(local)/L"Saveborne"/L"GoogleApp"/L"Saveborne.Google.json");
        const auto profile=std::filesystem::path(local)/L"Saveborne"/L"Profile-v6";
        if(agent){const auto code=saveborne::run_background_agent(profile,winrt::to_string(scan.Stringify()),registration->code==0?registration->json:std::string{},notifications);if(code==ERROR_REVISION_MISMATCH){const auto current=saveborne::current_runtime();return current && saveborne::start_background_agent(current->launcher)?0:7;}if(code==0){const auto state=saveborne::profile_launch_settings(profile,"{\"action\":\"background_read\"}");if(!state.code && JsonObject::Parse(state.json).GetNamedObject(L"policy").GetNamedBoolean(L"enabled"))saveborne::start_background_agent(std::filesystem::path(module));}return static_cast<int>(code);}
        JsonObject label_request;label_request.Insert(L"action",JsonValue::CreateStringValue(L"label"));label_request.Insert(L"binding_id",JsonValue::CreateStringValue(winrt::to_hstring(*binding)));
        const auto label=saveborne::profile_launch_settings(profile,winrt::to_string(label_request.Stringify()));
        const auto title=label.code?winrt::hstring{}:JsonObject::Parse(label.json).GetNamedString(L"name",L"");
        notifications.game_name(title);
        struct NoticeContext{saveborne::NativeNotifications* notices;bool* local_only;};NoticeContext notice_context{&notifications,&local_only};
        const auto progress=[](void* context,std::uint32_t phase,std::uint64_t done,std::uint64_t total){auto& relay=*static_cast<NoticeContext*>(context);auto& notice=*relay.notices;if(phase==1)notice.show(*relay.local_only?saveborne::NativeNotice::local_play:saveborne::NativeNotice::checking);else if(phase==2)notice.show(*relay.local_only?saveborne::NativeNotice::local_play:saveborne::NativeNotice::playing);else if(phase==3)notice.show(*relay.local_only?saveborne::NativeNotice::local_saving:saveborne::NativeNotice::saving);else if(phase==4)notice.show(saveborne::NativeNotice::waiting);else if(phase==106 || phase==111 || phase==113)notice.verifying();else if((phase==110 || phase==112) && total)notice.transfer(done,total);};
        const auto launch=[&]{
            return saveborne::launch_with_transfer_retry([&]{
                return saveborne::run_local_launcher_job(profile,*binding,winrt::to_string(scan.Stringify()),std::wstring(computer,length),nullptr,false,registration->code==0?registration->json:std::string{},progress,&notice_context,local_only);
            },[&]{
                std::wstring prompt(title);
                if(!prompt.empty())prompt+=L"\n\n";
                prompt+=L"A save transfer was still running after 30 seconds. Retry to start as soon as it finishes, or cancel this launch. The transfer will continue either way.";
                return MessageBoxW(nullptr,prompt.c_str(),L"Waiting for a save transfer",MB_RETRYCANCEL|MB_ICONINFORMATION|MB_DEFBUTTON2)==IDRETRY;
            });
        };
        auto result=launch();
        const bool offered_local=saveborne::offers_local_play(result.code,local_only,result.game_observed);
        auto choice=offered_local?held_launch_choice(result.code,std::wstring(title)):IDCANCEL;
        if(choice==local_choice){
            local_only=true;
            result=launch();
        }
        if(result.transfer_wait_expired){
            notifications.show(saveborne::NativeNotice::launch_cancelled,true);
            return ERROR_CANCELLED;
        }
        const bool offered_setup=!result.game_observed && saveborne::offers_launch_setup(result.code);
        if(offered_setup)choice=held_launch_choice(result.code,std::wstring(title));
        if(choice==review_choice){
            const auto id=saveborne::parse_review_id(*binding);
            if(!id || !saveborne::focus_cloud_review(*id)){
                const auto current=saveborne::current_runtime();
                const auto app=current?current->application:std::filesystem::path(module).parent_path()/L"Saveborne.exe";
                const auto args=L"--review-game "+std::wstring(binding->begin(),binding->end());
                if(reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",app.c_str(),args.c_str(),app.parent_path().c_str(),SW_SHOWNORMAL))<=32)open_app();
            }
        }
        const auto background=saveborne::profile_launch_settings(profile,"{\"action\":\"background_read\"}");if(!background.code && JsonObject::Parse(background.json).GetNamedObject(L"policy").GetNamedBoolean(L"enabled"))saveborne::start_background_agent(std::filesystem::path(module));
        if(result.code!=0) {const bool queued=saveborne::postgame_retry_pending(result);notifications.show(queued?saveborne::NativeNotice::queued:saveborne::NativeNotice::review,false,result.code);if(!queued && !offered_setup && (!offered_local || local_only) && !saveborne::existing_main_window())MessageBoxW(nullptr,message(result.code),L"Saveborne",MB_OK|MB_ICONERROR|MB_SETFOREGROUND);return static_cast<int>(result.code);}
        if(const auto warning=saveborne::launch_display_code(result))
            notifications.show(saveborne::NativeNotice::review,false,warning);
        else notifications.show(result.awaiting_first_save?saveborne::NativeNotice::no_save:result.local_only?saveborne::NativeNotice::local_only:result.cloud_completed?saveborne::NativeNotice::complete:result.game_exit_code?saveborne::NativeNotice::review:saveborne::NativeNotice::local_backup);
        if(result.game_exit_code!=0 && !result.awaiting_first_save) MessageBoxW(nullptr,L"The game exited with an error. Saveborne captured a local backup and left the session for review. No cloud synchronization was performed.",L"Saveborne",MB_OK|MB_ICONWARNING);
        return result.game_exit_code;
    } catch(...) {MessageBoxW(nullptr,message(7),L"Saveborne",MB_OK|MB_ICONERROR);return 7;}
}
