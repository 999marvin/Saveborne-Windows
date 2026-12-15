#pragma once

#include <cstddef>
#include <cstdint>

struct SaveborneSnapshotInfo {
    std::uint64_t encrypted_bytes;
    std::uint64_t payload_bytes;
    std::uint32_t frame_count;
    std::uint32_t envelope_version;
};

extern "C" std::uint32_t saveborne_inspect_snapshot(
    const wchar_t* encrypted, std::size_t encrypted_length,
    const wchar_t* checksum, std::size_t checksum_length,
    SaveborneSnapshotInfo* output);

extern "C" std::uint32_t saveborne_authenticate_snapshot(
    const wchar_t* encrypted, std::size_t encrypted_length,
    const wchar_t* checksum, std::size_t checksum_length,
    const std::uint8_t* key, std::size_t key_length,
    SaveborneSnapshotInfo* output);

extern "C" std::uint32_t saveborne_preview_snapshot(
    const wchar_t* encrypted, std::size_t encrypted_length,
    const wchar_t* checksum, std::size_t checksum_length,
    const std::uint8_t* key, std::size_t key_length,
    const wchar_t* config, std::size_t config_length,
    std::uint32_t verify_archives,
    wchar_t* output, std::size_t output_capacity);

static_assert(sizeof(wchar_t) == 2);
extern "C" std::uint32_t saveborne_configured_targets(
    const wchar_t* config, std::size_t config_length,
    wchar_t* output, std::size_t output_capacity);
static_assert(sizeof(SaveborneSnapshotInfo) == 24);

extern "C" std::uint32_t saveborne_discover_windows(
    const std::uint8_t* request, std::size_t request_length,
    wchar_t* output, std::size_t output_capacity);
extern "C" std::uint32_t saveborne_retro_rewind_files(
    const std::uint8_t* request, std::size_t request_length,
    wchar_t* output, std::size_t output_capacity);

extern "C" std::uint32_t saveborne_location_search_create(
    const std::uint8_t* roots, std::size_t length, void** output);
extern "C" std::uint32_t saveborne_location_search_step(
    void* handle, std::uint32_t budget, wchar_t* output, std::size_t capacity);
extern "C" void saveborne_location_search_destroy(void* handle);
extern "C" std::uint32_t saveborne_location_catalog_load(
    const wchar_t* path, std::size_t path_length, wchar_t* output, std::size_t capacity);
extern "C" std::uint32_t saveborne_location_catalog_save(
    const wchar_t* path, std::size_t path_length, const std::uint8_t* json, std::size_t length);

extern "C" std::uint32_t saveborne_discover_cemu(
    const wchar_t* root, std::size_t root_length,
    wchar_t* output, std::size_t output_capacity);

extern "C" std::uint32_t saveborne_discover_cemu_with_titles(
    const wchar_t* root, std::size_t root_length,
    const wchar_t* database, std::size_t database_length,
    wchar_t* output, std::size_t output_capacity);
