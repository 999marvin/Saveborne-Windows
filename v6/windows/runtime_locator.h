#pragma once
#include "windows_fs_safety.h"
#include <optional>
#include <shlobj.h>
#include <memory>
#include <string>
#include <vector>
namespace saveborne {
struct CurrentRuntime{std::filesystem::path application,launcher;};
inline constexpr wchar_t runtime_registry_key[]=L"Software\\Saveborne\\Runtime";
inline bool valid_runtime(const CurrentRuntime& runtime){
    if(_wcsicmp(runtime.application.filename().c_str(),L"Saveborne.exe") || _wcsicmp(runtime.launcher.filename().c_str(),L"Saveborne.Launcher.exe") || _wcsicmp(runtime.application.parent_path().c_str(),runtime.launcher.parent_path().c_str()))return false;
    PinnedLocalDirectory directory;if(!directory.open(runtime.application.parent_path()))return false;
    for(const auto& file:{runtime.application,runtime.launcher}){HANDLE handle=INVALID_HANDLE_VALUE;if(!open_relative_file(directory.leaf_handle(),file.filename(),GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_DELETE,1,nullptr,handle))return false;CloseHandle(handle);}return true;
}
inline std::optional<CurrentRuntime> registered_runtime(const wchar_t* key)noexcept{
    try{DWORD type=0,size=0;if(RegGetValueW(HKEY_CURRENT_USER,key,L"Current",RRF_RT_REG_MULTI_SZ,&type,nullptr,&size)!=ERROR_SUCCESS || size<4*sizeof(wchar_t) || size>131072)return std::nullopt;std::vector<wchar_t> text(size/sizeof(wchar_t)+2,L'\0');if(RegGetValueW(HKEY_CURRENT_USER,key,L"Current",RRF_RT_REG_MULTI_SZ,&type,text.data(),&size)!=ERROR_SUCCESS)return std::nullopt;
        const auto first=wcsnlen_s(text.data(),text.size());if(!first || first>=text.size())return std::nullopt;const auto second=wcsnlen_s(text.data()+first+1,text.size()-first-1);if(!second || first+second+2>=text.size() || text[first+second+2]!=L'\0')return std::nullopt;CurrentRuntime runtime{std::wstring(text.data(),first),std::wstring(text.data()+first+1,second)};return valid_runtime(runtime)?std::optional(runtime):std::nullopt;
    }catch(...){return std::nullopt;}
}
// One atomic HKCU value contains public program locations only. It never contains
// game arguments, profile keys, save locations or provider credentials.
inline bool register_current_runtime(const std::filesystem::path& application,const wchar_t* key=runtime_registry_key)noexcept{
    try{CurrentRuntime runtime{application,application.parent_path()/L"Saveborne.Launcher.exe"};if(!valid_runtime(runtime))return false;const auto existing=registered_runtime(key);if(existing && std::filesystem::last_write_time(existing->application)>std::filesystem::last_write_time(application))return true;
        std::wstring text=runtime.application.wstring();text+=L'\0';text+=runtime.launcher.wstring();text+=L'\0';text+=L'\0';HKEY registry=nullptr;if(RegCreateKeyExW(HKEY_CURRENT_USER,key,0,nullptr,0,KEY_SET_VALUE,nullptr,&registry,nullptr)!=ERROR_SUCCESS)return false;const auto result=RegSetValueExW(registry,L"Current",0,REG_MULTI_SZ,reinterpret_cast<const BYTE*>(text.data()),static_cast<DWORD>(text.size()*sizeof(wchar_t)));RegCloseKey(registry);return result==ERROR_SUCCESS;
    }catch(...){return false;}
}
// An installer repair can leave Current pointing to a removed preview.
// Only accept the MSI's fixed per-user folder, never an arbitrary InstallPath.
inline std::optional<CurrentRuntime> installed_runtime(const wchar_t* installer_key,const std::filesystem::path& local){
    wchar_t path[32768]{};
    DWORD bytes=sizeof(path);
    if(!local.is_absolute() || RegGetValueW(HKEY_CURRENT_USER,installer_key,L"InstallPath",RRF_RT_REG_SZ,nullptr,path,&bytes)!=ERROR_SUCCESS ||
       bytes%sizeof(wchar_t) || bytes!=(wcslen(path)+1)*sizeof(wchar_t))return std::nullopt;
    const auto folder=local/L"Programs"/L"Saveborne";
    auto registered=std::filesystem::path(path);
    if(!registered.has_filename())registered=registered.parent_path();
    if(_wcsicmp(registered.c_str(),folder.c_str()))return std::nullopt;
    CurrentRuntime runtime{folder/L"Saveborne.exe",folder/L"Saveborne.Launcher.exe"};
    return valid_runtime(runtime)?std::optional(runtime):std::nullopt;
}
inline std::optional<CurrentRuntime> launch_runtime(const wchar_t* key,auto fallback)noexcept{
    if(auto runtime=registered_runtime(key))return runtime;
    try{return fallback();}catch(...){return std::nullopt;}
}
inline std::optional<CurrentRuntime> user_installation(){
    PWSTR local=nullptr;
    const auto result=SHGetKnownFolderPath(FOLDERID_LocalAppData,KF_FLAG_DONT_VERIFY,nullptr,&local);
    std::unique_ptr<wchar_t,decltype(&CoTaskMemFree)> guard(local,CoTaskMemFree);
    if(FAILED(result) || !local)return std::nullopt;
    return installed_runtime(L"Software\\Saveborne\\Installer",local);
}
// Keep game launches, agent handoff and review activation on the same pair.
// Isolated profiles must never fall back to the real user's installation.
inline std::optional<CurrentRuntime> current_runtime(const wchar_t* key=runtime_registry_key)noexcept{
    if(!key)return std::nullopt;
    return wcscmp(key,runtime_registry_key)==0?launch_runtime(key,user_installation):registered_runtime(key);
}
inline std::optional<int> forward_current_launcher(std::wstring_view id,const wchar_t* key=runtime_registry_key,bool local_only=false)noexcept{
    try{if(id.size()!=32 || id.find_first_not_of(L"0123456789abcdefABCDEF")!=std::wstring_view::npos)return std::nullopt;const auto runtime=current_runtime(key);if(!runtime)return std::nullopt;wchar_t module[32768]{};const auto length=GetModuleFileNameW(nullptr,module,32768);if(!length || length>=32768 || _wcsicmp(module,runtime->launcher.c_str())==0)return std::nullopt;
        auto command=L"\""+runtime->launcher.wstring()+L"\" --launch-id "+std::wstring(id)+(local_only?L" --local-only":L"");STARTUPINFOW startup{};startup.cb=sizeof(startup);PROCESS_INFORMATION process{};if(!CreateProcessW(runtime->launcher.c_str(),command.data(),nullptr,nullptr,FALSE,0,nullptr,runtime->launcher.parent_path().c_str(),&startup,&process))return static_cast<int>(GetLastError());CloseHandle(process.hThread);const auto waited=WaitForSingleObject(process.hProcess,INFINITE);DWORD code=ERROR_GEN_FAILURE;if(waited==WAIT_OBJECT_0)GetExitCodeProcess(process.hProcess,&code);CloseHandle(process.hProcess);return static_cast<int>(code);
    }catch(...){return ERROR_GEN_FAILURE;}
}
}
