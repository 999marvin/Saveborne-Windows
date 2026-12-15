cmake_minimum_required(VERSION 3.24)
project(Saveborne LANGUAGES CXX)
file(STRINGS "${CMAKE_CURRENT_SOURCE_DIR}/../VERSION" SAVEBORNE_VERSION LIMIT_COUNT 1)
option(SAVEBORNE_ENABLE_UI_PROBES "Enable developer probes that may open windows/change focus; explicit UI-session permission required" OFF)
include(CTest)
add_executable(saveborne-backup-time-tests backup_time_tests.cpp)
target_compile_features(saveborne-backup-time-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-backup-time-tests PRIVATE /W4 /WX /utf-8)
add_test(NAME saveborne-backup-time COMMAND saveborne-backup-time-tests)
add_executable(saveborne-resident-mode-tests resident_mode_tests.cpp)
target_compile_features(saveborne-resident-mode-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-resident-mode-tests PRIVATE /W4 /WX /utf-8)
add_test(NAME saveborne-resident-close-policy COMMAND saveborne-resident-mode-tests)
add_executable(saveborne-app-icon-tests app_icon_tests.cpp)
target_compile_features(saveborne-app-icon-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-app-icon-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-app-icon-tests PRIVATE user32 gdi32)
add_executable(saveborne-installer-inspect installer_inspect.cpp)
target_compile_features(saveborne-installer-inspect PRIVATE cxx_std_20)
target_compile_options(saveborne-installer-inspect PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-installer-inspect PRIVATE msi)
add_executable(saveborne-dump-inspect dump_inspect.cpp)
target_compile_features(saveborne-dump-inspect PRIVATE cxx_std_20)
target_compile_options(saveborne-dump-inspect PRIVATE /W4 /WX /utf-8)
add_executable(saveborne-main-instance-tests main_instance_tests.cpp)
target_compile_features(saveborne-main-instance-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-main-instance-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-main-instance-tests PRIVATE user32 advapi32 comctl32 saveborne_profile_key)
add_test(NAME saveborne-main-instance COMMAND saveborne-main-instance-tests)
add_executable(saveborne-crash-watch-tests crash_watch_tests.cpp)
target_compile_features(saveborne-crash-watch-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-crash-watch-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-crash-watch-tests PRIVATE saveborne_profile_key user32 shell32 ole32)
add_test(NAME saveborne-crash-watch-normal COMMAND saveborne-crash-watch-tests normal)
add_test(NAME saveborne-crash-watch-failure COMMAND saveborne-crash-watch-tests failure)
add_test(NAME saveborne-crash-watch-breadcrumbs COMMAND saveborne-crash-watch-tests breadcrumbs)
add_test(NAME saveborne-crash-watch-shutdown COMMAND saveborne-crash-watch-tests shutdown)
add_test(NAME saveborne-crash-watch-scope COMMAND saveborne-crash-watch-tests scope)
add_executable(saveborne-notification-content-tests notification_content_tests.cpp)
target_compile_features(saveborne-notification-content-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-notification-content-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-notification-content-tests PRIVATE xmllite shlwapi ole32)
add_test(NAME saveborne-notification-content COMMAND saveborne-notification-content-tests)
add_executable(saveborne-postgame-retry-tests postgame_retry_tests.cpp)
target_compile_features(saveborne-postgame-retry-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-postgame-retry-tests PRIVATE /W4 /WX /utf-8)
add_test(NAME saveborne-postgame-retry COMMAND saveborne-postgame-retry-tests)
add_executable(saveborne-cloud-setup-state-tests cloud_setup_state_tests.cpp)
target_compile_features(saveborne-cloud-setup-state-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-cloud-setup-state-tests PRIVATE /W4 /WX /utf-8)
foreach(scenario first-run recovery-storage loading-retry)
    add_test(NAME saveborne-cloud-setup-${scenario} COMMAND saveborne-cloud-setup-state-tests ${scenario})
endforeach()

# One-way migration of existing developer build caches; new options use Saveborne.
foreach(option SDK_DIR CONTROLS_PRI MAKEPRI OUTPUT_DIRECTORY)
    if(NOT DEFINED SAVEBORNE_WINUI_${option} AND DEFINED MSS_WINUI_${option})
        set(SAVEBORNE_WINUI_${option} "${MSS_WINUI_${option}}" CACHE STRING "Saveborne WinUI setting")
    endif()
endforeach()

if(NOT WIN32 OR NOT MSVC)
    message(FATAL_ERROR "The V6 Windows prototype requires Windows and the MSVC toolchain.")
endif()

add_compile_definitions(WINRT_NO_SOURCE_LOCATION)
find_program(CARGO_EXECUTABLE cargo REQUIRED)
set(CORE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../core")
set(CARGO_TARGET_DIR "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(CORE_LIBRARY "${CARGO_TARGET_DIR}/release/saveborne_core.lib")
set(SAVEBORNE_RECOVERY_HELPER "" CACHE FILEPATH "Optional existing rclone binary for read-only Drive import")
option(SAVEBORNE_COPY_LEGACY_RECOVERY_HELPER "Copy the optional legacy migration helper into developer outputs" OFF)
# Rust's HTTPS backend uses Windows' certificate store and Schannel.
link_libraries(secur32 crypt32)
add_custom_command(
    OUTPUT "${CORE_LIBRARY}"
    COMMAND "${CMAKE_COMMAND}" -E env "CARGO_TARGET_DIR=${CARGO_TARGET_DIR}"
            "${CARGO_EXECUTABLE}" build --locked --release --features experimental-restore,experimental-steam-publication --manifest-path "${CORE_DIR}/Cargo.toml"
    DEPENDS "${CORE_DIR}/Cargo.toml" "${CORE_DIR}/Cargo.lock" "${CORE_DIR}/src/lib.rs"
        "${CORE_DIR}/../VERSION" "${CORE_DIR}/src/updates.rs"
        "${CORE_DIR}/src/preview.rs" "${CORE_DIR}/src/restore_plan.rs" "${CORE_DIR}/src/payload.rs"
        "${CORE_DIR}/src/configuration.rs" "${CORE_DIR}/src/configuration/strict_json.rs"
        "${CORE_DIR}/src/configuration/target_settings.rs" "${CORE_DIR}/src/target_settings_ffi.rs"
        "${CORE_DIR}/src/configuration/recovery_locations.rs"
        "${CORE_DIR}/src/configuration/cloud_overview.rs" "${CORE_DIR}/src/configuration/record_scan.rs"
        "${CORE_DIR}/src/game_catalog.rs"
        "${CORE_DIR}/src/game_catalog/discovery.rs"
        "${CORE_DIR}/src/game_catalog/title_sources.rs"
        "${CORE_DIR}/src/game_catalog/media.rs"
        "${CORE_DIR}/src/media_ffi.rs"
        "${CORE_DIR}/src/title_identity.rs"
        "${CORE_DIR}/src/quiver/library.rs"
        "${CORE_DIR}/src/quiver/locations.rs" "${CORE_DIR}/src/quiver/inferred.rs"
        "${CORE_DIR}/src/recovery_export.rs"
        "${CORE_DIR}/src/profile_ffi.rs"
        "${CORE_DIR}/src/profile_onboarding.rs"
        "${CORE_DIR}/src/recovery_ffi.rs"
        "${CORE_DIR}/src/profile_peer.rs"
        "${CORE_DIR}/src/profile_cloud.rs"
        "${CORE_DIR}/src/profile_setup.rs"
        "${CORE_DIR}/src/profile_snapshot.rs"
        "${CORE_DIR}/src/cloud_budget.rs"
    "${CORE_DIR}/src/profile_cloud_sync.rs"
    "${CORE_DIR}/src/profile_cloud_sync/choice.rs"
    "${CORE_DIR}/src/profile_cloud_launch.rs"
    "${CORE_DIR}/src/preplay_receive.rs"
    "${CORE_DIR}/src/launch_settings.rs"
    "${CORE_DIR}/src/background_sync.rs"
    "${CORE_DIR}/src/launch_discovery.rs"
    "${CORE_DIR}/src/launch_discovery/identity.rs"
    "${CORE_DIR}/src/rom_library.rs"
        "${CORE_DIR}/src/profile_publication.rs"
        "${CORE_DIR}/src/profile_google.rs"
        "${CORE_DIR}/src/profile_cloud_ffi.rs"
        "${CORE_DIR}/src/profile_peer_ffi.rs"
        "${CORE_DIR}/src/sync_compare.rs"
        "${CORE_DIR}/src/game_lifecycle.rs"
        "${CORE_DIR}/src/launch_bindings.rs"
        "${CORE_DIR}/src/profile_launch.rs" "${CORE_DIR}/src/profile_launch_ffi.rs"
        "${CORE_DIR}/src/session_capture.rs"
        "${CORE_DIR}/src/session_sources.rs"
        "${CORE_DIR}/src/discovery_context.rs"
        "${CORE_DIR}/src/steam_shortcuts.rs"
        "${CORE_DIR}/src/steam_accounts.rs"
        "${CORE_DIR}/src/steam_publication.rs"
        "${CORE_DIR}/src/steam_ffi.rs"
        "${CORE_DIR}/src/sync_destination.rs"
        "${CORE_DIR}/src/google_drive.rs"
        "${CORE_DIR}/src/google_drive/vaults.rs"
        "${CORE_DIR}/src/google_drive/revisions.rs"
        "${CORE_DIR}/src/google_drive/revisions/disk_cache.rs"
        "${CORE_DIR}/src/google_drive/snapshot_publication.rs"
        "${CORE_DIR}/src/google_oauth.rs"
        "${CORE_DIR}/src/cloud_history.rs"
        "${CORE_DIR}/src/process_guard.rs" "${CORE_DIR}/src/process_ffi.rs"
        "${CORE_DIR}/src/pairing.rs" "${CORE_DIR}/src/lan.rs" "${CORE_DIR}/src/sync_state.rs"
        "${CORE_DIR}/src/device_enrollment.rs" "${CORE_DIR}/src/device_enrollment_ffi.rs" "${CORE_DIR}/src/device_enrollment/short.rs"
        "${CORE_DIR}/src/http_client.rs" "${CORE_DIR}/src/peer_download.rs" "${CORE_DIR}/src/sync_receive.rs"
        "${CORE_DIR}/src/restore.rs" "${CORE_DIR}/src/restore_fs.rs"
        "${CORE_DIR}/src/discovery.rs"
        "${CORE_DIR}/src/discovery_fs.rs" "${CORE_DIR}/src/adapters.rs" "${CORE_DIR}/src/wii_metadata.rs"
        "${CORE_DIR}/src/lichii_save.rs"
        "${CORE_DIR}/src/sfo.rs" "${CORE_DIR}/src/quiver.rs"
        "${CORE_DIR}/src/windows_roots.rs"
        "${CORE_DIR}/src/emulator_settings.rs"
        "${CORE_DIR}/src/peer_targets.rs"
        "${CORE_DIR}/src/save_locations.rs"
        "${CORE_DIR}/src/snapshot.rs" "${CORE_DIR}/src/snapshot_crypto.rs" "${CORE_DIR}/src/snapshot_source.rs"
        "${CORE_DIR}/src/batch_discovery.rs"
        "${CORE_DIR}/src/location_search.rs"
        "${CORE_DIR}/src/location_ffi.rs" "${CORE_DIR}/src/native_json.rs" "${CORE_DIR}/src/location_catalog.rs"
    VERBATIM)
add_custom_target(saveborne_rust_core DEPENDS "${CORE_LIBRARY}")

add_library(saveborne_windows_locations STATIC location_inventory.cpp location_inventory.h)
target_compile_features(saveborne_windows_locations PRIVATE cxx_std_20)
target_compile_options(saveborne_windows_locations PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne_windows_locations PUBLIC advapi32)

add_library(saveborne_profile_key STATIC profile_key.cpp profile_key.h windows_fs_safety.cpp windows_fs_safety.h)
target_compile_features(saveborne_profile_key PRIVATE cxx_std_20)
target_compile_options(saveborne_profile_key PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne_profile_key PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne_profile_key PUBLIC crypt32 bcrypt advapi32 ntdll)
add_executable(saveborne-profile-tests profile_key_tests.cpp profile_store.h)
target_compile_features(saveborne-profile-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-profile-tests PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne-profile-tests PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
add_dependencies(saveborne-profile-tests saveborne_rust_core)
target_link_libraries(saveborne-profile-tests PRIVATE saveborne_profile_key "${CORE_LIBRARY}" ws2_32 userenv ntdll synchronization)
add_test(NAME saveborne-native-profile COMMAND saveborne-profile-tests)
# Experimental primitive: never linked into the normal GUI/helper/profile jobs.
add_library(saveborne_steam_transaction STATIC steam_file_transaction.cpp steam_file_transaction.h)
target_compile_features(saveborne_steam_transaction PRIVATE cxx_std_20)
target_compile_options(saveborne_steam_transaction PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne_steam_transaction PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne_steam_transaction PUBLIC saveborne_profile_key bcrypt ntdll)
add_executable(saveborne-steam-transaction-tests steam_file_transaction_tests.cpp)
target_compile_features(saveborne-steam-transaction-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-steam-transaction-tests PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne-steam-transaction-tests PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne-steam-transaction-tests PRIVATE saveborne_steam_transaction)
add_test(NAME saveborne-native-steam-transaction COMMAND saveborne-steam-transaction-tests)
add_library(saveborne_process_inventory STATIC process_inventory.cpp process_inventory.h)
target_compile_features(saveborne_process_inventory PRIVATE cxx_std_20)
target_compile_options(saveborne_process_inventory PRIVATE /W4 /WX /utf-8)
add_executable(saveborne-process-tests process_inventory_tests.cpp)
target_compile_features(saveborne-process-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-process-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-process-tests saveborne_rust_core)
target_link_libraries(saveborne-process-tests PRIVATE saveborne_process_inventory "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
add_test(NAME saveborne-native-process COMMAND saveborne-process-tests)
add_library(saveborne_game_session STATIC game_session.cpp game_session.h)
target_compile_features(saveborne_game_session PRIVATE cxx_std_20)
target_compile_options(saveborne_game_session PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne_game_session PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne_game_session PUBLIC saveborne_profile_key)
add_executable(saveborne-session-tests game_session_tests.cpp)
target_compile_features(saveborne-session-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-session-tests PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne-session-tests PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne-session-tests PRIVATE saveborne_game_session bcrypt)
add_test(NAME saveborne-native-game-session COMMAND saveborne-session-tests)
set_tests_properties(saveborne-native-game-session PROPERTIES TIMEOUT 45)
add_library(saveborne_profile_jobs STATIC profile_jobs.cpp device_enrollment.cpp profile_game.cpp steam_profile.cpp drive_recovery.cpp recovery_move.cpp profile_jobs.h profile_store.h)
target_compile_features(saveborne_profile_jobs PRIVATE cxx_std_20)
target_compile_options(saveborne_profile_jobs PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne_profile_jobs PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne_profile_jobs PUBLIC saveborne_profile_key saveborne_process_inventory saveborne_game_session saveborne_steam_transaction ole32 shell32 windowscodecs WindowsApp iphlpapi ws2_32)
add_executable(saveborne-startup-status-tests startup_status_tests.cpp)
target_compile_features(saveborne-startup-status-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-startup-status-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-startup-status-tests saveborne_rust_core)
target_link_libraries(saveborne-startup-status-tests PRIVATE saveborne_launcher_job "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
add_library(saveborne_launcher_job STATIC launcher_job.cpp launcher_job.h live_transfer.cpp live_transfer.h)
target_compile_features(saveborne_launcher_job PRIVATE cxx_std_20)
target_compile_options(saveborne_launcher_job PRIVATE /W4 /WX /utf-8)
target_compile_definitions(saveborne_launcher_job PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(saveborne_launcher_job PUBLIC saveborne_profile_jobs saveborne_windows_locations WindowsApp user32 advapi32 comctl32)
add_executable(saveborne-live-transfer-tests live_transfer_tests.cpp live_transfer.cpp)
target_compile_features(saveborne-live-transfer-tests PRIVATE cxx_std_20)
target_compile_definitions(saveborne-live-transfer-tests PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_compile_options(saveborne-live-transfer-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-live-transfer-tests PRIVATE advapi32 bcrypt)
foreach(scenario basic isolation child-exit child-crash meter)
    add_test(NAME saveborne-live-transfer-${scenario} COMMAND saveborne-live-transfer-tests ${scenario})
endforeach()
add_executable(SaveborneSteamLauncher WIN32 steam_launcher_main.cpp app.rc)
set_target_properties(SaveborneSteamLauncher PROPERTIES OUTPUT_NAME "Saveborne.Steam")
target_compile_features(SaveborneSteamLauncher PRIVATE cxx_std_20)
target_compile_options(SaveborneSteamLauncher PRIVATE /W4 /WX /utf-8)
target_compile_definitions(SaveborneSteamLauncher PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(SaveborneSteamLauncher PRIVATE saveborne_profile_key user32 shell32 ole32 advapi32)
target_link_options(SaveborneSteamLauncher PRIVATE /Brepro /INCREMENTAL:NO)
add_executable(saveborne-steam-launcher-tests steam_launcher_tests.cpp)
target_compile_features(saveborne-steam-launcher-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-steam-launcher-tests PRIVATE /W4 /WX /utf-8)
target_link_libraries(saveborne-steam-launcher-tests PRIVATE saveborne_profile_key user32 shell32 ole32 advapi32)
add_test(NAME saveborne-steam-launcher COMMAND saveborne-steam-launcher-tests)
foreach(scenario cache collision unsafe)
    add_test(NAME saveborne-steam-launcher-${scenario} COMMAND saveborne-steam-launcher-tests ${scenario})
endforeach()
add_executable(SaveborneLauncher WIN32 launcher_main.cpp background_agent.cpp app.rc)
set_target_properties(SaveborneLauncher PROPERTIES OUTPUT_NAME "Saveborne.Launcher")
target_compile_features(SaveborneLauncher PRIVATE cxx_std_20)
target_compile_options(SaveborneLauncher PRIVATE /W4 /WX /utf-8)
target_compile_definitions(SaveborneLauncher PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
if(SAVEBORNE_ENABLE_UI_PROBES)
    target_compile_definitions(SaveborneLauncher PRIVATE SAVEBORNE_ENABLE_UI_PROBES=1)
endif()
add_dependencies(SaveborneLauncher saveborne_rust_core)
target_link_libraries(SaveborneLauncher PRIVATE saveborne_launcher_job "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization shell32 ole32 user32)
add_executable(saveborne-profile-job-tests profile_jobs_tests.cpp)
target_compile_features(saveborne-profile-job-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-profile-job-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-profile-job-tests saveborne_rust_core)
target_link_libraries(saveborne-profile-job-tests PRIVATE saveborne_launcher_job "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
add_test(NAME saveborne-native-backup-workflow COMMAND saveborne-profile-job-tests)
add_test(NAME saveborne-native-presentation-edit COMMAND saveborne-profile-job-tests --presentation-only)
add_executable(saveborne-cloud-launch-tests cloud_launch_tests.cpp)
target_compile_features(saveborne-cloud-launch-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-cloud-launch-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-cloud-launch-tests saveborne_rust_core)
target_link_libraries(saveborne-cloud-launch-tests PRIVATE saveborne_launcher_job "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
add_test(NAME saveborne-native-cloud-launch-bridge COMMAND saveborne-cloud-launch-tests)
add_test(NAME saveborne-session-receipts COMMAND saveborne-cloud-launch-tests --session-receipts)
add_test(NAME saveborne-drained-queue COMMAND saveborne-cloud-launch-tests --queue-drained)
foreach(scenario handoff handoff-cancel sync-handoff request safety)
    add_test(NAME saveborne-launch-${scenario} COMMAND saveborne-cloud-launch-tests --${scenario})
endforeach()
add_executable(saveborne-profile-onboarding-tests profile_onboarding_tests.cpp)
add_executable(saveborne-device-enrollment-tests device_enrollment_tests.cpp)
target_compile_features(saveborne-device-enrollment-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-device-enrollment-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-device-enrollment-tests saveborne_rust_core)
target_link_libraries(saveborne-device-enrollment-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
foreach(scenario enroll refuse short artwork)
    add_test(NAME saveborne-device-enrollment-${scenario} COMMAND saveborne-device-enrollment-tests ${scenario})
endforeach()
target_compile_features(saveborne-profile-onboarding-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-profile-onboarding-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-profile-onboarding-tests saveborne_rust_core)
target_link_libraries(saveborne-profile-onboarding-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
foreach(scenario enroll refuse)
    add_test(NAME saveborne-profile-onboarding-${scenario} COMMAND saveborne-profile-onboarding-tests ${scenario})
endforeach()
add_executable(saveborne-recovery-tests recovery_tests.cpp)
add_executable(saveborne-whole-store-restore-tests wiicompiled_restore_tests.cpp)
target_compile_features(saveborne-whole-store-restore-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-whole-store-restore-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-whole-store-restore-tests saveborne_rust_core)
target_link_libraries(saveborne-whole-store-restore-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
foreach(scenario complete interrupted edited refusal writer-start locations)
    add_test(NAME saveborne-whole-store-${scenario} COMMAND saveborne-whole-store-restore-tests ${scenario})
endforeach()
target_compile_features(saveborne-recovery-tests PRIVATE cxx_std_20)
target_compile_options(saveborne-recovery-tests PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-recovery-tests saveborne_rust_core)
target_link_libraries(saveborne-recovery-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization)
foreach(scenario file cemu authentication edited interrupted capacity safety long-path original-key original-settings lichii-title lichii-edited locations location-writer locations-future)
    add_test(NAME saveborne-recovery-${scenario} COMMAND saveborne-recovery-tests ${scenario})
endforeach()

add_executable(saveborne-inspect inspect_main.cpp snapshot_core.h)
if(SAVEBORNE_COPY_LEGACY_RECOVERY_HELPER AND EXISTS "${SAVEBORNE_RECOVERY_HELPER}")
    add_custom_command(TARGET saveborne-inspect POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${SAVEBORNE_RECOVERY_HELPER}" "$<TARGET_FILE_DIR:saveborne-inspect>/rclone.exe")
endif()
target_compile_features(saveborne-inspect PRIVATE cxx_std_20)
target_compile_options(saveborne-inspect PRIVATE /W4 /WX /utf-8)
add_dependencies(saveborne-inspect saveborne_rust_core)
target_link_libraries(saveborne-inspect PRIVATE "${CORE_LIBRARY}" saveborne_windows_locations saveborne_profile_jobs ws2_32 userenv bcrypt ntdll synchronization)

add_executable(SaveborneWin32 WIN32 window_main.cpp snapshot_core.h)
target_compile_features(SaveborneWin32 PRIVATE cxx_std_20)
target_compile_options(SaveborneWin32 PRIVATE /W4 /WX /utf-8)
add_dependencies(SaveborneWin32 saveborne_rust_core)
target_link_libraries(SaveborneWin32 PRIVATE "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization comdlg32)

set(SAVEBORNE_WINUI_SDK_DIR "" CACHE PATH "Optional WinApp CLI SDK projection directory (.winapp)")
if(SAVEBORNE_WINUI_SDK_DIR)
    add_executable(saveborne-background-agent-tests background_agent_tests.cpp background_agent.cpp)
    target_compile_features(saveborne-background-agent-tests PRIVATE cxx_std_20)
    target_compile_options(saveborne-background-agent-tests PRIVATE /W4 /WX /utf-8)
    target_compile_definitions(saveborne-background-agent-tests PRIVATE SAVEBORNE_APP_NOTIFICATIONS=1)
    target_include_directories(saveborne-background-agent-tests SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    add_dependencies(saveborne-background-agent-tests saveborne_rust_core)
    target_link_libraries(saveborne-background-agent-tests PRIVATE saveborne_launcher_job "${CORE_LIBRARY}" ws2_32 userenv bcrypt ntdll synchronization OneCoreUap)
    add_test(NAME saveborne-background-agent COMMAND saveborne-background-agent-tests)
    add_test(NAME saveborne-background-cancellation COMMAND saveborne-background-agent-tests --cancel-only)
    add_executable(saveborne-steam-artwork-tests steam_artwork_tests.cpp)
    add_executable(saveborne-launch-discovery-check launch_discovery_check.cpp)
    add_dependencies(saveborne-launch-discovery-check saveborne_rust_core)
    target_compile_features(saveborne-launch-discovery-check PRIVATE cxx_std_20)
    target_compile_options(saveborne-launch-discovery-check PRIVATE /W4 /WX /utf-8)
    target_include_directories(saveborne-launch-discovery-check SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    target_link_libraries(saveborne-launch-discovery-check PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" WindowsApp ws2_32 userenv bcrypt ntdll synchronization)
    target_compile_features(saveborne-steam-artwork-tests PRIVATE cxx_std_20)
    target_compile_options(saveborne-steam-artwork-tests PRIVATE /W4 /WX /utf-8)
    target_include_directories(saveborne-steam-artwork-tests SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    target_link_libraries(saveborne-steam-artwork-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" WindowsApp ws2_32 userenv synchronization user32)
    add_dependencies(saveborne-steam-artwork-tests saveborne_rust_core)
    add_test(NAME saveborne-steam-artwork COMMAND saveborne-steam-artwork-tests)
    add_executable(saveborne-steam-profile-tests steam_profile_tests.cpp)
    target_compile_features(saveborne-steam-profile-tests PRIVATE cxx_std_20)
    target_compile_options(saveborne-steam-profile-tests PRIVATE /W4 /WX /utf-8)
    target_include_directories(saveborne-steam-profile-tests SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    target_link_libraries(saveborne-steam-profile-tests PRIVATE saveborne_profile_jobs "${CORE_LIBRARY}" WindowsApp ws2_32 userenv synchronization)
    add_dependencies(saveborne-steam-profile-tests saveborne_rust_core)
    add_test(NAME saveborne-steam-profile COMMAND saveborne-steam-profile-tests)
    add_test(NAME saveborne-steam-close-wait COMMAND saveborne-steam-profile-tests --close-only)
    add_test(NAME saveborne-steam-client-policy COMMAND saveborne-steam-profile-tests --policy-only)
    # All linked C++/WinRT objects must use the same restored projections.
    foreach(interop_target saveborne_profile_jobs saveborne_launcher_job)
        target_include_directories(${interop_target} SYSTEM PUBLIC "${SAVEBORNE_WINUI_SDK_DIR}/include")
    endforeach()
    target_compile_definitions(SaveborneLauncher PRIVATE SAVEBORNE_APP_NOTIFICATIONS=1)
    target_include_directories(SaveborneLauncher SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    target_link_libraries(SaveborneLauncher PRIVATE WindowsApp OneCoreUap "${SAVEBORNE_WINUI_SDK_DIR}/lib/x64/Microsoft.WindowsAppRuntime.Bootstrap.lib")
    add_custom_command(TARGET SaveborneLauncher POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${SAVEBORNE_WINUI_SDK_DIR}/bin/x64/Microsoft.WindowsAppRuntime.Bootstrap.dll" "$<TARGET_FILE_DIR:SaveborneLauncher>")
    set(webview_core_default "")
    if(EXISTS "${SAVEBORNE_WINUI_SDK_DIR}/winmds.lock.json")
        file(READ "${SAVEBORNE_WINUI_SDK_DIR}/winmds.lock.json" sdk_projection_lock)
        string(JSON package_count LENGTH "${sdk_projection_lock}" packages)
        math(EXPR package_last "${package_count}-1")
        foreach(index RANGE 0 ${package_last})
            string(JSON package_name GET "${sdk_projection_lock}" packages ${index} name)
            if(package_name STREQUAL "Microsoft.Web.WebView2")
                string(JSON webview_winmd GET "${sdk_projection_lock}" packages ${index} winmds 0)
                file(TO_CMAKE_PATH "${webview_winmd}" webview_winmd)
                get_filename_component(webview_lib "${webview_winmd}" DIRECTORY)
                get_filename_component(webview_package "${webview_lib}" DIRECTORY)
                set(webview_core_default "${webview_package}/runtimes/win-x64/native_uap/Microsoft.Web.WebView2.Core.dll")
            endif()
        endforeach()
    endif()
    set(SAVEBORNE_WEBVIEW2_CORE_DLL "${webview_core_default}" CACHE FILEPATH "WebView2 WinRT bridge matching the restored SDK")
    if(NOT EXISTS "${SAVEBORNE_WEBVIEW2_CORE_DLL}")
        message(FATAL_ERROR "Restore the SDK's Microsoft.Web.WebView2 package and set SAVEBORNE_WEBVIEW2_CORE_DLL to its x64 native_uap bridge DLL.")
    endif()
    if(NOT EXISTS "${SAVEBORNE_WINUI_SDK_DIR}/include/winrt/Microsoft.UI.Xaml.h")
        message(FATAL_ERROR "Restore the Windows App SDK and C++ projections before building WinUI.")
    endif()
    set(SAVEBORNE_WINUI_CONTROLS_PRI "" CACHE FILEPATH "Microsoft.UI.Xaml.Controls.pri from the installed x64 Windows App Runtime 1.8")
    find_program(SAVEBORNE_WINUI_MAKEPRI makepri REQUIRED)
    if(NOT EXISTS "${SAVEBORNE_WINUI_CONTROLS_PRI}")
        message(FATAL_ERROR "Set SAVEBORNE_WINUI_CONTROLS_PRI to the runtime's Microsoft.UI.Xaml.Controls.pri.")
    endif()
    set(winui_resources "${CMAKE_CURRENT_BINARY_DIR}/fluent-resources/resources.pri")
    add_custom_command(
        OUTPUT "${winui_resources}"
        COMMAND "${CMAKE_COMMAND}" -E make_directory "${CMAKE_CURRENT_BINARY_DIR}/fluent-resources"
        COMMAND "${CMAKE_COMMAND}"
            "-DMAKEPRI=${SAVEBORNE_WINUI_MAKEPRI}" "-DCONTROLS_PRI=${SAVEBORNE_WINUI_CONTROLS_PRI}"
            "-DSTAGING=${CMAKE_CURRENT_BINARY_DIR}/fluent-resources/input" "-DOUTPUT=${winui_resources}"
            -P "${CMAKE_CURRENT_SOURCE_DIR}/GenerateWinUIResources.cmake"
        DEPENDS "${SAVEBORNE_WINUI_CONTROLS_PRI}" "${CMAKE_CURRENT_SOURCE_DIR}/GenerateWinUIResources.cmake"
        VERBATIM)
    set(SAVEBORNE_WINUI_OUTPUT_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/fluent" CACHE PATH "WinUI output root; select another folder while a preview is open")
    set(winui_output "${SAVEBORNE_WINUI_OUTPUT_DIRECTORY}/$<CONFIG>")
    # Console-only diagnostics are explicit build targets; GUI probes remain opt-in.
    add_executable(saveborne-google-client-probe EXCLUDE_FROM_ALL google_client_probe.cpp)
    target_compile_features(saveborne-google-client-probe PRIVATE cxx_std_20)
    target_compile_options(saveborne-google-client-probe PRIVATE /W4 /WX /utf-8)
    add_dependencies(saveborne-google-client-probe saveborne_rust_core)
    target_link_libraries(saveborne-google-client-probe PRIVATE saveborne_profile_jobs saveborne_profile_key "${CORE_LIBRARY}" ws2_32 userenv ntdll synchronization WindowsApp)
    if(SAVEBORNE_ENABLE_UI_PROBES)
    add_executable(saveborne-webview-probe webview_probe.cpp)
    add_executable(saveborne-artwork-xaml-probe artwork_xaml_probe.cpp)
    set_target_properties(saveborne-artwork-xaml-probe PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${winui_output}")
    target_compile_features(saveborne-artwork-xaml-probe PRIVATE cxx_std_20)
    target_compile_options(saveborne-artwork-xaml-probe PRIVATE /W4 /WX /utf-8)
    target_include_directories(saveborne-artwork-xaml-probe SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    add_dependencies(saveborne-artwork-xaml-probe saveborne_rust_core)
    target_link_libraries(saveborne-artwork-xaml-probe PRIVATE saveborne_profile_jobs saveborne_profile_key "${CORE_LIBRARY}" ws2_32 userenv ntdll synchronization WindowsApp OneCoreUap user32 "${SAVEBORNE_WINUI_SDK_DIR}/lib/x64/Microsoft.WindowsAppRuntime.Bootstrap.lib")
    endif()
    add_executable(saveborne-artwork-navigation-tests artwork_navigation_tests.cpp)
    add_executable(saveborne-artwork-path-tests artwork_path_tests.cpp)
    target_compile_features(saveborne-artwork-path-tests PRIVATE cxx_std_20)
    target_compile_options(saveborne-artwork-path-tests PRIVATE /W4 /WX /utf-8)
    target_link_libraries(saveborne-artwork-path-tests PRIVATE WindowsApp)
    add_test(NAME artwork-storage-path COMMAND saveborne-artwork-path-tests)
    target_compile_features(saveborne-artwork-navigation-tests PRIVATE cxx_std_20)
    target_compile_options(saveborne-artwork-navigation-tests PRIVATE /W4 /WX /utf-8)
    add_test(NAME artwork-host-navigation COMMAND saveborne-artwork-navigation-tests host-page)
    add_test(NAME artwork-foreign-navigation COMMAND saveborne-artwork-navigation-tests foreign-page)
    add_test(NAME artwork-selection-state COMMAND saveborne-artwork-navigation-tests selection-state)
    if(SAVEBORNE_ENABLE_UI_PROBES)
    set_target_properties(saveborne-webview-probe PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${winui_output}")
    target_compile_features(saveborne-webview-probe PRIVATE cxx_std_20)
    target_compile_options(saveborne-webview-probe PRIVATE /W4 /WX /utf-8)
    target_include_directories(saveborne-webview-probe SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    target_link_libraries(saveborne-webview-probe PRIVATE WindowsApp user32 "${SAVEBORNE_WINUI_SDK_DIR}/lib/x64/Microsoft.WindowsAppRuntime.Bootstrap.lib")
    endif()
    add_custom_target(saveborne_winui_resources
        COMMAND "${CMAKE_COMMAND}" -E make_directory "${winui_output}"
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${winui_resources}" "${winui_output}/resources.pri"
        DEPENDS "${winui_resources}"
        VERBATIM)
    add_executable(SaveborneWinUI WIN32 winui_main.cpp snapshot_core.h tray_icon.cpp app.rc)
    target_compile_definitions(SaveborneWinUI PRIVATE SAVEBORNE_VERSION=L"${SAVEBORNE_VERSION}")
    add_dependencies(SaveborneWinUI SaveborneLauncher SaveborneSteamLauncher)
    add_custom_command(TARGET SaveborneWinUI POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy_if_different "$<TARGET_FILE:SaveborneSteamLauncher>" "$<TARGET_FILE_DIR:SaveborneWinUI>/Saveborne.Steam.exe")
    add_custom_command(TARGET SaveborneWinUI POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy_if_different "$<TARGET_FILE:SaveborneLauncher>" "$<TARGET_FILE_DIR:SaveborneWinUI>/Saveborne.Launcher.exe")
    if(SAVEBORNE_ENABLE_UI_PROBES)
        add_dependencies(saveborne-webview-probe SaveborneWinUI)
    endif()
    if(SAVEBORNE_COPY_LEGACY_RECOVERY_HELPER AND EXISTS "${SAVEBORNE_RECOVERY_HELPER}")
        add_custom_command(TARGET SaveborneWinUI POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${SAVEBORNE_RECOVERY_HELPER}" "$<TARGET_FILE_DIR:SaveborneWinUI>/rclone.exe")
    endif()
    set_target_properties(SaveborneWinUI PROPERTIES OUTPUT_NAME "Saveborne" RUNTIME_OUTPUT_DIRECTORY "${winui_output}")
    target_compile_features(SaveborneWinUI PRIVATE cxx_std_20)
    target_compile_definitions(SaveborneWinUI PRIVATE SAVEBORNE_APP_NOTIFICATIONS=1)
    if(SAVEBORNE_ENABLE_UI_PROBES)
        target_compile_definitions(SaveborneWinUI PRIVATE SAVEBORNE_ENABLE_UI_PROBES=1)
    endif()
    target_compile_options(SaveborneWinUI PRIVATE /Zi)
    target_link_options(SaveborneWinUI PRIVATE /DEBUG:FULL)
    target_compile_options(SaveborneWinUI PRIVATE /W4 /WX /utf-8 /bigobj)
    target_include_directories(SaveborneWinUI SYSTEM PRIVATE "${SAVEBORNE_WINUI_SDK_DIR}/include")
    add_dependencies(SaveborneWinUI saveborne_rust_core saveborne_winui_resources)
    target_link_libraries(SaveborneWinUI PRIVATE "${CORE_LIBRARY}" saveborne_windows_locations saveborne_profile_jobs saveborne_launcher_job ws2_32 userenv bcrypt
        ntdll synchronization dwmapi advapi32 shell32 ole32 comctl32 WindowsApp OneCoreUap
        "${SAVEBORNE_WINUI_SDK_DIR}/lib/x64/Microsoft.WindowsAppRuntime.Bootstrap.lib")
    add_custom_command(TARGET SaveborneWinUI POST_BUILD
        COMMAND "${CMAKE_COMMAND}" -E copy_directory
        "${CMAKE_CURRENT_SOURCE_DIR}/assets" "$<TARGET_FILE_DIR:SaveborneWinUI>/assets"
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different
        "${SAVEBORNE_WINUI_SDK_DIR}/bin/x64/Microsoft.WindowsAppRuntime.Bootstrap.dll"
        "$<TARGET_FILE_DIR:SaveborneWinUI>"
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different
        "${SAVEBORNE_WINUI_SDK_DIR}/bin/x64/WebView2Loader.dll"
        "$<TARGET_FILE_DIR:SaveborneWinUI>"
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different
        "${SAVEBORNE_WEBVIEW2_CORE_DLL}" "$<TARGET_FILE_DIR:SaveborneWinUI>"
        VERBATIM)
endif()
