#pragma once
#include <algorithm>
#include <cwctype>
#include <cwchar>
#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>
namespace saveborne {
inline bool steam_client_name(std::wstring name){std::transform(name.begin(),name.end(),name.begin(),[](wchar_t c){return static_cast<wchar_t>(towlower(c));});return name==L"steam.exe" || name==L"steamwebhelper.exe" || name==L"gameoverlayui.exe" || name==L"steamerrorreporter.exe" || name==L"steamerrorreporter64.exe";}
inline bool steam_client_image(std::filesystem::path const& installation,std::wstring image){
    auto root=installation.lexically_normal().wstring();std::replace(root.begin(),root.end(),L'/',L'\\');std::replace(image.begin(),image.end(),L'/',L'\\');
    if(root.empty())return false;if(root.back()!=L'\\')root+=L'\\';
    if(image.size()<=root.size() || _wcsnicmp(image.c_str(),root.c_str(),root.size())!=0)return false;
    auto relative=image.substr(root.size());std::transform(relative.begin(),relative.end(),relative.begin(),[](wchar_t c){return static_cast<wchar_t>(towlower(c));});
    if(relative.starts_with(L"steamapps\\") || relative.find(L"\\steamapps\\")!=std::wstring::npos || relative.find(L"..")!=std::wstring::npos)return false;
    const auto slash=relative.find_last_of(L'\\');const auto name=relative.substr(slash==std::wstring::npos?0:slash+1);
    return steam_client_name(name) && (slash==std::wstring::npos || (name!=L"steam.exe" && relative.starts_with(L"bin\\")));
}
// 0 closed, 130 matching live client, 135 inspection unavailable. Read-only.
struct SteamClientDiagnostic {std::uint32_t status=135,stage=0,windows_error=0,clients=0;};
SteamClientDiagnostic inspect_steam_diagnostic(std::filesystem::path const& installation) noexcept;
std::uint32_t inspect_steam_for_setup(std::filesystem::path const& installation) noexcept;
}
