#pragma once
#include <Windows.h>
#include <cstdint>
#include <filesystem>
#include <memory>
#include <optional>
#include <string>
namespace saveborne {
// Transient display data, never a sync receipt, restore permission or command.
// Native callers must own the existing profile execution lease before publishing.
struct LiveTransfer {
    std::string binding;
    std::uint32_t stage=0,pid=0;
    std::uint64_t complete=0,total=0,born=0;
    std::shared_ptr<void> owner;
};
class LiveTransferWriter final {
public:
    LiveTransferWriter(const std::filesystem::path&,const std::string& binding,void(*changed)()=nullptr) noexcept;
    ~LiveTransferWriter();
    LiveTransferWriter(const LiveTransferWriter&)=delete;
    LiveTransferWriter& operator=(const LiveTransferWriter&)=delete;
    void update(std::uint32_t stage,std::uint64_t complete,std::uint64_t total) noexcept;
    void clear() noexcept;
private:
    struct State;std::unique_ptr<State> state_;
};
std::optional<LiveTransfer> read_live_transfer(const std::filesystem::path&) noexcept;
struct TransferMeter{bool indeterminate=true;double percent=0;};
// Display only. Verification must never inherit a completed byte-transfer bar.
std::optional<TransferMeter> transfer_meter(std::uint32_t stage,std::uint64_t complete,std::uint64_t total) noexcept;
std::wstring transfer_progress_text(std::uint32_t stage,std::uint64_t complete,std::uint64_t total);
}
