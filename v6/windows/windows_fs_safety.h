#pragma once
#include <Windows.h>
#include <filesystem>
#include <vector>

namespace saveborne {
// Internal Win32 spelling after strict local-drive/component validation. Public
// configuration and restore mappings retain ordinary absolute paths.
std::filesystem::path native_local_path(const std::filesystem::path&);
// Strict mode holds every ancestor against delete/rename and write opens, and
// refuses reparse points. Only unambiguous local drive paths are allowed.
class PinnedLocalDirectory final {
public:
    PinnedLocalDirectory() = default;
    ~PinnedLocalDirectory();
    PinnedLocalDirectory(const PinnedLocalDirectory&) = delete;
    PinnedLocalDirectory& operator=(const PinnedLocalDirectory&) = delete;
    // Entry-update mode allows write sharing on the final directory only. Use
    // handle-relative child operations exclusively in this mode. Ancestors and
    // the final directory name remain pinned against deletion/rename.
    bool open(const std::filesystem::path& directory,bool entry_updates=false) noexcept;
    // Borrowed; never close it or outlive this pin object.
    HANDLE leaf_handle() const noexcept {return handles_.empty()?INVALID_HANDLE_VALUE:handles_.back();}
private:
    std::vector<HANDLE> handles_;
};
bool ordinary_file(HANDLE file) noexcept;
// Retain parent handles across the complete recovery batch. Only the moved
// entry handle is released after each no-replace rename.
bool anchored_recovery_rename(const std::filesystem::path&,const std::filesystem::path&,std::vector<HANDLE>&) noexcept;
// Reuse the same reserved-name, ADS and ambiguous-component rules for leaf files.
bool local_file_component_valid(const std::filesystem::path& leaf) noexcept;
// Single validated leaf, anchored to an already pinned native directory. Refuses
// reparse/nonordinary/hard-linked files. No absolute path is resolved again.
bool open_relative_file(HANDLE directory,const std::filesystem::path& leaf,DWORD access,DWORD sharing,
    ULONG disposition,PSECURITY_DESCRIPTOR descriptor,HANDLE& output,bool write_through=false) noexcept;
// Publish an already-open staged file under a single relative leaf. The caller
// retains entry-update parent pins; existing destinations are never replaced.
bool rename_relative_no_replace(HANDLE file,HANDLE directory,const std::filesystem::path& leaf) noexcept;
}
