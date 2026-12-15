#pragma once
#include "windows_fs_safety.h"
#include <array>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <vector>
namespace saveborne {
enum class SteamFileStatus {ok,invalid,unsafe,unavailable,changed,io,cancelled,rolled_back,recovery_required};
enum class SteamFileStep {original_retained,replacement_published};
using SteamFileCheckpoint=bool(*)(void*,SteamFileStep) noexcept;
// In-process native primitive only, not a publisher or Steam-closed proof.
// Caller first persists the encrypted Rust intent and proves Steam is closed.
// No truncation/deletion, replacement rename or automatic cleanup. Retained
// files survive Drop. The encrypted coordinator intent must be durable first;
// recover_missing reconciles the two-rename missing-name interval on restart.
// Single worker/owner thread; no concurrent calls or destruction during I/O.
class SteamFileTransaction final {
public:
    SteamFileTransaction()=default;
    ~SteamFileTransaction();
    SteamFileTransaction(const SteamFileTransaction&)=delete;
    SteamFileTransaction& operator=(const SteamFileTransaction&)=delete;
    SteamFileStatus open(const std::filesystem::path& shortcuts) noexcept;
    SteamFileStatus stage(const std::string& job_id,std::span<const std::uint8_t> replacement) noexcept;
    SteamFileStatus publish(const std::array<std::uint8_t,32>& expected_identity,
        std::optional<std::span<const std::uint8_t>> expected,SteamFileCheckpoint checkpoint=nullptr,void* context=nullptr) noexcept;
    SteamFileStatus rollback() noexcept;
    static SteamFileStatus recover_missing(const std::filesystem::path&,const std::string& job_id,std::optional<std::span<const std::uint8_t>> expected) noexcept;
    const std::array<std::uint8_t,32>& identity() const noexcept {return identity_;}
    std::optional<std::span<const std::uint8_t>> original() const noexcept {return existed_?std::optional<std::span<const std::uint8_t>>(original_bytes_):std::nullopt;}
    const std::filesystem::path& retained_original() const noexcept {return retained_;}
    const std::filesystem::path& staged_path() const noexcept {return pending_;}
    const std::filesystem::path& returned_replacement() const noexcept {return returned_;}
private:
    PinnedLocalDirectory pins_;
    HANDLE parent_=INVALID_HANDLE_VALUE,original_=INVALID_HANDLE_VALUE,new_=INVALID_HANDLE_VALUE;
    std::filesystem::path target_,retained_,pending_,returned_;
    std::vector<std::uint8_t> original_bytes_,replacement_;
    std::array<std::uint8_t,32> identity_{};
    bool opened_=false,existed_=false,staged_=false,retained_old_=false,published_=false,returned_new_=false;
};
}
