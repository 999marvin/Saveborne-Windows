#pragma once
namespace saveborne {
enum class CloudSetupStep { loading, device, registration, account, recovery, storage, backup };
// Local settings reads must remain available while unrelated work is busy.
// Mutation handlers enforce their own process/profile concurrency guards.
constexpr CloudSetupStep cloud_setup_step(bool loading,bool profile,bool registration,bool account,bool recovery,bool storage) noexcept {
    if(loading)return CloudSetupStep::loading;
    if(!profile)return CloudSetupStep::device;
    if(!registration)return CloudSetupStep::registration;
    if(!account)return CloudSetupStep::account;
    if(!recovery)return CloudSetupStep::recovery;
    if(!storage)return CloudSetupStep::storage;
    return CloudSetupStep::backup;
}
constexpr bool cloud_local_refresh_available(bool sample,bool legacy_review,bool transfer,bool loading) noexcept {
    return !sample && !legacy_review && !transfer && !loading;
}
}
