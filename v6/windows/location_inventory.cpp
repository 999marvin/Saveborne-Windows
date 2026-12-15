#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include "location_inventory.h"

#include <algorithm>
#include <array>
#include <cwctype>
#include <set>
#include <string_view>
#include <system_error>

namespace {
struct RegistryKey {
    HKEY value{};
    ~RegistryKey() { if (value) RegCloseKey(value); }
};

std::wstring registry_string(HKEY key, const wchar_t* name) {
    std::wstring value(32768, L'\0');
    DWORD bytes = static_cast<DWORD>(value.size() * sizeof(wchar_t));
    if (RegGetValueW(key, nullptr, name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            nullptr, value.data(), &bytes) != ERROR_SUCCESS) {
        return {};
    }
    value.resize(wcsnlen_s(value.data(), value.size()));
    return value;
}

bool supported_application(std::wstring name) {
    std::transform(name.begin(), name.end(), name.begin(), [](wchar_t value) {
        return static_cast<wchar_t>(std::towlower(value));
    });
    for (const auto token : std::array<std::wstring_view, 24>{
            L"cemu", L"dolphin", L"primehack", L"melonds", L"mgba", L"duckstation",
            L"pcsx2", L"ppsspp", L"retroarch", L"rpcs3", L"azahar", L"citra",
            L"ryujinx", L"yuzu", L"suyu", L"lichii", L"vita3k", L"xemu", L"xenia",
            L"mame", L"rmg", L"scummvm", L"wheelwizard", L"quiver"}) {
        if (name.find(token) != std::wstring::npos) return true;
    }
    return false;
}

std::wstring preferred_volume_path(const wchar_t* volume) {
    DWORD required{};
    GetVolumePathNamesForVolumeNameW(volume, nullptr, 0, &required);
    if (required == 0 || required > 65536) return volume;
    std::vector<wchar_t> paths(required);
    if (!GetVolumePathNamesForVolumeNameW(volume, paths.data(), required, &required)) return volume;
    for (const wchar_t* path = paths.data(); *path; path += wcslen(path) + 1) {
        if (wcslen(path) == 3 && path[1] == L':') return path;
    }
    // Keep an unlettered volume address so mounted-folder reparse points need
    // not be followed during the recursive inventory.
    return volume;
}
}

namespace saveborne {
std::vector<std::wstring> steam_installation_roots() {
    std::set<std::wstring> roots;
    for(const auto hive:{HKEY_CURRENT_USER,HKEY_LOCAL_MACHINE}) {
        for(const auto view:{KEY_WOW64_64KEY,KEY_WOW64_32KEY}) {
            RegistryKey key;
            if(RegOpenKeyExW(hive,L"Software\\Valve\\Steam",0,KEY_READ|view,&key.value)!=ERROR_SUCCESS) continue;
            for(const auto* name:{L"SteamPath",L"InstallPath"}) {const auto path=registry_string(key.value,name);if(!path.empty()) roots.insert(path);}
        }
    }
    return {roots.begin(),roots.end()};
}
std::vector<std::wstring> installed_application_roots() {
    std::set<std::wstring> roots;
    for (const auto hive : {HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE}) {
        for (const auto view : {KEY_WOW64_64KEY, KEY_WOW64_32KEY}) {
            RegistryKey parent;
            if (RegOpenKeyExW(hive, L"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                    0, KEY_READ | view, &parent.value) != ERROR_SUCCESS) continue;
            for (DWORD index = 0; index < 8192; ++index) {
                wchar_t child[512]{};
                DWORD length = static_cast<DWORD>(std::size(child));
                const auto status = RegEnumKeyExW(parent.value, index, child, &length,
                    nullptr, nullptr, nullptr, nullptr);
                if (status == ERROR_NO_MORE_ITEMS) break;
                if (status != ERROR_SUCCESS) continue;
                RegistryKey item;
                if (RegOpenKeyExW(parent.value, child, 0, KEY_READ, &item.value) != ERROR_SUCCESS) continue;
                if (!supported_application(registry_string(item.value, L"DisplayName"))) continue;
                auto path = registry_string(item.value, L"InstallLocation");
                if (!path.empty()) roots.insert(std::move(path));
            }
        }
    }
    return {roots.begin(), roots.end()};
}

std::vector<std::wstring> local_volume_roots() {
    std::set<std::wstring> roots;
    wchar_t volume[MAX_PATH]{};
    const auto enumeration = FindFirstVolumeW(volume, static_cast<DWORD>(std::size(volume)));
    if (enumeration == INVALID_HANDLE_VALUE) {
        throw std::system_error(static_cast<int>(GetLastError()), std::system_category(), "Volume enumeration failed");
    }
    struct VolumeEnumeration {
        HANDLE value;
        ~VolumeEnumeration() { FindVolumeClose(value); }
    } scope{enumeration};
    do {
        const auto type = GetDriveTypeW(volume);
        if (type == DRIVE_FIXED || type == DRIVE_REMOVABLE) {
            roots.insert(preferred_volume_path(volume));
        }
    } while (FindNextVolumeW(enumeration, volume, static_cast<DWORD>(std::size(volume))));
    const auto status = GetLastError();
    if (status != ERROR_NO_MORE_FILES) {
        throw std::system_error(static_cast<int>(status), std::system_category(), "Volume enumeration incomplete");
    }
    return {roots.begin(), roots.end()};
}
std::vector<std::wstring> quiver_data_roots() {
    std::vector<std::wstring> roots;
    for(const auto name:{L"QUIVER_DATA",L"QUIVER_V3_DATA"}) {
        std::wstring path(32768,L'\0');const auto length=GetEnvironmentVariableW(name,path.data(),static_cast<DWORD>(path.size()));
        if(length==0 || length>=path.size()) continue;path.resize(length);
        if(std::none_of(roots.begin(),roots.end(),[&](const auto& other){return CompareStringOrdinal(other.c_str(),-1,path.c_str(),-1,TRUE)==CSTR_EQUAL;})) roots.push_back(std::move(path));
    }
    return roots;
}
}
