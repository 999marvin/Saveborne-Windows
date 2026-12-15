#pragma once
#include "runtime_locator.h"
#include <sddl.h>
#include <vector>
#include <stdexcept>
#include <map>
#include <set>
#include <algorithm>
#include <optional>
namespace saveborne {
inline std::wstring upload_queue_summary(unsigned queued,unsigned login){
    if(!login && !queued)return L"No uploads queued";
    std::wstring summary;
    if(queued)summary=std::to_wstring(queued)+(queued==1?L" game queued":L" games queued");
    if(login){
        if(queued)summary+=L" · ";
        summary+=std::to_wstring(login)+(login==1?L" game waiting for Google sign-in":L" games waiting for Google sign-in");
    }
    return summary;
}
// Transient history churn gets three delayed retries per game. After that the
// retained capture waits for an explicit wake/retry, without a network spin.
class BackgroundHistoryRetries {
public:
    std::optional<DWORD> next(std::wstring_view target,ULONGLONG now=GetTickCount64()){
        if(target.empty() || target.size()>1024 || (attempts_.size()>=128 && !attempts_.contains(target)))return std::nullopt;
        auto& retry=attempts_[std::wstring(target)];
        if(retry.attempts>=3)return std::nullopt;
        retry.transport_failures=0;
        const DWORD delay=30000u<<retry.attempts++;
        retry.due=now+delay;
        return delay;
    }
    // A transient Drive failure may be limited to one account or game.
    // Give the next target a chance, but throttle bursts during an outage.
    DWORD unavailable(const std::wstring& target,ULONGLONG now=GetTickCount64()){
        if(target.empty() || target.size()>1024 || (attempts_.size()>=128 && !attempts_.contains(target)))return 30000;
        auto& retry=attempts_[target];
        retry.transport_failures=(std::min)(retry.transport_failures+1,4u);
        retry.due=now+(30000ull<<(retry.transport_failures-1));
        if(++consecutive_failures_<2)return 0;
        consecutive_failures_=0;
        return 30000;
    }
    void network_changed(){
        consecutive_failures_=0;
        for(auto& entry:attempts_)if(entry.second.transport_failures)entry.second.due=1;
    }
    std::uint32_t delayed_code()const{
        const Retry* earliest=nullptr;
        for(const auto& [id,retry]:attempts_)
            if(!held_.contains(id) && (!earliest || retry.due<earliest->due))earliest=&retry;
        return earliest?(earliest->transport_failures?44u:109u):0u;
    }
    void hold(const std::wstring& target,std::uint32_t code){held_[target]=code;}
    std::uint32_t review_code(bool login_pending=false)const{
        if(login_pending)return 42;
        for(const auto& [id,code]:held_)if(code==40 || code==42)return code;
        return held_.empty()?0u:held_.begin()->second;
    }
    std::vector<std::wstring> ready(const std::set<std::wstring>& queued,DWORD& wait,ULONGLONG now=GetTickCount64()){
        const auto removed=[&](const auto& entry){return !queued.contains(entry.first);};
        std::erase_if(attempts_,removed);
        std::erase_if(held_,removed);
        wait=INFINITE;
        std::vector<std::wstring> eligible;
        for(const auto& id:queued){
            if(held_.contains(id))continue;
            const auto retry=attempts_.find(id);
            if(retry==attempts_.end() || retry->second.due<=now)eligible.push_back(id);
            else wait=(std::min)(wait,static_cast<DWORD>(retry->second.due-now));
        }
        // Untried games first, then the oldest due retry. Otherwise a slow
        // failed request can already be due again when the next pass starts.
        const auto due=[this](const auto& target){
            const auto retry=attempts_.find(target);
            return retry==attempts_.end()?0ull:retry->second.due;
        };
        std::stable_sort(eligible.begin(),eligible.end(),[&](const auto& a,const auto& b){return due(a)<due(b);});
        return eligible;
    }
    void completed(const std::wstring& target){attempts_.erase(target);held_.erase(target);consecutive_failures_=0;}
    void requested(){attempts_.clear();held_.clear();consecutive_failures_=0;}
    void reconnected(){
        std::erase_if(held_,[](const auto& entry){return entry.second==40 || entry.second==42;});
    }
private:
    unsigned consecutive_failures_=0;
    struct Retry{unsigned attempts=0,transport_failures=0;ULONGLONG due=0;};
    std::map<std::wstring,Retry,std::less<>> attempts_;
    std::map<std::wstring,std::uint32_t> held_;
};
inline std::wstring agent_object_name(const wchar_t* leaf,const wchar_t* scope=L"Background.v6"){
    HANDLE token=nullptr;if(!OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&token))throw std::runtime_error("Agent identity");DWORD size=0;GetTokenInformation(token,TokenUser,nullptr,0,&size);std::vector<BYTE> bytes(size);const auto ok=GetTokenInformation(token,TokenUser,bytes.data(),size,&size);CloseHandle(token);if(!ok)throw std::runtime_error("Agent identity");LPWSTR sid=nullptr;if(!ConvertSidToStringSidW(reinterpret_cast<TOKEN_USER*>(bytes.data())->User.Sid,&sid))throw std::runtime_error("Agent identity");const auto name=std::wstring(L"Local\\Saveborne.")+scope+L"."+sid+L"."+leaf;LocalFree(sid);return name;
}
inline bool background_agent_running(const wchar_t* scope=L"Background.v6")noexcept{try{const auto name=agent_object_name(L"owner",scope);const auto handle=OpenMutexW(SYNCHRONIZE|MUTEX_MODIFY_STATE,FALSE,name.c_str());if(!handle)return false;const auto state=WaitForSingleObject(handle,0);if(state==WAIT_OBJECT_0 || state==WAIT_ABANDONED)ReleaseMutex(handle);CloseHandle(handle);return state==WAIT_TIMEOUT;}catch(...){return false;}}
inline void signal_background_agent(bool stop=false,const wchar_t* scope=L"Background.v6")noexcept{try{const auto name=agent_object_name(stop?L"stop":L"wake",scope);const auto event=OpenEventW(EVENT_MODIFY_STATE,FALSE,name.c_str());if(event){SetEvent(event);CloseHandle(event);}}catch(...){}}
inline bool signal_google_reconnected(const wchar_t* scope=L"Background.v6")noexcept{
    try{
        const auto name=agent_object_name(L"google-reconnected",scope);
        const auto event=OpenEventW(EVENT_MODIFY_STATE,FALSE,name.c_str());
        if(!event)return false;
        const bool sent=SetEvent(event)!=FALSE;
        CloseHandle(event);
        return sent;
    }catch(...){return false;}
}
inline bool start_background_agent(const std::filesystem::path& launcher,bool reconnect=false)noexcept{
    try{if(background_agent_running()){if(reconnect)return signal_google_reconnected();signal_background_agent();return true;}CurrentRuntime candidate{launcher.parent_path()/L"Saveborne.exe",launcher};if(!valid_runtime(candidate))return false;auto command=L"\""+launcher.wstring()+L"\" --background-sync";STARTUPINFOW startup{};startup.cb=sizeof(startup);startup.dwFlags=STARTF_USESHOWWINDOW;startup.wShowWindow=SW_HIDE;PROCESS_INFORMATION process{};if(!CreateProcessW(launcher.c_str(),command.data(),nullptr,nullptr,FALSE,CREATE_NO_WINDOW,nullptr,launcher.parent_path().c_str(),&startup,&process))return false;CloseHandle(process.hThread);CloseHandle(process.hProcess);return true;}catch(...){return false;}
}
// Non-secret startup metadata. Never replace a foreign/edited Run entry.
inline std::wstring agent_run_value(const wchar_t* subkey,const wchar_t* name){DWORD size=0;if(RegGetValueW(HKEY_CURRENT_USER,subkey,name,RRF_RT_REG_SZ,nullptr,nullptr,&size)!=ERROR_SUCCESS || size>131072)return {};std::vector<wchar_t> text(size/sizeof(wchar_t)+1);if(RegGetValueW(HKEY_CURRENT_USER,subkey,name,RRF_RT_REG_SZ,nullptr,text.data(),&size)!=ERROR_SUCCESS)return {};return text.data();}
inline bool configure_agent_startup(bool enabled,const std::filesystem::path& launcher,const wchar_t* run_key=L"Software\\Microsoft\\Windows\\CurrentVersion\\Run",const wchar_t* owner_key=L"Software\\Saveborne\\BackgroundStartup")noexcept{
    try{const auto existing=agent_run_value(run_key,L"SaveborneSync"),owned=agent_run_value(owner_key,L"Command");DWORD bytes=0;const bool present=RegGetValueW(HKEY_CURRENT_USER,run_key,L"SaveborneSync",RRF_RT_ANY,nullptr,nullptr,&bytes)==ERROR_SUCCESS;if(present && (existing.empty() || owned.empty() || existing!=owned))return false;
        HKEY run=nullptr;if(RegCreateKeyExW(HKEY_CURRENT_USER,run_key,0,nullptr,0,KEY_SET_VALUE,nullptr,&run,nullptr)!=ERROR_SUCCESS)return false;LONG result=ERROR_SUCCESS;
        if(enabled){CurrentRuntime runtime{launcher.parent_path()/L"Saveborne.exe",launcher};if(!valid_runtime(runtime)){RegCloseKey(run);return false;}const auto command=L"\""+runtime.application.wstring()+L"\" --start-in-tray";HKEY receipt=nullptr;if(RegCreateKeyExW(HKEY_CURRENT_USER,owner_key,0,nullptr,0,KEY_SET_VALUE,nullptr,&receipt,nullptr)!=ERROR_SUCCESS){RegCloseKey(run);return false;}result=RegSetValueExW(receipt,L"Command",0,REG_SZ,reinterpret_cast<const BYTE*>(command.c_str()),static_cast<DWORD>((command.size()+1)*sizeof(wchar_t)));RegCloseKey(receipt);if(result==ERROR_SUCCESS)result=RegSetValueExW(run,L"SaveborneSync",0,REG_SZ,reinterpret_cast<const BYTE*>(command.c_str()),static_cast<DWORD>((command.size()+1)*sizeof(wchar_t)));}
        else if(!existing.empty())result=RegDeleteValueW(run,L"SaveborneSync");RegCloseKey(run);return result==ERROR_SUCCESS || result==ERROR_FILE_NOT_FOUND;
    }catch(...){return false;}
}
inline void update_agent_startup_runtime()noexcept{const auto existing=agent_run_value(L"Software\\Microsoft\\Windows\\CurrentVersion\\Run",L"SaveborneSync");if(!existing.empty())if(const auto runtime=current_runtime())configure_agent_startup(true,runtime->launcher);}
class NativeNotifications;
std::uint32_t run_background_agent(const std::filesystem::path& profile,const std::string& scan,const std::string& client,NativeNotifications& notifications,const wchar_t* scope=L"Background.v6")noexcept;
}
