#pragma once
#include "windows_fs_safety.h"
#include <memory>
#include <vector>
namespace saveborne::detail {
struct RestorePins {
    std::vector<std::unique_ptr<saveborne::PinnedLocalDirectory>> directories;
    std::vector<std::unique_ptr<saveborne::PinnedLocalDirectory>> destinations;
    std::vector<HANDLE> files;
    std::vector<HANDLE> mutation_parents;
    ~RestorePins(){for(const auto file:files)CloseHandle(file);for(const auto directory:mutation_parents)CloseHandle(directory);}
};
inline std::uint32_t pin_recovery_path(void* context,const wchar_t* text,std::size_t length,std::uint32_t mode) noexcept {
    try {
        if(!context || !text || length==0 || length>32767 || mode>2) return 1;
        auto& pins=*static_cast<RestorePins*>(context);const std::filesystem::path path(std::wstring(text,length));
        if(mode==2) {
            auto directory=std::make_unique<saveborne::PinnedLocalDirectory>();if(!directory->open(path))return 1;
            pins.directories.push_back(std::move(directory));return 0;
        }
        if(mode==1) {
            auto parent=std::make_unique<saveborne::PinnedLocalDirectory>();if(!parent->open(path.parent_path())) return 1;
            HANDLE file=INVALID_HANDLE_VALUE;if(!saveborne::open_relative_file(parent->leaf_handle(),path.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,file)) return 1;
            pins.files.push_back(file);pins.directories.push_back(std::move(parent));return 0;
        }
        auto existing=path;std::vector<std::filesystem::path> missing;
        while(GetFileAttributesW(native_local_path(existing).c_str())==INVALID_FILE_ATTRIBUTES) {
            const auto error=GetLastError();if(error!=ERROR_FILE_NOT_FOUND && error!=ERROR_PATH_NOT_FOUND) return 1;
            if(existing==existing.root_path() || !saveborne::local_file_component_valid(existing.filename())) return 1;
            missing.push_back(existing.filename());existing=existing.parent_path();
        }
        auto root=std::make_unique<saveborne::PinnedLocalDirectory>();if(!root->open(existing)) return 1;pins.destinations.push_back(std::move(root));
        for(auto item=missing.rbegin();item!=missing.rend();++item) {
            existing/=*item;if(!CreateDirectoryW(native_local_path(existing).c_str(),nullptr) && GetLastError()!=ERROR_ALREADY_EXISTS) return 1;
            auto pin=std::make_unique<saveborne::PinnedLocalDirectory>();if(!pin->open(existing))return 1;pins.destinations.push_back(std::move(pin));
        }
        return 0;
    }catch(...){return 1;}
}
inline std::uint32_t rename_recovery_path(void* context,const wchar_t* from,std::size_t from_length,const wchar_t* to,std::size_t to_length) noexcept {
    try {
        if(!context || !from || !to || from_length==0 || to_length==0 || from_length>32767 || to_length>32767)return 1;
        // Staging is finished under strict leases. Mutations below use only
        // handle-relative opens/rename, never relaxed path-based writes.
        static_cast<RestorePins*>(context)->destinations.clear();
        return saveborne::anchored_recovery_rename(std::filesystem::path(std::wstring(from,from_length)),std::filesystem::path(std::wstring(to,to_length)),static_cast<RestorePins*>(context)->mutation_parents)?0u:1u;
    }catch(...){return 1;}
}

}
