#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <commdlg.h>

#include "snapshot_core.h"

#include <array>
#include <memory>
#include <mutex>
#include <string>
#include <system_error>
#include <thread>
#include <vector>

namespace {
constexpr int CheckButton = 100;
constexpr UINT CheckFinished = WM_APP + 1;
constexpr wchar_t WindowClass[] = L"SaveborneWin32";

struct CheckResult {
    std::mutex mutex;
    std::vector<wchar_t> preview;
};

struct WindowControls {
    HWND heading{};
    HWND description{};
    HWND key_label{};
    HWND key_edit{};
    HWND button{};
    HWND status{};
    HWND preview{};
    HFONT font{};
    std::shared_ptr<CheckResult> result = std::make_shared<CheckResult>();
};

struct RecoveryInput {
    std::array<wchar_t, 513> text{};
    std::array<std::uint8_t, 512> bytes{};
    std::size_t length{};
    bool supplied{};

    ~RecoveryInput() {
        SecureZeroMemory(text.data(), sizeof(text));
        SecureZeroMemory(bytes.data(), sizeof(bytes));
    }

    void read_from(HWND edit) {
        const auto count = GetWindowTextW(edit, text.data(), static_cast<int>(text.size()));
        supplied = count > 0;
        // V5 ignores non-ASCII characters when normalizing a displayed key.
        for (int index = 0; index < count; ++index) {
            const auto code = text[static_cast<std::size_t>(index)];
            if (code <= 0x7f) bytes[length++] = static_cast<std::uint8_t>(code);
        }
        SecureZeroMemory(text.data(), sizeof(text));
        SetWindowTextW(edit, L"");
        SendMessageW(edit, EM_EMPTYUNDOBUFFER, 0, 0);
    }
};

std::wstring choose_file(HWND parent, const wchar_t* title, const wchar_t* filter) {
    std::vector<wchar_t> path(32768);
    OPENFILENAMEW dialog{};
    dialog.lStructSize = sizeof(dialog);
    dialog.hwndOwner = parent;
    dialog.lpstrTitle = title;
    dialog.lpstrFilter = filter;
    dialog.lpstrFile = path.data();
    dialog.nMaxFile = static_cast<DWORD>(path.size());
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    return GetOpenFileNameW(&dialog) ? std::wstring(path.data()) : std::wstring();
}

void check_backup(HWND window, const WindowControls& controls) {
    auto encrypted = choose_file(window, L"Choose encrypted snapshot",
                                 L"Encrypted backup (*.enc)\0*.enc\0\0");
    if (encrypted.empty()) return;
    auto checksum = choose_file(window, L"Choose matching SHA-256 checksum",
                                L"Backup checksum (*.enc.sha256)\0*.enc.sha256\0\0");
    if (checksum.empty()) return;
    try {
        const auto key = std::make_shared<RecoveryInput>();
        key->read_from(controls.key_edit);
        EnableWindow(controls.button, FALSE);
        EnableWindow(controls.key_edit, FALSE);
        SetWindowTextW(controls.preview, L"");
        SetWindowTextW(controls.status, key->supplied
            ? L"Checking checksum and authenticating backup…"
            : L"Checking checksum and file structure…");
        std::thread([window, encrypted = std::move(encrypted), checksum = std::move(checksum),
                     key, result = controls.result] {
            SaveborneSnapshotInfo info{};
            auto code = 6u;
            if (key->supplied) {
                try {
                    std::vector<wchar_t> text(16384);
                    code = key->length == 0 ? 7u : saveborne_preview_snapshot(
                    encrypted.data(), encrypted.size(), checksum.data(), checksum.size(),
                    key->bytes.data(), key->length, nullptr, 0, 0, text.data(), text.size());
                    if (code == 0) {
                        const std::scoped_lock lock(result->mutex);
                        result->preview = std::move(text);
                    }
                } catch (const std::exception&) {
                    code = 6u;
                }
            } else {
                code = saveborne_inspect_snapshot(encrypted.data(), encrypted.size(),
                                               checksum.data(), checksum.size(), &info);
            }
            const auto frames = static_cast<LPARAM>(info.frame_count);
            PostMessageW(window, CheckFinished, code, key->supplied ? -1 : frames);
        }).detach();
    } catch (const std::exception&) {
        SetWindowTextW(controls.status, L"Couldn't start the backup check. Try again.");
        EnableWindow(controls.button, TRUE);
        EnableWindow(controls.key_edit, TRUE);
    }
}

const wchar_t* failure_message(WPARAM code) {
    switch (code) {
        case 1: return L"Couldn't read one of the selected files.";
        case 2: return L"The checksum file doesn't contain a valid SHA-256 value.";
        case 3: return L"The selected files don't match. Choose the checksum from the same backup.";
        case 4: return L"This encrypted backup format isn't supported by this preview.";
        case 5: return L"The encrypted backup file has an invalid or incomplete structure.";
        case 7: return L"Enter a recovery key containing 64 hexadecimal digits.";
        case 8: return L"The checksum matches, but the backup could not be authenticated with this key.";
        case 9: return L"The backup authenticated, but its archive structure is invalid.";
        case 10: return L"The backup authenticated, but its list of saved games is invalid.";
        default: return L"The backup check could not be completed.";
    }
}

void layout(HWND window, WindowControls& controls) {
    const auto dpi = static_cast<int>(GetDpiForWindow(window));
    const auto scale = [dpi](int pixels) { return MulDiv(pixels, dpi, 96); };
    RECT client{};
    GetClientRect(window, &client);
    const int width = static_cast<int>(client.right) - 2 * scale(24);
    if (width <= 0) return;
    MoveWindow(controls.heading, scale(24), scale(24), width, scale(28), TRUE);
    MoveWindow(controls.description, scale(24), scale(56), width, scale(48), TRUE);
    MoveWindow(controls.key_label, scale(24), scale(110), width, scale(22), TRUE);
    MoveWindow(controls.key_edit, scale(24), scale(134), width, scale(25), TRUE);
    MoveWindow(controls.button, scale(24), scale(176), scale(175), scale(34), TRUE);
    MoveWindow(controls.status, scale(24), scale(222), width, scale(42), TRUE);
    MoveWindow(controls.preview, scale(24), scale(270), width,
               static_cast<int>(client.bottom) - scale(294), TRUE);
    NONCLIENTMETRICSW metrics{sizeof(metrics)};
    if (SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, sizeof(metrics), &metrics, 0, dpi)) {
        if (const auto font = CreateFontIndirectW(&metrics.lfMessageFont)) {
            for (const auto control : {controls.heading, controls.description, controls.key_label,
                                       controls.key_edit, controls.button, controls.status, controls.preview}) {
                SendMessageW(control, WM_SETFONT, reinterpret_cast<WPARAM>(font), TRUE);
            }
            if (controls.font) DeleteObject(controls.font);
            controls.font = font;
        }
    }
}

LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM wparam, LPARAM lparam) {
    auto* controls = reinterpret_cast<WindowControls*>(GetWindowLongPtrW(window, GWLP_USERDATA));
    if (message == WM_NCCREATE) {
        const auto* creation = reinterpret_cast<const CREATESTRUCTW*>(lparam);
        controls = static_cast<WindowControls*>(creation->lpCreateParams);
        SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(controls));
    }
    switch (message) {
        case WM_CREATE:
            controls->heading = CreateWindowW(L"STATIC", L"Check a local backup", WS_CHILD | WS_VISIBLE,
                0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            controls->description = CreateWindowW(L"STATIC",
                L"Choose an encrypted snapshot and its checksum. Enter the original key to authenticate the contents in memory. This preview never applies saves.",
                WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            controls->key_label = CreateWindowW(L"STATIC", L"&Recovery key (optional)", WS_CHILD | WS_VISIBLE,
                0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            controls->key_edit = CreateWindowExW(WS_EX_CLIENTEDGE, L"EDIT", L"",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_PASSWORD | ES_AUTOHSCROLL,
                0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            controls->button = CreateWindowW(L"BUTTON", L"&Choose backup…",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON, 0, 0, 0, 0, window,
                reinterpret_cast<HMENU>(static_cast<UINT_PTR>(CheckButton)), nullptr, nullptr);
            controls->status = CreateWindowW(L"STATIC", L"Choose a backup to begin.", WS_CHILD | WS_VISIBLE,
                0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            controls->preview = CreateWindowExW(WS_EX_CLIENTEDGE, L"EDIT", L"",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL,
                0, 0, 0, 0, window, nullptr, nullptr, nullptr);
            if (!controls->heading || !controls->description || !controls->key_label
                || !controls->key_edit || !controls->button || !controls->status || !controls->preview) return -1;
            SendMessageW(controls->key_edit, EM_SETLIMITTEXT, 512, 0);
            layout(window, *controls);
            return 0;
        case WM_DPICHANGED: {
            const auto* rect = reinterpret_cast<const RECT*>(lparam);
            SetWindowPos(window, nullptr, rect->left, rect->top, rect->right - rect->left,
                         rect->bottom - rect->top, SWP_NOZORDER | SWP_NOACTIVATE);
            layout(window, *controls);
            return 0;
        }
        case WM_SIZE:
            if (controls && controls->font) layout(window, *controls);
            return 0;
        case WM_COMMAND:
            if (LOWORD(wparam) == CheckButton && IsWindowEnabled(controls->button)) {
                check_backup(window, *controls);
                return 0;
            }
            break;
        case CheckFinished:
            if (wparam != 0) {
                SetWindowTextW(controls->status, failure_message(wparam));
            } else if (lparam < 0) {
                const std::scoped_lock lock(controls->result->mutex);
                SetWindowTextW(controls->status, L"Recovery key verified. Snapshot contents are shown below.");
                SetWindowTextW(controls->preview, controls->result->preview.data());
                controls->result->preview.clear();
            } else {
                SetWindowTextW(controls->status,
                    (L"Checksum and encrypted file structure verified. Frames: " + std::to_wstring(lparam)).c_str());
            }
            EnableWindow(controls->button, TRUE);
            EnableWindow(controls->key_edit, TRUE);
            SetFocus(controls->button);
            return 0;
        case WM_DESTROY:
            if (controls->font) DeleteObject(controls->font);
            PostQuitMessage(0);
            return 0;
    }
    return DefWindowProcW(window, message, wparam, lparam);
}
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    WNDCLASSW type{};
    type.hInstance = instance;
    type.lpfnWndProc = window_proc;
    type.lpszClassName = WindowClass;
    type.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
    type.hbrBackground = reinterpret_cast<HBRUSH>(static_cast<INT_PTR>(COLOR_WINDOW + 1));
    if (!RegisterClassW(&type)) return 1;
    WindowControls controls;
    const auto window = CreateWindowW(WindowClass, L"Saveborne — Windows preview",
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, CW_USEDEFAULT, CW_USEDEFAULT,
        MulDiv(560, static_cast<int>(GetDpiForSystem()), 96),
        MulDiv(535, static_cast<int>(GetDpiForSystem()), 96),
        nullptr, nullptr, instance, &controls);
    if (!window) return 1;
    ShowWindow(window, show);
    SetFocus(controls.button);
    MSG message{};
    BOOL result;
    while ((result = GetMessageW(&message, nullptr, 0, 0)) > 0) {
        if (!IsDialogMessageW(window, &message)) {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    return result < 0 ? 1 : static_cast<int>(message.wParam);
}
