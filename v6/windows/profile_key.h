#pragma once
#include <array>
#include <cstdint>
#include <filesystem>
#include "windows_fs_safety.h"

namespace saveborne {
enum class KeyStatus { ok, missing, already_exists, profile_exists, unsafe_path, access_failed, invalid_key_file, protection_failed };

// Storage key for an encrypted Saveborne profile, never a backup recovery key.
class ProfileKey final {
public:
    ProfileKey() = default;
    ~ProfileKey();
    ProfileKey(const ProfileKey&) = delete;
    ProfileKey& operator=(const ProfileKey&) = delete;
    const std::uint8_t* data() const noexcept { return value_.data(); }
    static constexpr std::size_t size() noexcept { return 64; }
private:
    std::array<std::uint8_t, 64> value_{};
    friend KeyStatus create_profile_key(const std::filesystem::path&, ProfileKey&) noexcept;
    friend KeyStatus load_profile_key(const std::filesystem::path&, ProfileKey&) noexcept;
};

// Explicit creation only: refuses existing key files AND an existing profile store.
// Partial/corrupt files are retained and never regenerated or silently replaced.
KeyStatus create_profile_key(const std::filesystem::path& directory, ProfileKey& output) noexcept;
KeyStatus load_profile_key(const std::filesystem::path& directory, ProfileKey& output) noexcept;
KeyStatus ensure_private_profile_directory(const std::filesystem::path& directory) noexcept;
// Internal staging primitive: new owner-only ordinary file with read/write/
// rename access. Never overwrites or removes a file. Caller keeps parent pins
// alive until closing the returned exclusive handle; no recovery-key operation.
KeyStatus create_private_staging_file(HANDLE directory,const std::filesystem::path& leaf,HANDLE& output) noexcept;
// Explicit export destination only. CREATE_NEW, no overwrite/delete, current
// user ACL, single link, no reparse points, ancestors pinned through destruction.
class RecoveryKeyFile final {
public:
    RecoveryKeyFile() = default;
    ~RecoveryKeyFile();
    RecoveryKeyFile(const RecoveryKeyFile&) = delete;
    RecoveryKeyFile& operator=(const RecoveryKeyFile&) = delete;
    KeyStatus create(const std::filesystem::path& path) noexcept;
    HANDLE get() const noexcept { return file_; }
private:
    PinnedLocalDirectory parent_;
    HANDLE file_ = INVALID_HANDLE_VALUE;
};
// Existing source only: ordinary/single-link, bounded size, read access and
// read-only sharing. No creation, ACL changes, writes, renames or deletion.
class RecoveryKeyReadFile final {
public:
    RecoveryKeyReadFile()=default;
    ~RecoveryKeyReadFile();
    RecoveryKeyReadFile(const RecoveryKeyReadFile&)=delete;
    RecoveryKeyReadFile& operator=(const RecoveryKeyReadFile&)=delete;
    KeyStatus open(const std::filesystem::path& path) noexcept;
    HANDLE get() const noexcept {return file_;}
private:
    PinnedLocalDirectory parent_;
    HANDLE file_=INVALID_HANDLE_VALUE;
};
}
