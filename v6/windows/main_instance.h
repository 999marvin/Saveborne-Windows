#pragma once
#include <Windows.h>
#include <commctrl.h>
#include <filesystem>
#include <functional>
#include <charconv>
#include <optional>
#include <cstdint>
#include <string_view>
#include <string>
#include <stdexcept>
#include <vector>
namespace saveborne {
inline UINT activation_message(){return RegisterWindowMessageW(L"Saveborne.Activate.v6");}
inline UINT activity_message(){return RegisterWindowMessageW(L"Saveborne.ActivityChanged.v6");}
// Navigation only. A window message can select an existing game, never
// authorize a transfer, local launch or restore. Only the opaque ID is sent.
inline UINT review_message(){return RegisterWindowMessageW(L"Saveborne.FocusCloudReview.v1");}
struct ReviewId{std::uint64_t high{},low{};};
inline std::optional<ReviewId> parse_review_id(std::string_view text){
    if(text.size()!=32)return {};
    ReviewId id;
    const auto middle=text.data()+16,end=middle+16;
    const auto a=std::from_chars(text.data(),middle,id.high,16);
    const auto b=std::from_chars(middle,end,id.low,16);
    if(a.ec!=std::errc{} || a.ptr!=middle || b.ec!=std::errc{} || b.ptr!=end)return {};
    return id;
}
inline std::string review_binding(ReviewId id){
    std::string text(32,'0');
    for(unsigned i=0;i<16;++i){
        text[15-i]="0123456789abcdef"[id.high&15];id.high>>=4;
        text[31-i]="0123456789abcdef"[id.low&15];id.low>>=4;
    }
    return text;
}
inline UINT transfer_message(){return RegisterWindowMessageW(L"Saveborne.TransferChanged.v1");}
inline constexpr wchar_t main_window_property[]=L"Saveborne.MainWindow.v6";
inline bool same_user_process(DWORD pid){
    const auto sid=[](HANDLE process){std::vector<unsigned char> data;HANDLE token=nullptr;if(OpenProcessToken(process,TOKEN_QUERY,&token)){DWORD size=0;GetTokenInformation(token,TokenUser,nullptr,0,&size);if(size && size<=32768){data.resize(size);if(!GetTokenInformation(token,TokenUser,data.data(),size,&size))data.clear();}CloseHandle(token);}return data;};
    HANDLE process=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);if(!process)return false;const auto other=sid(process);CloseHandle(process);const auto self=sid(GetCurrentProcess());return !other.empty() && !self.empty() && EqualSid(reinterpret_cast<const TOKEN_USER*>(other.data())->User.Sid,reinterpret_cast<const TOKEN_USER*>(self.data())->User.Sid);
}
inline HWND existing_main_window(bool legacy=true){
    struct Search{HWND found=nullptr;bool legacy;};Search search{nullptr,legacy};
    EnumWindows([](HWND window,LPARAM context)->BOOL{auto& search=*reinterpret_cast<Search*>(context);DWORD pid=0;GetWindowThreadProcessId(window,&pid);if(pid==GetCurrentProcessId())return TRUE;
        bool matches=GetPropW(window,main_window_property)!=nullptr;
        if(!matches && search.legacy && IsWindowVisible(window)){wchar_t title[128]{};GetWindowTextW(window,title,128);if(std::wstring_view(title).starts_with(L"Saveborne ·")){HANDLE process=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);if(process){wchar_t path[32768]{};DWORD size=32768;if(QueryFullProcessImageNameW(process,0,path,&size))matches=_wcsicmp(std::filesystem::path(std::wstring(path,size)).filename().c_str(),L"Saveborne.exe")==0;CloseHandle(process);}}}
        if(matches && same_user_process(pid)){search.found=window;return FALSE;}return TRUE;},reinterpret_cast<LPARAM>(&search));return search.found;
}
inline bool activate_existing_main(bool foreground=true){
    const auto window=existing_main_window();if(!window)return false;
    PostMessageW(window,activation_message(),0,0);if(foreground){ShowWindowAsync(window,IsIconic(window)?SW_RESTORE:SW_SHOW);SetForegroundWindow(window);}return true;
}
inline bool focus_cloud_review(ReviewId id){
    static_assert(sizeof(WPARAM)==8 && sizeof(LPARAM)==8);
    const auto window=existing_main_window(false);
    const auto message=review_message();
    return window && message && PostMessageW(window,message,static_cast<WPARAM>(id.high),static_cast<LPARAM>(id.low));
}
inline void announce_activity(){if(const auto window=existing_main_window())PostMessageW(window,activity_message(),0,0);}
inline void announce_transfer(){if(const auto window=existing_main_window(false))PostMessageW(window,transfer_message(),0,0);}
// One UI per logon session. No background polling, private commands or payloads.
class MainInstance {
public:
    bool acquire(const std::wstring& key=L"Local\\Saveborne.MainUI.v6",bool legacy=true,bool activate=true){
        if(legacy && (activate?activate_existing_main():existing_main_window()!=nullptr))return false;
        mutex_=CreateMutexW(nullptr,FALSE,(key+L".mutex").c_str());ready_=CreateEventW(nullptr,TRUE,FALSE,(key+L".ready").c_str());if(!mutex_ || !ready_)throw std::runtime_error("UI instance unavailable");
        const auto result=WaitForSingleObject(mutex_,0);if(result==WAIT_OBJECT_0 || result==WAIT_ABANDONED){owner_=true;ResetEvent(ready_);return true;}
        HANDLE events[]{mutex_,ready_};const auto wait=WaitForMultipleObjects(2,events,FALSE,10000);
        if(wait==WAIT_OBJECT_0 || wait==WAIT_ABANDONED_0){owner_=true;ResetEvent(ready_);return true;}
        if(wait==WAIT_OBJECT_0+1){if(legacy && activate)activate_existing_main();return false;}
        throw std::runtime_error("Existing Saveborne window is not ready");
    }
    void bind(HWND window,std::function<void()> activated,std::function<void()> activity,std::function<void()> transfer={},std::function<void(ReviewId)> review={}){
        review_=std::move(review);
        window_=window;activated_=std::move(activated);activity_=std::move(activity);transfer_=std::move(transfer);
        if(!SetPropW(window,main_window_property,reinterpret_cast<HANDLE>(1)) || !SetWindowSubclass(window,procedure,53,reinterpret_cast<DWORD_PTR>(this)))throw std::runtime_error("UI activation unavailable");SetEvent(ready_);
    }
    ~MainInstance(){if(window_ && IsWindow(window_)){RemoveWindowSubclass(window_,procedure,53);RemovePropW(window_,main_window_property);}if(owner_)ReleaseMutex(mutex_);if(mutex_)CloseHandle(mutex_);if(ready_)CloseHandle(ready_);}
private:
    static LRESULT CALLBACK procedure(HWND window,UINT message,WPARAM wparam,LPARAM lparam,UINT_PTR id,DWORD_PTR context){auto& self=*reinterpret_cast<MainInstance*>(context);try{if(message && message==review_message()){if(self.review_)self.review_({static_cast<std::uint64_t>(wparam),static_cast<std::uint64_t>(lparam)});return 0;}if(message==activation_message()){if(self.activated_)self.activated_();return 0;}if(message==activity_message()){if(self.activity_)self.activity_();return 0;}if(message==transfer_message()){if(self.transfer_)self.transfer_();return 0;}}catch(...){}if(message==WM_NCDESTROY){RemovePropW(window,main_window_property);RemoveWindowSubclass(window,procedure,id);self.window_=nullptr;}return DefSubclassProc(window,message,wparam,lparam);}
    HANDLE mutex_=nullptr,ready_=nullptr;HWND window_=nullptr;bool owner_=false;std::function<void()> activated_,activity_,transfer_;std::function<void(ReviewId)> review_;
};
inline MainInstance* primary_ui_instance=nullptr;
}
