#pragma once
#include <cstdint>
#include <string>
#include <vector>

namespace saveborne {
struct NativeProcess {std::uint32_t pid;std::wstring executable;};
struct ProcessInventory {bool complete=false;std::vector<NativeProcess> processes;};
enum class ProcessDecision {closed,running,incomplete,binding_required,invalid_policy};
struct ProcessCheck {ProcessDecision decision;std::uint32_t pid;};
// On-demand snapshot only: no timers, shell, command-line reads, or termination.
ProcessInventory take_process_inventory() noexcept;
ProcessCheck evaluate_process_guard(const ProcessInventory& inventory,const std::wstring& target_id,
    const std::wstring& emulator,const std::wstring& executable_binding={}) noexcept;
}
