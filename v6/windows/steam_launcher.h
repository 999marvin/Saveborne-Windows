#pragma once
#include "profile_key.h"
#include <objbase.h>
#include <bcrypt.h>
#include <algorithm>
#include <cstddef>
#include <cstring>
#include <span>
#include <string_view>
namespace saveborne {
inline bool steam_launch_id(std::wstring_view id)noexcept{return id.size()==32 && id.find_first_not_of(L"0123456789abcdef")==std::wstring_view::npos;}
// A tiny, SDK-independent forwarder lives outside versioned Preview folders.
// Never replace an existing program or delete a failed staging file.
enum class SteamLauncherInstall {ready,unavailable,different,unsafe};
inline bool read_steam_launcher_image(HANDLE file,std::vector<std::uint8_t>& bytes){
    LARGE_INTEGER size{},zero{};if(!ordinary_file(file) || !GetFileSizeEx(file,&size) || size.QuadPart<1 || size.QuadPart>16*1024*1024 || !SetFilePointerEx(file,zero,nullptr,FILE_BEGIN))return false;
    bytes.resize(static_cast<std::size_t>(size.QuadPart));DWORD count=0;return ReadFile(file,bytes.data(),static_cast<DWORD>(bytes.size()),&count,nullptr) && count==bytes.size();
}
inline SteamLauncherInstall prepare_steam_launcher(const std::filesystem::path& source,const std::filesystem::path& destination)noexcept{
    struct Handle{HANDLE value=INVALID_HANDLE_VALUE;~Handle(){if(value!=INVALID_HANDLE_VALUE)CloseHandle(value);}} input,existing,staged;
    try{
        if(destination.filename()!=L"Saveborne.Steam.exe" || source.filename()!=L"Saveborne.Steam.exe")return SteamLauncherInstall::unsafe;
        PinnedLocalDirectory source_directory;if(!source_directory.open(source.parent_path()) || !open_relative_file(source_directory.leaf_handle(),source.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,input.value))return SteamLauncherInstall::unavailable;
        std::vector<std::uint8_t> expected;if(!read_steam_launcher_image(input.value,expected))return SteamLauncherInstall::unsafe;
        if(ensure_private_profile_directory(destination.parent_path())!=KeyStatus::ok)return SteamLauncherInstall::unsafe;
        PinnedLocalDirectory directory;if(!directory.open(destination.parent_path(),true))return SteamLauncherInstall::unsafe;
        if(open_relative_file(directory.leaf_handle(),destination.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,existing.value)){
            std::vector<std::uint8_t> current;if(!read_steam_launcher_image(existing.value,current))return SteamLauncherInstall::unsafe;return current==expected?SteamLauncherInstall::ready:SteamLauncherInstall::different;
        }
        if(GetLastError()!=ERROR_FILE_NOT_FOUND)return SteamLauncherInstall::unavailable;
        GUID nonce{};if(FAILED(CoCreateGuid(&nonce)))return SteamLauncherInstall::unavailable;wchar_t text[40]{};if(!StringFromGUID2(nonce,text,40))return SteamLauncherInstall::unavailable;
        const auto temporary=L"steam-"+std::wstring(text)+L".pending";if(create_private_staging_file(directory.leaf_handle(),temporary,staged.value)!=KeyStatus::ok)return SteamLauncherInstall::unavailable;
        DWORD written=0;if(!WriteFile(staged.value,expected.data(),static_cast<DWORD>(expected.size()),&written,nullptr) || written!=expected.size() || !FlushFileBuffers(staged.value))return SteamLauncherInstall::unavailable;
        std::vector<std::uint8_t> verified;if(!read_steam_launcher_image(staged.value,verified) || verified!=expected)return SteamLauncherInstall::unavailable;
        return rename_relative_no_replace(staged.value,directory.leaf_handle(),destination.filename())?SteamLauncherInstall::ready:SteamLauncherInstall::unavailable;
    }catch(...){return SteamLauncherInstall::unavailable;}
}
struct PreparedSteamLauncher {SteamLauncherInstall status=SteamLauncherInstall::unavailable;std::filesystem::path path;};
// Keep every verified image at a permanent content-addressed path. Older Steam
// entries keep their old forwarder; an unrelated legacy file is never executed,
// trusted by its name/version, replaced or deleted. Both forward to HKCU runtime.
inline PreparedSteamLauncher resolve_steam_launcher(const std::filesystem::path& source,const std::filesystem::path& legacy_destination)noexcept{
    struct Handle{HANDLE value=INVALID_HANDLE_VALUE;~Handle(){if(value!=INVALID_HANDLE_VALUE)CloseHandle(value);}} input;
    try{
        if(source.filename()!=L"Saveborne.Steam.exe" || legacy_destination.filename()!=L"Saveborne.Steam.exe")return {SteamLauncherInstall::unsafe,{}};
        PinnedLocalDirectory source_directory;if(!source_directory.open(source.parent_path()) || !open_relative_file(source_directory.leaf_handle(),source.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,input.value))return {};
        // Hold the original image against write/delete throughout hashing and
        // the existing staged-copy/read-back/no-replace publication primitive.
        std::vector<std::uint8_t> bytes;if(!read_steam_launcher_image(input.value,bytes))return {SteamLauncherInstall::unsafe,{}};
        std::array<BYTE,32> hash{};if(BCryptHash(BCRYPT_SHA256_ALG_HANDLE,nullptr,0,bytes.data(),static_cast<ULONG>(bytes.size()),hash.data(),static_cast<ULONG>(hash.size()))<0)return {};
        std::wstring digest;digest.reserve(64);for(auto byte:hash){digest+=L"0123456789abcdef"[byte>>4];digest+=L"0123456789abcdef"[byte&15];}
        const auto root=legacy_destination.parent_path(),images=root/L"images";
        if(ensure_private_profile_directory(root)!=KeyStatus::ok || ensure_private_profile_directory(images)!=KeyStatus::ok)return {SteamLauncherInstall::unsafe,{}};
        const auto destination=images/digest/L"Saveborne.Steam.exe";
        const auto status=prepare_steam_launcher(source,destination);
        return {status,status==SteamLauncherInstall::ready?destination:std::filesystem::path{}};
    }catch(...){return {};}
}
}
