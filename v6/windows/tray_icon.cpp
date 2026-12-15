#include "tray_icon.h"
#include "app_resources.h"
#include <shellapi.h>
#include <commctrl.h>
#include <algorithm>
#include <utility>
#include <windowsx.h>
namespace saveborne {
namespace {
constexpr UINT callback_message = WM_APP + 0x534;
constexpr UINT_PTR subclass_id = 54;
NOTIFYICONDATAW data(HWND window,GUID const& identity) {
    NOTIFYICONDATAW value{}; value.cbSize=sizeof(value);value.hWnd=window;
    value.uID=1;value.guidItem=identity;value.uFlags=NIF_GUID;return value;
}
}
bool TrayIcon::install(HWND window,std::function<void()> open,std::function<void()> sync,
    std::function<void()> quit,std::function<void()> session_ending, std::function<void()> uploads) noexcept {
    try {
        window_=window;open_=std::move(open);sync_=std::move(sync);quit_=std::move(quit);session_ending_=std::move(session_ending);uploads_=std::move(uploads);
        const auto module=GetModuleHandleW(nullptr);
        small_=static_cast<HICON>(LoadImageW(module,MAKEINTRESOURCEW(IDI_SAVEBORNE),IMAGE_ICON,GetSystemMetrics(SM_CXSMICON),GetSystemMetrics(SM_CYSMICON),LR_DEFAULTCOLOR));
        large_=static_cast<HICON>(LoadImageW(module,MAKEINTRESOURCEW(IDI_SAVEBORNE),IMAGE_ICON,GetSystemMetrics(SM_CXICON),GetSystemMetrics(SM_CYICON),LR_DEFAULTCOLOR));
        if(!small_ || !large_)return false;
        SendMessageW(window_,WM_SETICON,ICON_SMALL,reinterpret_cast<LPARAM>(small_));
        SendMessageW(window_,WM_SETICON,ICON_BIG,reinterpret_cast<LPARAM>(large_));
        taskbar_created_=RegisterWindowMessageW(L"TaskbarCreated");
        if(!SetWindowSubclass(window_,procedure,subclass_id,reinterpret_cast<DWORD_PTR>(this)))return false;
        return publish();
    }catch(...){return false;}
}
bool TrayIcon::publish() noexcept {
    if(!window_ || !small_)return false;
    auto value=data(window_,identity_);value.uFlags|=NIF_MESSAGE|NIF_ICON|NIF_TIP|NIF_SHOWTIP;
    value.uCallbackMessage=callback_message;value.hIcon=small_;wcscpy_s(value.szTip,tip_);
    installed_=Shell_NotifyIconW(NIM_ADD,&value)!=FALSE;
    if(installed_){value.uVersion=NOTIFYICON_VERSION_4;Shell_NotifyIconW(NIM_SETVERSION,&value);}
    return installed_;
}
void TrayIcon::tooltip(std::wstring_view text) noexcept {
    if(std::wstring_view(tip_)==text)return;
    const auto count=(std::min)(text.size(),std::size(tip_)-1);
    std::copy_n(text.data(),count,tip_);tip_[count]=0;
    if(installed_){auto value=data(window_,identity_);value.uFlags|=NIF_TIP;wcscpy_s(value.szTip,tip_);Shell_NotifyIconW(NIM_MODIFY,&value);}
}
void TrayIcon::remove() noexcept {
    if(installed_){auto value=data(window_,identity_);Shell_NotifyIconW(NIM_DELETE,&value);installed_=false;}
}
void TrayIcon::menu(POINT point) noexcept {
    const auto popup=CreatePopupMenu();if(!popup)return;
    AppendMenuW(popup,MF_STRING,1,L"Open Saveborne");AppendMenuW(popup,MF_STRING,2,L"Sync all games");
    if(uploads_)AppendMenuW(popup,MF_STRING,4,L"View upload queue");
    AppendMenuW(popup,MF_SEPARATOR,0,nullptr);AppendMenuW(popup,MF_STRING,3,L"Quit Saveborne");SetMenuDefaultItem(popup,1,FALSE);
    if(point.x==-1 && point.y==-1){
        NOTIFYICONIDENTIFIER icon{};icon.cbSize=sizeof(icon);icon.hWnd=window_;icon.uID=1;icon.guidItem=identity_;
        RECT area{};if(SUCCEEDED(Shell_NotifyIconGetRect(&icon,&area)))point={area.left,area.bottom};else GetCursorPos(&point);
    }
    SetForegroundWindow(window_);
    const auto selected=TrackPopupMenu(popup,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON,point.x,point.y,0,window_,nullptr);
    DestroyMenu(popup);PostMessageW(window_,WM_NULL,0,0);
    try{if(selected==1 && open_)open_();else if(selected==2 && sync_)sync_();else if(selected==3 && quit_)quit_();else if(selected==4 && uploads_)uploads_();}catch(...){}
}
LRESULT CALLBACK TrayIcon::procedure(HWND window,UINT message,WPARAM wparam,LPARAM lparam,UINT_PTR id,DWORD_PTR context) {
    auto& self=*reinterpret_cast<TrayIcon*>(context);
    try {
        if(message==self.taskbar_created_ && self.taskbar_created_){self.installed_=false;if(!self.publish() && self.open_)self.open_();return 0;}
        if(message==callback_message){const auto event=LOWORD(lparam);if(event==WM_CONTEXTMENU || event==WM_RBUTTONUP)self.menu({GET_X_LPARAM(wparam),GET_Y_LPARAM(wparam)});else if((event==NIN_SELECT || event==NIN_KEYSELECT || event==WM_LBUTTONUP) && self.open_)self.open_();return 0;}
        if(message==WM_QUERYENDSESSION && self.session_ending_)self.session_ending_();
        if(message==WM_NCDESTROY){self.remove();RemoveWindowSubclass(window,procedure,id);self.window_=nullptr;}
    }catch(...){}
    return DefSubclassProc(window,message,wparam,lparam);
}
TrayIcon::~TrayIcon(){remove();if(window_ && IsWindow(window_))RemoveWindowSubclass(window_,procedure,subclass_id);if(small_)DestroyIcon(small_);if(large_)DestroyIcon(large_);}
}
