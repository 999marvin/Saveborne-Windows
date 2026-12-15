#pragma once
namespace saveborne {
// Never hide the only window without a usable way to bring it back.
constexpr bool close_to_tray(bool normal_profile, bool tray_available, bool quit_requested, bool session_ending) noexcept {
    return normal_profile && tray_available && !quit_requested && !session_ending;
}
}
