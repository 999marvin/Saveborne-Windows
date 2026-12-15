#pragma once
#include "profile_jobs.h"
#include <optional>
#include <span>
namespace saveborne {
// Caller owns the native launch execution lease. Writes display status only;
// never launches, captures, synchronizes or changes durable session phases.
ProfileJobResult record_owned_launch_status(const std::filesystem::path& profile,
    const std::string& binding,std::uint32_t stage,std::uint32_t code=0) noexcept;
ProfileJobResult hold_pending_launch_sync(const std::filesystem::path& profile,const std::string& request) noexcept;
// A successful lookup can also find that another worker already emptied
// the queue. Do not claim that this request uploaded anything in that case.
inline constexpr wchar_t no_pending_upload[]=LR"({"state":"no_pending_upload"})";
inline constexpr wchar_t queued_vault_changed[]=LR"({"state":"queued_vault_changed"})";
// Reconcile only retained post-game captures. Takes the same kernel lease as
// launch; never spawns a game or clears/discards a session to unlock the editor.
ProfileJobResult retry_pending_launch_sync(const std::filesystem::path& profile,
    const std::string& target,const std::string& scan,const std::string& client,
    const void* cancel=nullptr,CloudProgress progress=nullptr,void* context=nullptr,
    std::wstring_view expected_route={}) noexcept;
// Matches the owned Steam shortcut planner: exactly --launch-id <opaque ID>.
// No executable, save path, profile path, key or cloud decision is a CLI input.
std::optional<std::string> parse_launch_arguments(std::span<const std::wstring> arguments) noexcept;
// Only accept a successful worker reply for the session that requested it.
enum class SessionReceipt { invalid, captured, no_save, completed, held };
SessionReceipt session_receipt(std::wstring_view session,const std::wstring& json) noexcept;
struct LauncherJobResult {
    std::uint32_t code=7;
    std::int32_t game_exit_code=0;
    bool game_observed=false;
    bool transfer_wait_expired=false;
    bool cloud_completed=false;
    bool awaiting_first_save=false;
    bool local_only=false;
    bool capture_confirmed=false;
    std::wstring capture_status;
};
// The launcher itself succeeded. Keep the game's exit code separate from
// the display warning and from errors that prevent capture.
inline std::uint32_t launch_display_code(const LauncherJobResult& result) noexcept {
    if(result.code)return result.code;
    return result.game_observed && result.game_exit_code && result.capture_confirmed ? 141u : 0u;
}
inline bool postgame_retry_pending(const LauncherJobResult& result) noexcept {
    return (result.code==109 || result.code==44) && result.game_observed && result.game_exit_code==0
        && result.capture_confirmed && !result.local_only && !result.awaiting_first_save;
}
// Ask only after the previous attempt has released all launch leases.
// A retry must reacquire them and repeat the normal preflight.
template<class Attempt, class Confirm>
LauncherJobResult launch_with_transfer_retry(Attempt attempt, Confirm confirm) {
    for(;;){
        auto result=attempt();
        if(result.code!=6 || !result.transfer_wait_expired || result.game_observed || !confirm())return result;
    }
}
// Trusted host boundary. With a client, cloud destinations require verified
// provider preflight and receive a post-exit sync attempt. Never kills a game.
// Foreground requests wait up to 30 seconds for an active save transfer and
// take priority before its next item. Active games remain an immediate refusal.
LauncherJobResult run_local_launcher_job(const std::filesystem::path& profile,
    const std::string& binding,const std::string& scan,const std::wstring& device,
    const void* cancel=nullptr,bool hide_game=false,const std::string& client={},LauncherProgress progress=nullptr,void* progress_context=nullptr,bool local_only=false) noexcept;
}
