#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <TlHelp32.h>
#include "process_inventory.h"
#include <cstddef>

namespace {
struct Snapshot {HANDLE value=INVALID_HANDLE_VALUE;~Snapshot(){if(value!=INVALID_HANDLE_VALUE) CloseHandle(value);}};
struct ProcessEntry {std::uint32_t pid;const wchar_t* name;std::size_t length;};
static_assert(sizeof(ProcessEntry)==24);
extern "C" std::uint32_t saveborne_check_process_guard(const wchar_t*,std::size_t,const wchar_t*,std::size_t,
    const wchar_t*,std::size_t,const ProcessEntry*,std::size_t,std::uint32_t,std::uint32_t*);
}
namespace saveborne {
ProcessInventory take_process_inventory() noexcept {
    ProcessInventory inventory;
    try {
        Snapshot snapshot{CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0)};
        if(snapshot.value==INVALID_HANDLE_VALUE) return inventory;
        PROCESSENTRY32W entry{};entry.dwSize=sizeof(entry);
        if(!Process32FirstW(snapshot.value,&entry)) {inventory.complete=GetLastError()==ERROR_NO_MORE_FILES;return inventory;}
        do {
            if(inventory.processes.size()>=50000) return inventory;
            if(entry.th32ProcessID==0) continue; // Kernel idle record, no user save writer.
            const auto length=wcsnlen_s(entry.szExeFile,MAX_PATH);
            if(length==0 || length>=MAX_PATH) return inventory;
            inventory.processes.push_back({entry.th32ProcessID,std::wstring(entry.szExeFile,length)});
        } while(Process32NextW(snapshot.value,&entry));
        inventory.complete=GetLastError()==ERROR_NO_MORE_FILES;
    } catch(...) {inventory.complete=false;}
    return inventory;
}
ProcessCheck evaluate_process_guard(const ProcessInventory& inventory,const std::wstring& target_id,
    const std::wstring& emulator,const std::wstring& executable_binding) noexcept {
    try {
        std::vector<ProcessEntry> entries;entries.reserve(inventory.processes.size());
        for(const auto& process:inventory.processes) entries.push_back({process.pid,process.executable.data(),process.executable.size()});
        std::uint32_t pid=0;
        const auto status=saveborne_check_process_guard(target_id.data(),target_id.size(),emulator.data(),emulator.size(),
            executable_binding.data(),executable_binding.size(),entries.data(),entries.size(),inventory.complete?1u:0u,&pid);
        switch(status) {
        case 0:return {ProcessDecision::closed,0};
        case 1:return {ProcessDecision::running,pid};
        case 2:return {ProcessDecision::incomplete,0};
        case 3:return {ProcessDecision::binding_required,0};
        default:return {ProcessDecision::invalid_policy,0};
        }
    } catch(...) {return {ProcessDecision::incomplete,0};}
}
}
