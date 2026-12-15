#pragma once
#include <cstdint>
#include <string_view>
namespace saveborne {
// A conflict review is scoped to one saved Steam status and one vault.
// Only the two confirmed choices with reviewed heads can write through it.
inline bool steam_conflict_action(std::wstring_view action,bool has_save,std::wstring_view route,
    std::wstring_view expected,double reviewed,double current,bool has_heads) noexcept {
    if(!has_save || route.empty() || route!=expected || reviewed<=0 || reviewed!=current)return false;
    return action==L"versions" || action==L"download_revision" ||
        (has_heads && (action==L"resolve_cloud" || action==L"resolve_local"));
}
// Only a confirmed single-game lookup may read a retained Steam vault.
// This does not select it globally or authorize a write to it.
inline bool steam_recovery_read(std::wstring_view action,bool has_save,std::wstring_view route,
    std::wstring_view expected) noexcept {
    return !has_save && !route.empty() && route==expected &&
        (action==L"versions" || action==L"download_revision");
}
inline bool obsolete_first_save_notice(bool has_save,unsigned stage,unsigned code) noexcept {
    return has_save && (stage==8 || (stage==6 && code==128));
}
// Request discovery, never promote a row or authorize a path from status alone.
// Pre-play/playing/no-save outcomes and repeated IPC refreshes do no work.
inline bool first_save_discovery_due(bool has_save,std::uint32_t stage,std::uint64_t sequence,std::uint64_t seen) noexcept {
    return !has_save && sequence>seen && (stage==3 || stage==4 || stage==5 || stage==7 || stage==10);
}
}
