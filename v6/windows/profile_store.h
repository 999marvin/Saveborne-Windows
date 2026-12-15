#pragma once
#include <cstddef>
#include <cstdint>
extern "C" std::uint32_t saveborne_profile_launch_local(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,std::uint32_t(*)(void*,const wchar_t*,std::size_t,const struct SaveborneWideName*,std::size_t,const wchar_t*,std::size_t),
    std::uint32_t(*)(void*,std::int32_t*),void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_export_recovery_key(const wchar_t*,std::size_t,
    const std::uint8_t*,std::size_t,void*,std::uint32_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_confirm_recovery_key_file(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,void*,std::uint32_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_create(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,std::uint64_t*);
extern "C" std::uint32_t saveborne_profile_create_from_recovery_key_file(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,void*,std::uint32_t,std::uint64_t*);
extern "C" std::uint32_t saveborne_recovery_key_file_validate(void*);
// 0 success, 1 arguments, 2 source/schema, 3 store/access, 4 key/authentication,
// 5 existing/stale profile, 6 busy, 7 internal failure. Never returns secrets.
extern "C" std::uint32_t saveborne_profile_import(
    const wchar_t* source, std::size_t source_length,
    const wchar_t* parent, std::size_t parent_length,
    const std::uint8_t* key, std::size_t key_length, std::uint64_t* sequence);
extern "C" std::uint32_t saveborne_profile_verify(
    const wchar_t* parent, std::size_t parent_length,
    const std::uint8_t* key, std::size_t key_length, std::uint64_t* sequence);

struct SaveborneWideName {const wchar_t* text;std::size_t length;};
using SaveborneProcessCheck=std::uint32_t(*)(void*,const wchar_t*,std::size_t,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t);
extern "C" std::uint32_t saveborne_profile_launch_settings(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
// Host-only discovery input. No command/save paths accepted from launcher IPC.
extern "C" std::uint32_t saveborne_profile_launch_local_planned(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,
    std::uint32_t(*)(void*,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t,const wchar_t*,std::size_t),
    std::uint32_t(*)(void*,std::int32_t*),void*,wchar_t*,std::size_t);
// 86 held before attachment, 87 retained immutable snapshot needing reconciliation.
extern "C" std::uint32_t saveborne_profile_launch_cloud_planned(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,
    std::uint32_t(*)(void*,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t,const wchar_t*,std::size_t),
    std::uint32_t(*)(void*,std::int32_t*),void*,wchar_t*,std::size_t);
// Both return bounded status JSON, never paths, command arguments or key material.
extern "C" std::uint32_t saveborne_profile_session_capture(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_backup(
    const wchar_t* parent,std::size_t parent_length,const std::uint8_t* key,std::size_t key_length,
    const std::uint8_t* request,std::size_t request_length,SaveborneProcessCheck callback,void* context,
    wchar_t* output,std::size_t capacity);
extern "C" std::uint32_t saveborne_profile_game_history(const wchar_t*,std::size_t,const wchar_t*,std::size_t,std::size_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_backup_history(const wchar_t* parent,std::size_t parent_length,wchar_t* output,std::size_t capacity);
extern "C" std::uint32_t saveborne_profile_discover(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_discover_indexed(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t,std::uint32_t*);
using SavebornePathPin=std::uint32_t(*)(void*,const wchar_t*,std::size_t,std::uint32_t);
extern "C" std::uint32_t saveborne_profile_media(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
using SaveborneRename=std::uint32_t(*)(void*,const wchar_t*,std::size_t,const wchar_t*,std::size_t);
// Transactional pre-play receive requires explicit native path/rename leases.
extern "C" std::uint32_t saveborne_profile_launch_cloud_restoring(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,
    std::uint32_t(*)(void*,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t,const wchar_t*,std::size_t),
    std::uint32_t(*)(void*,std::int32_t*),void*,SavebornePathPin,SaveborneRename,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_launch_cloud_observed(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,
    std::uint32_t(*)(void*,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t,const wchar_t*,std::size_t),
    std::uint32_t(*)(void*,std::int32_t*),void*,SavebornePathPin,SaveborneRename,void*,void(*)(void*,std::uint32_t,std::uint64_t,std::uint64_t),wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_recovery(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,SaveborneProcessCheck,SavebornePathPin,SaveborneRename,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_remember_discovery(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_target_settings(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_steam_accounts(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_bind_process(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t);
// Peer errors: 30 unpaired, 31 missing identity, 32 legacy transport not allowed,
// 33 network/timeout, 34 proof failed, 35 invalid input/endpoint, 36 rejected, 37 response.
extern "C" std::uint32_t saveborne_profile_peer(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
// 38 peer changed during comparison, 39 invalid comparison/state.
extern "C" std::uint32_t saveborne_profile_compare(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
using SaveborneCloudProgress=void(*)(void*,std::uint32_t,std::uint64_t,std::uint64_t);
using SaveborneGoogleBrowser=std::uint32_t(*)(void*,const wchar_t*,std::size_t);
extern "C" void* saveborne_cloud_cancel_create();
extern "C" std::uint32_t saveborne_google_client_id(const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_cloud_overview(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,wchar_t*,std::size_t);
extern "C" void saveborne_cloud_cancel_request(const void*);
extern "C" std::uint32_t saveborne_cloud_cancel_requested(const void*);
extern "C" void saveborne_cloud_cancel_destroy(void*);
// Cloud: 40 account missing, 41 app client config, 42 sign-in required, 43 scope/permission,
// 44 network, 45 verification/response, 46 history changed/incomplete, 47 uncertain create,
// 48 cancelled, 49 action/route. Progress phases 1..6; transfer phases 10..13.
extern "C" std::uint32_t saveborne_profile_cloud(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneCloudProgress,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_cloud_guarded(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,SaveborneCloudProgress,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_profile_cloud_automatic(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneProcessCheck,
    std::uint32_t(*)(void*,const wchar_t*,std::size_t,std::uint32_t),std::uint32_t(*)(void*,const wchar_t*,std::size_t,const wchar_t*,std::size_t),void*,SaveborneCloudProgress,void*,wchar_t*,std::size_t);
// Interactive account connection: 50 browser presentation failed, 51 consent expired;
// progress stage 7 waits for consent. No vault selection or cloud data transfers.
extern "C" std::uint32_t saveborne_profile_google_connect(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,
    const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,SaveborneGoogleBrowser,SaveborneCloudProgress,void*,wchar_t*,std::size_t);
