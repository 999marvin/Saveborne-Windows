#pragma once
#include <windows.h>
#include <functional>
#include <string_view>
#include <string>
namespace saveborne {
inline constexpr GUID tray_identity{0x885ec618,0xf655,0x4c0a,{0x97,0x70,0xaf,0xb8,0x2a,0x14,0xc0,0x6d}};
// Keep the status ahead of the title so truncation never hides transfer state.
// A completed byte counter is not confirmation that the upload was verified.
inline std::wstring tray_activity_tip(std::wstring_view transfer, std::wstring_view title,
    std::wstring_view batch, std::wstring_view queue, std::wstring_view last) {
    std::wstring text=L"Saveborne";
    const auto append=[&](std::wstring_view part){
        if(part.empty())return;
        text+=L"\n";
        for(auto c:part){
            if(text.size()>=128)break;
            text+=c<32?L' ':c;
        }
    };
    if(!transfer.empty()){append(transfer);append(title);}
    else if(!batch.empty())append(batch);
    else if(!queue.empty())append(queue);
    else if(!last.empty())append(last);
    else append(L"Running in the background");
    if(text.size()>127){
        text.resize(126);
        if(text.back()>=0xd800 && text.back()<=0xdbff)text.pop_back();
        text+=L'\u2026';
    }
    return text;
}
class TrayIcon {
public:
    bool install(HWND window, std::function<void()> open, std::function<void()> sync,
        std::function<void()> quit, std::function<void()> session_ending, std::function<void()> uploads={}) noexcept;
    bool available() const noexcept { return installed_; }
    void tooltip(std::wstring_view text) noexcept;
    ~TrayIcon();
    explicit TrayIcon(GUID identity=tray_identity) noexcept:identity_(identity){}
    TrayIcon(TrayIcon const&) = delete;
    TrayIcon& operator=(TrayIcon const&) = delete;
private:
    GUID identity_;
    bool publish() noexcept;
    void remove() noexcept;
    void menu(POINT anchor) noexcept;
    static LRESULT CALLBACK procedure(HWND, UINT, WPARAM, LPARAM, UINT_PTR, DWORD_PTR);
    HWND window_ = nullptr;
    HICON small_ = nullptr, large_ = nullptr;
    bool installed_ = false;
    UINT taskbar_created_ = 0;
    std::function<void()> open_, sync_, quit_, session_ending_, uploads_;
    wchar_t tip_[128] = L"Saveborne — running in the background";
};
}
