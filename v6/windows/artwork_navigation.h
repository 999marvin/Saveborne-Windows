#pragma once
#include <windows.h>
#include <wincrypt.h>
#include <string>
#include <string_view>
#include <stdexcept>
#include <algorithm>

namespace saveborne {
struct ArtworkPlacement { double width, height, left, top; };
inline ArtworkPlacement artwork_placement(double w,double h,double viewport_w,double viewport_h,double x,double y) noexcept {
    if(w<=0 || h<=0 || viewport_w<=0 || viewport_h<=0)return {};
    const auto scale=(std::max)(viewport_w/w,viewport_h/h);
    return {w*scale,h*scale,(viewport_w-w*scale)*std::clamp(x,0.0,1.0),(viewport_h-h*scale)*std::clamp(y,0.0,1.0)};
}
enum class ArtworkUpdate { keep, replace, reset };
inline ArtworkUpdate artwork_update(std::wstring_view status,std::wstring_view path){
    if(status==L"reset")return ArtworkUpdate::reset;
    if(status==L"cached" && !path.empty())return ArtworkUpdate::replace;
    return ArtworkUpdate::keep;
}
// NavigateToString reports an encoded data URI before committing about:blank.
// Permit only the exact pending host-generated document, never arbitrary data URLs.
class ArtworkNavigation {
    std::wstring pending_;
public:
    void prepare(std::string const& html) {
        pending_.clear();
        if(html.empty() || html.size()>1024*1024)throw std::runtime_error("Invalid artwork document size");
        DWORD length{};
        const auto flags=CRYPT_STRING_BASE64|CRYPT_STRING_NOCRLF;
        if(!CryptBinaryToStringW(reinterpret_cast<BYTE const*>(html.data()),static_cast<DWORD>(html.size()),flags,nullptr,&length))throw std::runtime_error("Artwork encoding failed");
        std::wstring encoded(length,L'\0');
        if(!CryptBinaryToStringW(reinterpret_cast<BYTE const*>(html.data()),static_cast<DWORD>(html.size()),flags,encoded.data(),&length))throw std::runtime_error("Artwork encoding failed");
        encoded.resize(length);pending_=std::move(encoded);
    }
    void clear(){pending_.clear();}
    bool accept(std::wstring_view uri,bool redirected,bool user_initiated) {
        bool matches=false;
        if(!pending_.empty() && !redirected && !user_initiated){
            if(uri==L"about:blank")matches=true;
            for(const auto prefix:{std::wstring_view(L"data:text/html;base64,"),std::wstring_view(L"data:text/html;charset=utf-8;base64,")})
                if(uri.starts_with(prefix) && uri.substr(prefix.size())==pending_)matches=true;
        }
        // A rejected earlier navigation must not consume a newer pending page.
        if(matches)clear();
        return matches;
    }
};
}
