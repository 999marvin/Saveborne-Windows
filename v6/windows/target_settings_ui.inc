// Explicit profile metadata editing. All persistence runs off the UI thread.
static std::wstring target_settings_error(std::uint32_t code) {
    switch(code) {
    case 5:return L"Settings changed while this form was open. Try the game action again to load the latest version. Your edit did not overwrite them.";
    case 6:return L"This game has an active or pending session. Finish it, or use Launch setup to review an interrupted check or transfer, then remove the entry.";
    case 90:return L"Check the target name, emulator, save type and path. The settings edit was not saved.";
    case 91:return L"Choose an ordinary local save file or folder of the selected type. Drive roots, the whole home folder, redirected paths and overlap with Saveborne's protected profile are not allowed.";
    case 92:return L"This save location or game identity is already registered. Open the existing library entry to change it. Its identity and backup history were kept.";
    case 93:return L"This custom target no longer exists. Refresh the library to load the current entries.";
    default:return profile_job_error(code);
    }
}
