#pragma once
#include <functional>
#include <string>
#include <string_view>
#include <cstdint>
#include <windows.h>
#include <algorithm>
#include "launch_status.h"
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
#include <winrt/Microsoft.Windows.AppNotifications.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#endif
namespace saveborne {
enum class NativeNotice {checking,playing,saving,complete,review,queued,local_backup,test,transferring,waiting,verifying,no_save,local_play,local_only,local_saving,queue_changed,launch_cancelled};
inline const wchar_t* notice_title(NativeNotice notice){switch(notice){case NativeNotice::launch_cancelled:return L"Launch cancelled";case NativeNotice::queue_changed:return L"Upload queue updated";case NativeNotice::local_saving:return L"Saving local backup";case NativeNotice::local_play:return L"Local play · cloud sync skipped";case NativeNotice::local_only:return L"Local backup saved · cloud sync skipped";case NativeNotice::no_save:return L"No save detected yet";case NativeNotice::waiting:return L"Waiting for background synchronization";case NativeNotice::checking:return L"Checking cloud saves";case NativeNotice::playing:return L"Game running";case NativeNotice::saving:return L"Saving game progress";case NativeNotice::complete:return L"Synchronization complete";case NativeNotice::queued:return L"Synchronization queued";case NativeNotice::local_backup:return L"Local backup saved";case NativeNotice::test:return L"Saveborne notifications";default:return L"Save synchronization needs attention";}}
inline const wchar_t* notice_body(NativeNotice notice){switch(notice){case NativeNotice::launch_cancelled:return L"The game did not start. Saveborne left the current transfer alone.";case NativeNotice::queue_changed:return L"No upload was waiting for this game. Check Games for its latest status.";case NativeNotice::local_saving:return L"Capturing an encrypted local backup. Cloud synchronization is skipped for this session.";case NativeNotice::local_play:return L"This session uses local saves. No cloud download or upload will run.";case NativeNotice::local_only:return L"A verified local backup was retained. Cloud versions were not changed or resolved.";case NativeNotice::no_save:return L"The game closed. No matching save was found, so no backup or cloud upload was made.";case NativeNotice::waiting:return L"Finishing the current save transfer before checking this game. No game has started yet.";case NativeNotice::checking:return L"Checking encrypted cloud progress before play.";case NativeNotice::playing:return L"Saveborne will protect progress after the game closes.";case NativeNotice::saving:return L"Retaining a local backup and synchronizing with your chosen cloud.";case NativeNotice::complete:return L"Local and cloud progress were verified. Your game saves are up to date.";case NativeNotice::queued:return L"Your local backup was retained. Open Saveborne to review the pending cloud transfer.";case NativeNotice::local_backup:return L"A local backup was captured. Cloud synchronization was not reported.";case NativeNotice::test:return L"Windows accepted this local notification. No save or cloud operation was performed.";default:return L"Open Saveborne to review the session. Existing backups and recovery files were retained.";}}
inline std::wstring notice_game_name(std::wstring_view raw){
    std::wstring name(raw.substr(0,160));if(!name.empty() && name.back()>=0xd800 && name.back()<=0xdbff)name.pop_back();
    for(auto& character:name)if(character<32 || (character>=127 && character<=159) || character==0xfffe || character==0xffff)character=L' ';
    if(name.find_first_not_of(L' ')==name.npos)return {};return name;
}
inline std::wstring notice_escape(std::wstring_view value){
    std::wstring text;for(const auto character:value)switch(character){case L'&':text+=L"&amp;";break;case L'<':text+=L"&lt;";break;case L'>':text+=L"&gt;";break;case L'"':text+=L"&quot;";break;case L'\'':text+=L"&apos;";break;default:text+=character;}
    return text;
}
inline std::wstring notice_xml(NativeNotice notice,std::uint32_t error=0,std::wstring_view game={}){
    const auto name=notice==NativeNotice::test?std::wstring{}:notice_game_name(game);
    std::wstring xml=L"<toast duration=\"long\"><visual><binding template=\"ToastGeneric\"><text>";xml+=name.empty()?L"Saveborne":notice_escape(name);xml+=L"</text><text>";xml+=notice==NativeNotice::transferring?L"Synchronizing game saves":notice==NativeNotice::verifying?L"Verifying game saves":notice_title(notice);xml+=L"</text><text>";xml+=error?launch_status_text(notice==NativeNotice::queued?7u:6u,error):notice==NativeNotice::transferring?std::wstring(L"Transferring encrypted game progress."):notice==NativeNotice::verifying?std::wstring(L"Checking your saves before synchronization is marked complete."):std::wstring(notice_body(notice));xml+=L"</text>";
    if(notice==NativeNotice::waiting)xml+=L"<progress title=\"Current save transfer\" value=\"indeterminate\" valueStringOverride=\"Waiting…\" status=\"Your game starts after the transfer and pre-play checks\"/>";
    if(notice==NativeNotice::checking)xml+=L"<progress title=\"Pre-play check\" value=\"indeterminate\" valueStringOverride=\"Checking…\" status=\"Verifying local and cloud saves\"/>";
    if(notice==NativeNotice::verifying)xml+=L"<progress title=\"Save verification\" value=\"indeterminate\" valueStringOverride=\"Verifying…\" status=\"Checking integrity and cloud history\"/>";
    if(notice==NativeNotice::saving || notice==NativeNotice::transferring)xml+=L"<progress title=\"Encrypted save transfer\" value=\"{progressValue}\" valueStringOverride=\"{progressValueString}\" status=\"{progressStatus}\"/>";
    return xml+L"</binding></visual></toast>";
}
class NativeNotifications {
public:
    void game_name(std::wstring_view value){game_name_=notice_game_name(value);}
    bool start(std::function<void()> clicked={}) noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        try{manager_=winrt::Microsoft::Windows::AppNotifications::AppNotificationManager::Default();token_=manager_.NotificationInvoked([clicked](auto const&,auto const&){if(clicked)clicked();});manager_.Register();registered_=true;return enabled();}catch(...){return false;}
#else
        (void)clicked;return false;
#endif
    }
    bool enabled()const noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        try{return registered_ && manager_.Setting()==winrt::Microsoft::Windows::AppNotifications::AppNotificationSetting::Enabled;}catch(...){return false;}
#else
        return false;
#endif
    }
    bool show(NativeNotice notice,bool quiet=false,std::uint32_t error=0) noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        try{if(!enabled())return false;current_=notice;using namespace winrt::Microsoft::Windows::AppNotifications;AppNotification value(notice_xml(notice,error,game_name_));value.Tag(L"save-progress");value.Group(L"saveborne");value.SuppressDisplay(quiet);progress_=notice==NativeNotice::saving || notice==NativeNotice::transferring;sequence_=1;last_update_=0;
            if(progress_){AppNotificationProgressData data(sequence_);data.Value(0);data.ValueStringOverride(L"Working…");data.Status(L"Waiting for verified progress");value.Progress(data);}manager_.Show(value);return value.Id()!=0;}catch(...){return false;}
#else
        (void)notice;(void)quiet;(void)error;return false;
#endif
    }
    // Diagnostic-only, called from the launcher's MTA. Own tag/group; no banner
    // and no alteration of a real transfer's notification.
    bool probe_progress() noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        try{if(!enabled())return false;using namespace winrt::Microsoft::Windows::AppNotifications;AppNotification value(notice_xml(NativeNotice::saving));value.Tag(L"progress-probe");value.Group(L"diagnostics");value.SuppressDisplay(true);AppNotificationProgressData initial(1);initial.Value(0);initial.ValueStringOverride(L"Checking probe");initial.Status(L"Local diagnostic");value.Progress(initial);manager_.Show(value);if(!value.Id())return false;
            AppNotificationProgressData data(2);data.Value(0.5);data.ValueStringOverride(L"1 / 2 KiB");data.Status(L"Local diagnostic");const bool updated=manager_.UpdateAsync(data,L"progress-probe",L"diagnostics").get()==AppNotificationProgressResult::Succeeded;bool observed=false;for(const auto& item:manager_.GetAllAsync().get()){if(item.Id()==value.Id())observed=item.Progress() && item.Progress().ValueStringOverride()==L"1 / 2 KiB" && item.Progress().Value()==0.5;}manager_.RemoveByIdAsync(value.Id()).get();return updated && observed;
        }catch(...){return false;}
#else
        return false;
#endif
    }
    void verifying() noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        if(current_!=NativeNotice::verifying)show(NativeNotice::verifying);
#endif
    }
    void transfer(std::uint64_t complete,std::uint64_t total) noexcept{
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        try{if(!total || !enabled())return;if(current_==NativeNotice::checking || current_==NativeNotice::verifying)show(NativeNotice::transferring);if(!progress_)return;const auto now=GetTickCount64();if(now-last_update_<500 && complete<total)return;last_update_=now;using namespace winrt::Microsoft::Windows::AppNotifications;AppNotificationProgressData data(++sequence_);data.Value((std::min)(1.0,static_cast<double>(complete)/static_cast<double>(total)));data.ValueStringOverride(std::to_wstring(complete/1024)+L" / "+std::to_wstring(total/1024)+L" KiB");data.Status(L"Encrypted transfer");update(manager_,data);}catch(...){}
#else
        (void)complete;(void)total;
#endif
    }
    ~NativeNotifications(){
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
        if(registered_){try{manager_.NotificationInvoked(token_);manager_.Unregister();}catch(...){}}
#endif
    }
private:
    std::wstring game_name_;
#if defined(SAVEBORNE_APP_NOTIFICATIONS)
    static winrt::fire_and_forget update(winrt::Microsoft::Windows::AppNotifications::AppNotificationManager manager,winrt::Microsoft::Windows::AppNotifications::AppNotificationProgressData data){try{co_await manager.UpdateAsync(data,L"save-progress",L"saveborne");}catch(...){}}
    winrt::Microsoft::Windows::AppNotifications::AppNotificationManager manager_{nullptr};winrt::event_token token_{};
    NativeNotice current_=NativeNotice::test;bool registered_=false,progress_=false;std::uint32_t sequence_=0;ULONGLONG last_update_=0;
#endif
};
}
