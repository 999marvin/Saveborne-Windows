#pragma once
#include <cstdint>
#include <filesystem>
#include <string>
#include <memory>
#include <vector>
namespace saveborne {
using LauncherProgress=void(*)(void*,std::uint32_t,std::uint64_t,std::uint64_t);
// Consume on the calling worker before yielding to the UI thread.
std::wstring take_blocking_program() noexcept;
struct ProfileJobResult {std::uint32_t code;std::wstring json;std::uint32_t catalog_code=0;std::uint32_t native_start_error=0;};
ProfileJobResult profile_media(const std::filesystem::path&,const std::string&) noexcept;
ProfileJobResult commit_profile_recovery(const std::filesystem::path&,const std::string&) noexcept;
ProfileJobResult recover_profile_snapshot(const std::filesystem::path&,const std::string&) noexcept;
ProfileJobResult read_drive_recovery(const std::filesystem::path&,const std::wstring&,const std::wstring&,const std::wstring&) noexcept;
// App-owned registration sidecar, not user OAuth tokens. Never log json.
struct GoogleApplicationRegistration {
    std::uint32_t code=96;std::string json;std::wstring metadata;
    ~GoogleApplicationRegistration();
    GoogleApplicationRegistration()=default;
    GoogleApplicationRegistration(const GoogleApplicationRegistration&)=delete;
    GoogleApplicationRegistration& operator=(const GoogleApplicationRegistration&)=delete;
};
std::shared_ptr<GoogleApplicationRegistration> read_google_application_registration(const std::filesystem::path& path);
ProfileJobResult profile_cloud_overview(const std::filesystem::path& profile) noexcept;
ProfileJobResult create_profile(const std::filesystem::path& profile) noexcept;
// First-run only, explicit consent and read-only recovery file. Refuses existing
// generations; never changes the original key file or another profile's keys.
ProfileJobResult create_profile_from_recovery_file(const std::filesystem::path& profile,const std::filesystem::path& source,bool consent) noexcept;
ProfileJobResult import_profile(const std::filesystem::path& source,const std::filesystem::path& profile) noexcept;
ProfileJobResult backup_profile_save(const std::filesystem::path& profile,const std::string& request) noexcept;
ProfileJobResult profile_game_history(const std::filesystem::path&,const std::wstring&,std::size_t) noexcept;
ProfileJobResult profile_backup_history(const std::filesystem::path& profile) noexcept;
ProfileJobResult confirm_profile_recovery_key_file(const std::filesystem::path& profile,const std::filesystem::path& source,bool consent) noexcept;
ProfileJobResult remember_profile_discovery(const std::filesystem::path& profile,const std::string& request) noexcept;
// Read settings or CAS an explicit metadata edit. Never creates a profile/key.
ProfileJobResult profile_target_settings(const std::filesystem::path& profile,const std::string& request) noexcept;
// Name/art metadata only. Rebase bounded transient CAS contention without
// changing synchronization state, source policy or unrelated settings.
ProfileJobResult profile_presentation_edit(const std::filesystem::path& profile,const std::string& change) noexcept;
// Private launch-editor output can contain arguments; never log json.
ProfileJobResult profile_launch_settings(const std::filesystem::path& profile,const std::string& request) noexcept;
// Metadata discovery only. No shortcut writes, login/current-account inference
// or numeric-ID upgrade. Host supplies registry plus explicitly selected roots.
ProfileJobResult discover_profile_steam_accounts(const std::filesystem::path& profile,const std::string& request) noexcept;
ProfileJobResult publish_profile_steam(const std::filesystem::path& profile,const std::string& request) noexcept;
// Invoke only after the user explicitly confirms Yes in the Steam setup prompt.
// Matches current-user Steam client images in this installation, never games.
std::uint32_t close_steam_for_setup(const std::filesystem::path& installation) noexcept;
// Explicit local-only, offline-enabled registrations. No cloud/peer bypass.
// Blocks on the owned tree; must run off the UI thread. Never kills a game.
ProfileJobResult launch_local_profile_game(const std::filesystem::path& profile,const std::string& binding,bool hide_window=false) noexcept;
// Trusted host discovery roots; persists source plan before spawning. These
// workers remain disconnected from normal UI and unauthenticated launcher IPC.
ProfileJobResult launch_local_profile_game_with_sources(const std::filesystem::path& profile,const std::string& binding,const std::string& scan,bool hide_window=false,const void* cancel=nullptr) noexcept;
ProfileJobResult launch_cloud_profile_game_with_sources(const std::filesystem::path& profile,const std::string& binding,const std::string& request,const std::string& client,bool hide_window=false,const void* cancel=nullptr,LauncherProgress progress=nullptr,void* progress_context=nullptr) noexcept;
ProfileJobResult capture_profile_game_session(const std::filesystem::path& profile,const std::string& request,const void* cancel=nullptr) noexcept;
// Must follow explicit export consent and a user-selected new filename. Codes:
// 60 consent, 61 exists, 62 unsafe, 63 IO, 64 verification,
// 65 file verified but profile receipt could not be committed. Keep that file.
ProfileJobResult export_profile_recovery_key(const std::filesystem::path& profile,
    const std::filesystem::path& destination,bool consent) noexcept;
ProfileJobResult discover_profile_saves(const std::filesystem::path& profile,const std::string& request) noexcept;
ProfileJobResult bind_profile_game(const std::filesystem::path& profile,const std::string& request) noexcept;
ProfileJobResult profile_peer_job(const std::filesystem::path& profile,const std::string& request) noexcept;
using DeviceCodeReady=std::uint32_t(*)(void*,const wchar_t*,std::size_t);
std::vector<std::wstring> device_enrollment_addresses() noexcept;
ProfileJobResult share_profile_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel,DeviceCodeReady ready,void* context) noexcept;
ProfileJobResult create_profile_from_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept;
ProfileJobResult copy_artwork_from_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept;
ProfileJobResult verify_profile_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept;
ProfileJobResult compare_profile_saves(const std::filesystem::path& profile,const std::string& request) noexcept;
using CloudProgress=void(*)(void*,std::uint32_t,std::uint64_t,std::uint64_t);
using GoogleBrowser=std::uint32_t(*)(void*,const wchar_t*,std::size_t);
// Explicit user action only; default opens the generated Google URL in the system
// browser on an STA helper. Tests/other hosts can supply a presentation callback.
ProfileJobResult connect_profile_google(const std::filesystem::path& profile,const std::string& client,
    const std::string& request,const void* cancel=nullptr,GoogleBrowser browser=nullptr,void* context=nullptr,CloudProgress progress=nullptr) noexcept;
// Run on a worker; app client JSON is never logged. Existing profile/key only.
ProfileJobResult profile_cloud_job(const std::filesystem::path& profile,const std::string& client,
    const std::string& request,const void* cancel=nullptr,CloudProgress progress=nullptr,void* context=nullptr) noexcept;
}
