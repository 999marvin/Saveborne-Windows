#pragma once
#include <windows.h>
#include <commctrl.h>
#include <algorithm>
#include <cstdint>
#include <string>

namespace saveborne {
// Shared by storage cards: binary units, tenths rather than whole-MiB ceilings.
inline std::wstring storage_size(std::uint64_t bytes) {
    constexpr std::uint64_t units[]{1,1024,1048576,1073741824,1099511627776};
    constexpr const wchar_t* names[]{L" B",L" KiB",L" MiB",L" GiB",L" TiB"};
    unsigned unit=0;
    while(unit<4 && bytes>=units[unit+1])++unit;
    if(!unit)return std::to_wstring(bytes)+names[unit];
    const auto whole=bytes/units[unit];
    const auto tenth=(bytes%units[unit])*10/units[unit];
    return std::to_wstring(whole)+L"."+std::to_wstring(tenth)+names[unit];
}
inline LRESULT CALLBACK layout_window_proc(HWND window,UINT message,WPARAM wparam,LPARAM lparam,UINT_PTR id,DWORD_PTR) {
    if(message==WM_GETMINMAXINFO){
        const auto result=DefSubclassProc(window,message,wparam,lparam);
        const auto dpi=GetDpiForWindow(window);
        RECT minimum{0,0,MulDiv(640,dpi?dpi:96,96),MulDiv(480,dpi?dpi:96,96)};
        AdjustWindowRectExForDpi(&minimum,static_cast<DWORD>(GetWindowLongPtrW(window,GWL_STYLE)),FALSE,static_cast<DWORD>(GetWindowLongPtrW(window,GWL_EXSTYLE)),dpi?dpi:96);
        auto& info=*reinterpret_cast<MINMAXINFO*>(lparam);
        LONG width=minimum.right-minimum.left,height=minimum.bottom-minimum.top;
        MONITORINFO monitor{sizeof(MONITORINFO)};
        if(GetMonitorInfoW(MonitorFromWindow(window,MONITOR_DEFAULTTONEAREST),&monitor)){
            width=std::min(width,monitor.rcWork.right-monitor.rcWork.left);
            height=std::min(height,monitor.rcWork.bottom-monitor.rcWork.top);
        }
        info.ptMinTrackSize={width,height};return result;
    }
    if(message==WM_NCDESTROY)RemoveWindowSubclass(window,layout_window_proc,id);
    return DefSubclassProc(window,message,wparam,lparam);
}
inline bool install_window_layout(HWND window){return SetWindowSubclass(window,layout_window_proc,1,0)!=FALSE;}
}
