#pragma once

#include <string>
#include <vector>

namespace saveborne {
std::vector<std::wstring> installed_application_roots();
std::vector<std::wstring> local_volume_roots();
// Registry hints only; callers append user-selected portable roots. No guessed
// drive, account selection, loginusers read or filesystem traversal here.
std::vector<std::wstring> steam_installation_roots();
// Documented launcher environment overrides only; shared Rust validation verifies
// local paths and library markers. No traversal or environment mutation here.
std::vector<std::wstring> quiver_data_roots();
}
