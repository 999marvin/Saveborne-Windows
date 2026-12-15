#pragma once
#include "windows_fs_safety.h"
#include <cstdint>
namespace saveborne {
enum class LaunchHostState{idle,busy,unavailable};
// Inspect the existing kernel lease; never create/truncate/delete a lock file.
inline LaunchHostState launch_host_state(const std::filesystem::path& profile,const wchar_t* leaf=L"launch-host.lock") noexcept{
    PinnedLocalDirectory pin;if(!pin.open(profile))return LaunchHostState::unavailable;
    HANDLE file=INVALID_HANDLE_VALUE;
    if(!open_relative_file(pin.leaf_handle(),leaf,GENERIC_READ,0,1,nullptr,file)){const auto error=GetLastError();if(error==ERROR_FILE_NOT_FOUND)return LaunchHostState::idle;if(error==ERROR_SHARING_VIOLATION || error==ERROR_LOCK_VIOLATION)return LaunchHostState::busy;return LaunchHostState::unavailable;}
    const auto state=ordinary_file(file)?LaunchHostState::idle:LaunchHostState::unavailable;CloseHandle(file);return state;
}

// A foreground launch may wait for a transfer, but never for another game.
// Hold the transfer marker until the host is released, including on errors.
class CloudTransferLease final {
    PinnedLocalDirectory directory_;
    HANDLE marker_=INVALID_HANDLE_VALUE,host_=INVALID_HANDLE_VALUE;
    std::uint32_t take(const wchar_t* name,HANDLE& file) noexcept {
        if(open_relative_file(directory_.leaf_handle(),name,GENERIC_READ|GENERIC_WRITE,0,3,nullptr,file))return 0;
        const auto error=GetLastError();
        return error==ERROR_SHARING_VIOLATION || error==ERROR_LOCK_VIOLATION?6u:22u;
    }
public:
    ~CloudTransferLease(){
        if(host_!=INVALID_HANDLE_VALUE)CloseHandle(host_);
        if(marker_!=INVALID_HANDLE_VALUE)CloseHandle(marker_);
    }
    std::uint32_t acquire(const std::filesystem::path& profile) noexcept {
        const auto request=[&]{
            const auto state=launch_host_state(profile,L"launch-request.lock");
            return state==LaunchHostState::idle?0u:state==LaunchHostState::busy?6u:22u;
        };
        if(const auto code=request())return code;
        if(!directory_.open(profile))return 22;
        if(const auto code=take(L"launch-background.lock",marker_))return code;
        if(const auto code=take(L"launch-host.lock",host_))return code;
        return request();
    }
};
}
