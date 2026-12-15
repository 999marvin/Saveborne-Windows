#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
// The Win32 macro collides with C++/WinRT animation method declarations.
#undef GetCurrentTime
#include <dwmapi.h>
#include <appmodel.h>
#include <shlobj.h>
#include <shellapi.h>
#include <MddBootstrap.h>
#include <microsoft.ui.xaml.window.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Windowing.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Provider.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Documents.h>
#include <winrt/Microsoft.Web.WebView2.Core.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Microsoft.UI.Xaml.Media.Animation.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>
#include <winrt/Microsoft.Windows.Storage.Pickers.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.ApplicationModel.DataTransfer.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.Storage.FileProperties.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Text.h>
#include "first_save_refresh.h"
#include <winrt/Windows.UI.ViewManagement.h>
#include <winrt/Windows.UI.Xaml.Interop.h>

#include "snapshot_core.h"
#include "windows_fs_safety.h"
#include "location_inventory.h"
#include "profile_jobs.h"
#include "launcher_job.h"
#include "live_transfer.h"
#include "background_agent.h"
#include "background_queue.h"
#include "main_instance.h"
#include "runtime_locator.h"
#include "steam_launcher.h"
#include "launch_status.h"
#include "profile_store.h"
#include "artwork_navigation.h"
#include "cloud_setup_state.h"
#include "diagnostic_log.h"
#include "window_layout.h"
#include "crash_watch.h"
#include "native_notifications.h"
#include "game_session.h"
#include "tray_icon.h"
#include "resident_mode.h"
#include "launch_host_state.h"
#include "updates.h"
#include "backup_time.h"
#include "first_cloud_save.h"

#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <deque>
#include <fstream>
#include <functional>
#include <algorithm>
#include <memory>
#include <mutex>
#include <map>
#include <set>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

namespace {
using namespace winrt;
using namespace Microsoft::UI::Xaml;
using namespace Microsoft::UI::Xaml::Controls;

enum class TargetReadMode { Configuration, Cemu, Windows };
enum class WorkspaceState { Checking, MissingProfile, Ready, ConfigurationReview, Unavailable, Demo };

struct LibraryGame {
    std::wstring id, name, emulator, status, detail;
    std::wstring path,kind;
    std::wstring title_id,platform,last_backup,artwork,last_backup_id;
    bool enabled=false;
    double crop_x=0.5,crop_y=0.5;
    unsigned severity=0;
    std::optional<saveborne::TransferMeter> transfer;
    std::wstring display_emulator;
    std::wstring rom_path;
    bool has_save=true;
    // Set on a picker copy only. Never change the library or launch identity.
    std::wstring review_channel,review_route;
    std::wstring steam_recovery_route;
    double steam_conflict_sequence=0;
    unsigned cached_cloud_versions=0;
    std::wstring cloud_caption;
    bool conflicting_versions=false;
    bool launch_setup_needed=false;
    const std::wstring& review_id() const { return review_channel.empty()?id:review_channel; }
    bool can_review_channel() const {
        return !has_save && !rom_path.empty() && emulator==L"Dolphin" && title_id.size()==6
            && id.starts_with(L"dolphin-wii:00010000") && id.size()==28;
    }
    const std::wstring& runtime_label() const { return display_emulator.empty()?emulator:display_emulator; }
};

std::wstring known_folder(REFKNOWNFOLDERID id) {
    PWSTR value{};
    check_hresult(SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, nullptr, &value));
    std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> storage(value, CoTaskMemFree);
    return std::wstring(storage.get());
}

struct RecoveryKey {
    std::array<std::uint8_t, 512> bytes{};
    std::size_t length{};
    bool supplied{};
    bool too_long{};
    ~RecoveryKey() { SecureZeroMemory(bytes.data(), sizeof(bytes)); }
};

std::wstring failure_message(std::uint32_t code) {
    switch (code) {
        case 1: return L"Couldn't read one of the selected files.";
        case 2: return L"The checksum file doesn't contain a valid SHA-256 value.";
        case 3: return L"These files don't match. Choose the checksum from the same backup.";
        case 4: return L"This preview doesn't support the selected backup format.";
        case 5: return L"The encrypted backup file has an invalid or incomplete structure.";
        case 7: return L"Enter a recovery key containing 64 hexadecimal digits.";
        case 8: return L"The checksum matches, but the backup could not be authenticated with this key.";
        case 9: return L"The backup authenticated, but its archive structure is invalid.";
        case 10: return L"The backup authenticated, but its list of saved games is invalid.";
        case 11: return L"Couldn't read the selected legacy settings. Select the config.json from the legacy device protocol.";
        case 12: return L"An embedded save archive does not match the backup manifest.";
        case 13: return L"An embedded save has an invalid or unsupported Windows file layout.";
        default: return L"The backup check could not be completed.";
    }
}

TextBlock label(const wchar_t* text, double size) {
    TextBlock block;
    block.Text(text);
    block.FontSize(size);
    block.TextWrapping(TextWrapping::WrapWholeWords);
    return block;
}

Media::SolidColorBrush surface(std::uint8_t red, std::uint8_t green, std::uint8_t blue) {
    return Media::SolidColorBrush(Windows::UI::ColorHelper::FromArgb(255, red, green, blue));
}

// The public demo uses the same empty-cover placeholder as an uncached game.
Media::Imaging::BitmapImage game_cover(std::size_t) { return nullptr; }

std::wstring windows_release() {
    constexpr auto location = L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    wchar_t build[32]{};
    DWORD size = sizeof(build);
    if (RegGetValueW(HKEY_LOCAL_MACHINE, location, L"CurrentBuildNumber", RRF_RT_REG_SZ,
            nullptr, build, &size) != ERROR_SUCCESS) return L"Windows · Local";
    const auto number = wcstoul(build, nullptr, 10);
    std::wstring name = number >= 22000 ? L"Windows 11" : L"Windows 10";
    wchar_t release[64]{};
    size = sizeof(release);
    if (RegGetValueW(HKEY_LOCAL_MACHINE, location, L"DisplayVersion", RRF_RT_REG_SZ,
            nullptr, release, &size) == ERROR_SUCCESS && release[0]) {
        name += L" · ";
        name += release;
    }
    return name;
}

struct App : ApplicationT<App, Markup::IXamlMetadataProvider> {
    Markup::IXamlType GetXamlType(Windows::UI::Xaml::Interop::TypeName const& name) {
        return metadata_.GetXamlType(name);
    }
    Markup::IXamlType GetXamlType(hstring const& name) { return metadata_.GetXamlType(name); }
    com_array<Markup::XmlnsDefinition> GetXmlnsDefinitions() { return metadata_.GetXmlnsDefinitions(); }

    static inline bool demo_mode{};
    static inline bool start_in_tray{};
    static inline std::optional<saveborne::ReviewId> pending_review;
    static inline ULONGLONG review_requested_at{};
    static inline std::wstring initial_config;
    static inline std::wstring initial_profile;
    static inline bool isolated_fixture{};
    static inline bool cloud_setup_probe{};
    static inline bool navigation_probe{};
    static inline bool first_save_recovery_probe{};
    static inline bool device_setup_probe{};
    #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    static inline bool update_probe{};
    static inline bool artwork_lookup_probe{};
    unsigned artwork_probe_mode_=0;std::map<std::wstring,unsigned> artwork_probe_calls_;
    #endif
    static inline std::wstring fixture_snapshot;
    #include "dialogs_ui.inc"
    #include "profile_ui.inc"
    #include "target_settings_ui.inc"
    #include "cloud_vault_picker_ui.inc"
    #include "cloud_ui.inc"
    #include "smart_sync_ui.inc"
    #include "devices_ui.inc"
    #include "device_enrollment_ui.inc"
    #include "game_actions_ui.inc"
    #include "launch_ui.inc"
    #include "background_ui.inc"
    #include "artwork_ui.inc"
    #include "drive_recovery_ui.inc"
    #include "tray_ui.inc"
    #include "updates_ui.inc"
    #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
    #include "interaction_ui_probe.inc"
    #include "updates_ui_probe.inc"
    #endif

    void OnLaunched(LaunchActivatedEventArgs const&) {
        UnhandledException([this](auto const&, const UnhandledExceptionEventArgs& error) {
            saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::xaml_failure,static_cast<unsigned>(error.Exception().value));
            startup_error = error.Exception().value;
            error.Handled(true);
            Exit();
        });
        try {
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            if(update_probe){probe_updates();return;}
            #endif
            if(first_save_recovery_probe){probe_first_save_recovery();return;}
            if(navigation_probe){probe_navigation();return;}
            if(cloud_setup_probe){probe_cloud_setup();return;}
            build_window();
        } catch (const hresult_error& error) {
            saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::xaml_failure,static_cast<unsigned>(error.code().value));
            startup_error = error.code().value;
            Exit();
        }
    }

    fire_and_forget probe_cloud_setup(){
        const auto lifetime=get_strong();std::filesystem::path fixture;bool owns_fixture=false;int stage=1;
        try{
            GUID id{};check_hresult(CoCreateGuid(&id));wchar_t text[40]{};if(!StringFromGUID2(id,text,40))throw_hresult(E_FAIL);
            const auto temp=std::filesystem::absolute(std::filesystem::temp_directory_path());fixture=temp/(L"saveborne-cloud-ui-fixture-"+std::wstring(text));
            if(!std::filesystem::create_directory(fixture))throw_hresult(E_FAIL);
            owns_fixture=true;
            stage=2;
            // Let the real profile helper create its private child directory;
            // the temporary parent deliberately retains ordinary inherited ACLs.
            const auto profile=fixture/L"Profile";initial_profile=profile.wstring();profile_mode_=true;
            if(const auto created=saveborne::create_profile(profile);created.code){startup_error=1000+created.code;throw_hresult(E_FAIL);}
            stage=3;
            Resources().MergedDictionaries().Append(XamlControlsResources());
            auto page=build_cloud(false);window_=Window();window_.Content(page);profile_job_busy_=true;
            stage=4;
            co_await refresh_cloud_settings();
            stage=5;
            if(!cloud_profile_open_)throw_hresult(E_FAIL);
            stage=6;if(cloud_loading_ || !profile_job_busy_)throw_hresult(E_FAIL);
            stage=7;if(!cloud_sign_in_.IsEnabled() || !cloud_refresh_.IsEnabled() || cloud_history_.IsEnabled())throw_hresult(E_FAIL);
            if(!cloud_budget_note_ || !cloud_budget_change_ || cloud_budget_change_.IsEnabled())throw_hresult(E_FAIL);
            cloud_route_rows_=Windows::Data::Json::JsonArray::Parse(L"[{\"id\":\"fixture-route\",\"matches_current_key\":false,\"storage_budget_bytes\":1073741824}]");
            cloud_routes_.Items().Append(box_value(L"Synthetic vault"));cloud_routes_.SelectedIndex(0);update_cloud_controls();
            stage=9;if(!cloud_budget_change_.IsEnabled() || cloud_budget_note_.Text()!=L"Upload budget: 1 GiB")throw_hresult(E_FAIL);
            cloud_budget_usage_route_=L"fixture-route";cloud_budget_used_bytes_=536870912;cloud_quota_bar_.Value(25);cloud_progress_.Value(75);update_cloud_controls();
            stage=10;if(cloud_budget_bar_.Value()!=50 || cloud_quota_bar_.Value()!=25 || cloud_progress_.Value()!=75 || cloud_budget_bar_==cloud_quota_bar_ || cloud_budget_bar_==cloud_progress_)throw_hresult(E_FAIL);
            stage=11;if(saveborne::storage_size(621568)!=L"607.0 KiB" || saveborne::storage_size(1100000)!=L"1.0 MiB" || saveborne::storage_size(0)!=L"0 B")throw_hresult(E_FAIL);
            stage=12;cloud_budget_used_bytes_=621568;update_cloud_controls();if(cloud_budget_used_.Text()!=L"607.0 KiB used")throw_hresult(E_FAIL);
            stage=13;const auto sections=page.Content().as<StackPanel>().Children().GetAt(4).as<StackPanel>();if(sections.Children().Size()!=3)throw_hresult(E_FAIL);for(const auto& section:sections.Children())if(section.Visibility()!=Visibility::Visible)throw_hresult(E_FAIL);
            cloud_route_rows_.GetObjectAt(0).Insert(L"storage_budget_bytes",Windows::Data::Json::JsonValue::CreateNullValue());update_cloud_controls();
            stage=14;if(cloud_budget_note_.Text()!=L"Upload budget: no limit")throw_hresult(E_FAIL);
            const auto prior_workspace=workspace_state_;workspace_state_=WorkspaceState::Ready;
            LibraryGame synthetic;synthetic.id=L"dolphin:syncfixture";synthetic.name=L"Synthetic game";synthetic.enabled=true;
            const auto sync_item=game_menu(synthetic).Items().GetAt(0).as<MenuFlyoutItem>();
            stage=15;if(sync_item.Text()!=L"Synchronize now" || !sync_item.IsEnabled())throw_hresult(E_FAIL);
            stage=16;bool play=false,setup=false;const auto launch_menu=game_menu(synthetic);for(const auto& entry:launch_menu.Items())if(const auto action=entry.try_as<MenuFlyoutItem>()){play|=action.Text()==L"Play with cloud sync";setup|=action.Text()==L"Launch setup…";}if(!play || !setup)throw_hresult(E_FAIL);
            stage=17;saveborne::GameCommand argument_fixture;argument_fixture.executable=L"saveborne.exe";argument_fixture.arguments={L"",L"with spaces",L"a\\\"b",L"C:\\save\\"};const auto line=saveborne::game_command_line(argument_fixture);saveborne::GameCommand empty_command;empty_command.executable=argument_fixture.executable;const auto prefix=saveborne::game_command_line(empty_command);const auto parsed=parse_game_arguments(line.substr(prefix.size()+1));if(parsed.Size()!=argument_fixture.arguments.size())throw_hresult(E_FAIL);for(unsigned i=0;i<parsed.Size();++i)if(parsed.GetStringAt(i)!=argument_fixture.arguments[i])throw_hresult(E_FAIL);
            workspace_state_=prior_workspace;
            stage=8;
            for(const float width:{720.0f,1280.0f,1920.0f}){page.Measure({width,900});page.Arrange({0,0,width,900});page.UpdateLayout();if(width>1100 && page.Content().as<FrameworkElement>().ActualWidth()<width-24)throw_hresult(E_FAIL);}
            startup_error=0;
        }catch(hresult_error const& error){if(!startup_error)startup_error=error.code()==E_FAIL?100+stage:error.code().value;}catch(...){startup_error=ERROR_GEN_FAILURE;}
        try{
            // Only the exclusively created synthetic profile is eligible for cleanup.
            const auto temp=std::filesystem::canonical(std::filesystem::temp_directory_path());
            const auto attributes=GetFileAttributesW(fixture.c_str());
            if(owns_fixture && attributes!=INVALID_FILE_ATTRIBUTES && !(attributes&FILE_ATTRIBUTE_REPARSE_POINT) && std::filesystem::canonical(fixture)==temp/fixture.filename() && fixture.filename().wstring().starts_with(L"saveborne-cloud-ui-fixture-"))std::filesystem::remove_all(fixture);
        }catch(...){if(!startup_error)startup_error=ERROR_GEN_FAILURE;}
        Exit();
    }

    fire_and_forget probe_first_save_recovery(){
        const auto lifetime=get_strong();
        try{
            const auto root=std::filesystem::path(initial_profile).parent_path();
            if(!isolated_fixture || !root.filename().wstring().starts_with(L"saveborne-recovery-test-") || std::filesystem::canonical(root).parent_path()!=std::filesystem::canonical(std::filesystem::temp_directory_path()))throw_hresult(E_INVALIDARG);
            const auto relative=std::filesystem::path(fixture_snapshot).lexically_relative(root);if(relative.empty() || relative.is_absolute() || std::any_of(relative.begin(),relative.end(),[](auto const& component){return component==L"..";}))throw_hresult(E_INVALIDARG);
            profile_mode_=true;build_window();workspace_state_=WorkspaceState::Ready;
            RECT left{};bool found=false;std::pair<RECT*,bool*> monitor{&left,&found};EnumDisplayMonitors(nullptr,nullptr,[](HMONITOR,HDC,LPRECT rectangle,LPARAM data)->BOOL{auto& selected=*reinterpret_cast<std::pair<RECT*,bool*>*>(data);if(!*selected.second || rectangle->left<selected.first->left){*selected.first=*rectangle;*selected.second=true;}return TRUE;},reinterpret_cast<LPARAM>(&monitor));if(!found)throw_hresult(E_FAIL);
            const auto test_window=window_.AppWindow();test_window.Title(L"Saveborne · First-save recovery fixture");test_window.MoveAndResize({left.left+24,left.top+24,1100,800});test_window.Show(false);
            const apartment_context ui;co_await resume_after(std::chrono::milliseconds(100));co_await ui;
            LibraryGame game;game.id=L"custom:fixture";game.name=L"Synthetic first-save game";game.has_save=false;
            auto review=Windows::Data::Json::JsonObject::Parse(L"{\"target_id\":\"custom:fixture\",\"offset\":0,\"total\":1,\"versions\":[{\"revision_id\":\"1111111111111111111111111111111111111111111111111111111111111111\",\"created_at\":\"2026-12-08T12:00:00Z\",\"encrypted_bytes\":1024,\"current_branch\":true,\"this_device\":false}],\"expected_heads\":{}}");
            auto picker=cloud_version_picker(game,review);if(picker.dialog.IsPrimaryButtonEnabled() || picker.local.IsEnabled() || picker.dialog.DefaultButton()!=ContentDialogButton::Close)throw_hresult(E_FAIL);
            const auto selecting=picker.dialog.ShowAsync();
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            wchar_t automatic[2]{};const bool autorun=GetEnvironmentVariableW(L"SAVEBORNE_RECOVERY_UI_AUTORUN",automatic,2)==1 && automatic[0]==L'1';
            if(autorun){startup_error=470;co_await resume_after(std::chrono::milliseconds(80));co_await ui;picker.choices.SelectedIndex(0);fixture_invoke(picker.dialog,std::wstring(picker.dialog.PrimaryButtonText()));}
            #endif
            if(co_await selecting!=ContentDialogResult::Primary || picker.choices.SelectedIndex()!=0)throw_hresult(E_FAIL);
            start_drive_recovery(true,std::filesystem::path(fixture_snapshot),game.id);
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            if(autorun){co_await probe_recovery_destinations(root);startup_error=0;prepare_window_close();window_.Close();Exit();}
            #endif
        }catch(hresult_error const& error){if(!startup_error)startup_error=error.code().value;Exit();}catch(...){if(!startup_error)startup_error=ERROR_GEN_FAILURE;Exit();}
    }
    fire_and_forget probe_navigation(){
        #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
        wchar_t artwork_only[2]{};artwork_lookup_probe=GetEnvironmentVariableW(L"SAVEBORNE_ARTWORK_LOOKUP_UI_ONLY",artwork_only,2)==1 && artwork_only[0]==L'1';
        #endif
        const auto lifetime=get_strong();std::filesystem::path fixture;bool owns_fixture=false;int stage=1;
        try{
            GUID id{};check_hresult(CoCreateGuid(&id));wchar_t text[40]{};if(!StringFromGUID2(id,text,40))throw_hresult(E_FAIL);
            fixture=std::filesystem::absolute(std::filesystem::temp_directory_path())/(L"saveborne-navigation-fixture-"+std::wstring(text));
            if(!std::filesystem::create_directory(fixture))throw_hresult(E_FAIL);owns_fixture=true;
            initial_profile=(fixture/L"Profile").wstring();profile_mode_=true;
            if(saveborne::create_profile(initial_profile).code)throw_hresult(E_FAIL);
            if(!saveborne::diagnostic_log.open(fixture/L"Diagnostics"))throw_hresult(E_FAIL);
            stage=2;build_window();const auto host=navigation_.Content().as<Grid>();
            if(host.Children().Size()!=6)throw_hresult(E_FAIL);
            HWND native{};check_hresult(window_.as<::IWindowNative>()->get_WindowHandle(&native));MINMAXINFO minimum{};SendMessageW(native,WM_GETMINMAXINFO,0,reinterpret_cast<LPARAM>(&minimum));if(minimum.ptMinTrackSize.x<100 || minimum.ptMinTrackSize.y<100)throw_hresult(E_FAIL);
            stage=3;const apartment_context ui;
            // Explicitly authorized fixture session: keep its own window on the
            // leftmost monitor; never move or activate another application.
            RECT left{};bool found=false;std::pair<RECT*,bool*> monitor{&left,&found};EnumDisplayMonitors(nullptr,nullptr,[](HMONITOR,HDC,LPRECT rectangle,LPARAM data)->BOOL{auto& selected=*reinterpret_cast<std::pair<RECT*,bool*>*>(data);if(!*selected.second || rectangle->left<selected.first->left){*selected.first=*rectangle;*selected.second=true;}return TRUE;},reinterpret_cast<LPARAM>(&monitor));
            const auto test_window=window_.AppWindow();test_window.Title(L"Saveborne · Synthetic dialog test");test_window.Move({left.left+16,left.top+16});test_window.Show(false);
            co_await resume_after(std::chrono::milliseconds(30));co_await ui;
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            if(artwork_lookup_probe){co_await probe_artwork_followup(stage);}else
            #endif
            {
            const Windows::Foundation::Size sizes[]{{640,480},{960,540},{1280,720},{1920,1080}};
            for(const auto size:sizes)for(unsigned index=0;index<6;++index){
                navigation_.SelectedItem(index<5?navigation_.MenuItems().GetAt(index):navigation_.FooterMenuItems().GetAt(0));
                const auto dpi=GetDpiForWindow(native);test_window.ResizeClient({(std::min)(MulDiv(static_cast<int>(size.Width),dpi?dpi:96,96),static_cast<int>(left.right-left.left-48)),(std::min)(MulDiv(static_cast<int>(size.Height),dpi?dpi:96,96),static_cast<int>(left.bottom-left.top-80))});
                co_await resume_after(std::chrono::milliseconds(30));co_await ui;navigation_.UpdateLayout();
                stage=31;if(navigation_.Content()!=host || host.Children().Size()!=6)throw_hresult(E_FAIL);
                stage=32;for(unsigned child=0;child<6;++child)if(host.Children().GetAt(child).Visibility()!=(child==index?Visibility::Visible:Visibility::Collapsed))throw_hresult(E_FAIL);
                if(index==0){const auto library=host.Children().GetAt(0).as<Grid>();const auto workspace=library.Children().GetAt(1).as<Grid>();const auto details=workspace.Children().GetAt(1).as<ScrollViewer>();stage=33;if(library.ActualWidth()<1 || library_search_.ActualWidth()>library.ActualWidth())throw_hresult(E_FAIL);stage=34;if(details.ActualHeight()>workspace.ActualHeight()+1)throw_hresult(E_FAIL);stage=35;if(workspace.ActualWidth()<760 && Grid::GetRow(details)!=1)throw_hresult(E_FAIL);}
                co_await resume_after(std::chrono::milliseconds(1));co_await ui;
            }
            stage=36;MenuFlyout add{nullptr};for(const auto& command:target_commands_.PrimaryCommands())if(const auto button=command.try_as<AppBarButton>();button && button.Label()==L"Add save location…")add=button.Flyout().as<MenuFlyout>();if(!add)throw_hresult(E_FAIL);if(add.Items().Size()!=4 || add.Items().GetAt(0).as<MenuFlyoutItem>().Text()!=L"Save folder…" || add.Items().GetAt(1).as<MenuFlyoutItem>().Text()!=L"Save file…")throw_hresult(E_FAIL);
            stage=37;LibraryGame sample;sample.name=L"Fixture";sample.emulator=L"WiiCompiled";sample.status=L"Synthetic error";sample.severity=2;TextBlock subtitle;paint_game_subtitle(subtitle,sample);if(subtitle.Inlines().Size()!=2 || subtitle.Inlines().GetAt(0).as<Documents::Run>().Text()!=L"WiiCompiled · " || subtitle.Foreground().as<Media::SolidColorBrush>().Color()!=game_status_brush(0).Color() || subtitle.Inlines().GetAt(1).as<Documents::Run>().Foreground().as<Media::SolidColorBrush>().Color()!=game_status_brush(2).Color())throw_hresult(E_FAIL);bool removal=false,steam=false;const auto actions=game_menu(sample);for(const auto& item:actions.Items())if(const auto action=item.try_as<MenuFlyoutItem>()){removal|=action.Text()==L"Remove from library…";steam|=action.Text()==L"Add to Steam…";}if(!removal || !steam)throw_hresult(E_FAIL);const auto close=steam_close_prompt();if(close.PrimaryButtonText()!=L"Yes" || close.CloseButtonText()!=L"No" || close.DefaultButton()!=ContentDialogButton::Close)throw_hresult(E_FAIL);
            stage=38;sample.status=L"Enabled · Backup not checked";sample.severity=1;paint_game_subtitle(subtitle,sample);if(subtitle.Inlines().Size()!=3 || subtitle.Inlines().GetAt(1).as<Documents::Run>().Text()!=L"Enabled · " || subtitle.Inlines().GetAt(2).as<Documents::Run>().Text()!=L"Backup not checked")throw_hresult(E_FAIL);TextBlock inspector_status;paint_game_status(inspector_status,sample,false);if(inspector_status.Inlines().Size()!=2 || inspector_status.Foreground().as<Media::SolidColorBrush>().Color()!=game_status_brush(0).Color() || inspector_status.Inlines().GetAt(1).as<Documents::Run>().Foreground().as<Media::SolidColorBrush>().Color()!=game_status_brush(1).Color())throw_hresult(E_FAIL);
            stage=39;if(!background_enabled_ || !background_startup_ || !background_save_ || background_enabled_.IsEnabled() || background_profile_normal() || unbox_value_or<hstring>(background_startup_.Content(),L"")!=L"Start with Windows")throw_hresult(E_FAIL);
            stage=40;co_await probe_launch_save_error(initial_profile);
            stage=41;ComboBox setup_choice{nullptr};const auto setup=profile_setup_prompt(setup_choice);if(setup_choice.Items().Size()!=2 || unbox_value_or<hstring>(setup_choice.Items().GetAt(0),L"")!=L"Join an existing vault with a pairing code" || setup_choice.SelectedIndex()!=0 || setup.PrimaryButtonText()!=L"Continue" || setup.DefaultButton()!=ContentDialogButton::Close || unbox_value_or<hstring>(setup_choice.Items().GetAt(1),L"")!=L"Start a new vault")throw_hresult(E_FAIL);
            stage=42;cloud_profile_sequence_=42;sample.id=L"custom:progress-ui";sample.enabled=true;library_data_={sample};navigation_.SelectedItem(navigation_.MenuItems().GetAt(0));filter_library();co_await resume_after(std::chrono::milliseconds(30));co_await ui;navigation_.UpdateLayout();
            if(!library_actions_.IsEnabled() || library_actions_.Width()<44 || Automation::AutomationProperties::GetName(library_actions_)!=L"Game actions")throw_hresult(E_FAIL);
            const auto touch_actions=library_actions_.Flyout().as<MenuFlyout>();const auto touch_opened=std::make_shared<bool>(false);
            auto touch_event=touch_actions.Opened(auto_revoke,[touch_opened](auto const&,auto const&){*touch_opened=true;});
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(library_actions_).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
            co_await resume_after(std::chrono::milliseconds(30));co_await ui;
            if(!*touch_opened)throw_hresult(E_FAIL);
            wchar_t inspect_actions[2]{};if(GetEnvironmentVariableW(L"SAVEBORNE_LIBRARY_UI_INSPECT",inspect_actions,2)==1 && inspect_actions[0]==L'1'){co_await resume_after(std::chrono::seconds(30));co_await ui;}
            touch_actions.Hide();
            const auto uploading=game_cloud_progress_text(10,256,1024);set_game_cloud_status(sample.id,uploading,0,saveborne::transfer_meter(10,256,1024));if(uploading.find(L"25%")==std::wstring::npos || library_status_.Inlines().Size()!=1 || library_status_.Inlines().GetAt(0).as<Documents::Run>().Text()!=uploading)throw_hresult(E_FAIL);
            const auto row=library_list_.ContainerFromIndex(0).as<ListViewItem>().ContentTemplateRoot().as<StackPanel>().Children().GetAt(1).as<TextBlock>();if(row.Inlines().Size()!=2 || row.Inlines().GetAt(0).as<Documents::Run>().Text()!=L"WiiCompiled · " || row.Inlines().GetAt(1).as<Documents::Run>().Text()!=uploading)throw_hresult(E_FAIL);
            const auto row_meter=library_list_.ContainerFromIndex(0).as<ListViewItem>().ContentTemplateRoot().as<StackPanel>().Children().GetAt(2).as<ProgressBar>();navigation_.UpdateLayout();
            if(row_meter.Visibility()!=Visibility::Visible || row_meter.IsIndeterminate() || row_meter.Value()!=25 || row_meter.ActualHeight()<1 || library_transfer_.Visibility()!=Visibility::Visible || library_transfer_.IsIndeterminate() || library_transfer_.Value()!=25)throw_hresult(E_FAIL);
            LibraryGame idle=sample;idle.id=L"custom:idle-meter";idle.name=L"Idle fixture";idle.status=L"Backup not checked";library_data_.push_back(idle);filter_library();library_list_.SelectedIndex(1);if(library_transfer_.Visibility()!=Visibility::Collapsed)throw_hresult(E_FAIL);library_list_.SelectedIndex(0);if(library_transfer_.Visibility()!=Visibility::Visible || library_transfer_.Value()!=25)throw_hresult(E_FAIL);
            library_search_.Text(L"Idle fixture");co_await resume_after(std::chrono::milliseconds(30));co_await ui;navigation_.UpdateLayout();const auto reused_meter=library_list_.ContainerFromIndex(0).as<ListViewItem>().ContentTemplateRoot().as<StackPanel>().Children().GetAt(2).as<ProgressBar>();if(reused_meter.Visibility()!=Visibility::Collapsed || library_transfer_.Visibility()!=Visibility::Collapsed)throw_hresult(E_FAIL);
            library_search_.Text(L"");co_await resume_after(std::chrono::milliseconds(30));co_await ui;library_list_.SelectedIndex(0);navigation_.UpdateLayout();if(library_transfer_.Visibility()!=Visibility::Visible || library_transfer_.Value()!=25)throw_hresult(E_FAIL);
            stage=43;const auto verifying=game_cloud_progress_text(13,1024,1024);set_game_cloud_status(sample.id,verifying,0,saveborne::transfer_meter(13,1024,1024));if(!library_transfer_.IsIndeterminate() || library_transfer_.Visibility()!=Visibility::Visible)throw_hresult(E_FAIL);if(verifying.find(L"%")!=std::wstring::npos || library_data_[0].status!=verifying)throw_hresult(E_FAIL);set_game_cloud_status(sample.id,L"Cloud operation stopped · backup retained",1);if(library_status_.Inlines().GetAt(0).as<Documents::Run>().Text()!=L"Cloud operation stopped · backup retained" || library_data_[0].severity!=1)throw_hresult(E_FAIL);
            if(library_transfer_.Visibility()!=Visibility::Collapsed || library_data_[0].transfer)throw_hresult(E_FAIL);
            stage=44;if(accept_recorded_launch_status(sample.id,41) || accept_recorded_launch_status(sample.id,42) || !accept_recorded_launch_status(sample.id,43) || game_cloud_status_sequence_.contains(sample.id))throw_hresult(E_FAIL);
            stage=45;co_await probe_cloud_version_picker(sample,stage);
            stage=53;if(platform_name(L"n64")!=L"Nintendo 64" || platform_name(L"gamecube")!=L"GameCube" || platform_name(L"ps2")!=L"PlayStation 2" || platform_name(L"future-console")!=L"future-console" || platform_name(L"")!=L"Not identified" || display_platform(L"switch",L"Lichii")!=L"switch" || display_platform(L"",L"WiiCompiled")!=L"wii" || !display_platform(L"",L"Unknown runtime").empty())throw_hresult(E_FAIL);
            auto metadata=Windows::Data::Json::JsonArray::Parse(L"[{\"id\":\"dolphin:synthetic-platform\",\"name\":\"Synthetic Wii game\",\"emulator\":\"WiiCompiled\",\"enabled\":false,\"kind\":\"DIR\",\"path\":\"synthetic-fixture\"},{\"id\":\"quiver:synthetic-platform\",\"name\":\"Synthetic Nintendo 64 game\",\"emulator\":\"Synthetic runtime\",\"enabled\":false,\"kind\":\"FILE\",\"path\":\"synthetic-fixture\",\"game\":{\"identity\":{\"platform\":\"n64\"}}}]");update_library(metadata);if(library_data_.size()!=2 || library_data_[0].platform!=L"wii" || library_data_[0].detail.find(L"Platform\nWii\n")==std::wstring::npos || library_data_[1].detail.find(L"Nintendo 64")==std::wstring::npos || library_data_[0].id!=L"dolphin:synthetic-platform")throw_hresult(E_FAIL);
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            co_await probe_parallel_library_actions(stage);
            co_await probe_queued_smart_sync(stage);
            co_await probe_recovery_game_picker(stage);
            co_await probe_device_pairing_host(stage);
            co_await probe_device_pairing_join(stage);
            co_await probe_artwork_copy_dialog(stage);
            #endif
            stage=4;for(unsigned i=0;i<4000;++i)saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::tab_requested,i%6);
            saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::exit,0);saveborne::diagnostic_log.close();
            const auto log=fixture/L"Diagnostics"/L"events.log";if(std::filesystem::file_size(log)>256*1024+256)throw_hresult(E_FAIL);
            std::ifstream input(log);std::string logged((std::istreambuf_iterator<char>(input)),std::istreambuf_iterator<char>());input.close();
            if(logged.find("event=2")==std::string::npos || logged.find("event=6")==std::string::npos || logged.find("recovery_key")!=std::string::npos)throw_hresult(E_FAIL);
            #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
            co_await probe_tray_lifecycle(stage);
            #endif
            }
            startup_error=0;
        }catch(hresult_error const& error){if(!startup_error)startup_error=error.code()==E_FAIL?200+stage:error.code().value;}catch(...){if(!startup_error)startup_error=200+stage;}
        saveborne::diagnostic_log.close();
        try{const auto temp=std::filesystem::canonical(std::filesystem::temp_directory_path());const auto attributes=GetFileAttributesW(fixture.c_str());if(owns_fixture && attributes!=INVALID_FILE_ATTRIBUTES && !(attributes&FILE_ATTRIBUTE_REPARSE_POINT) && std::filesystem::canonical(fixture)==temp/fixture.filename() && fixture.filename().wstring().starts_with(L"saveborne-navigation-fixture-"))std::filesystem::remove_all(saveborne::native_local_path(fixture));}catch(...){if(!startup_error)startup_error=ERROR_GEN_FAILURE;}
        Exit();
    }
    void build_window() {
        window_ = Window();
        Resources().MergedDictionaries().Append(XamlControlsResources());
        for (const auto key : {L"SplitViewPaneAnimationOpenDuration",
                L"SplitViewPaneAnimationOpenPreDuration", L"SplitViewPaneAnimationCloseDuration"}) {
            Resources().Insert(box_value(hstring(key)), box_value(L"0:0:0"));
        }
        Media::Animation::Timeline::AllowDependentAnimations(false);
        window_.Title(device_setup_probe?L"Saveborne · Setup fixture · "+std::filesystem::path(initial_profile).filename().wstring():isolated_fixture?std::wstring(L"Saveborne · Isolated fixture"):std::wstring(L"Saveborne · Preview ")+std::wstring(to_hstring(saveborne::preview_build)));
        NavigationView layout;
        layout.PaneTitle(L"Saveborne");
        layout.PaneDisplayMode(NavigationViewPaneDisplayMode::Auto);
        layout.ExpandedModeThresholdWidth(1100);
        layout.CompactModeThresholdWidth(640);
        layout.OpenPaneLength(248);
        layout.CompactPaneLength(48);
        layout.IsPaneOpen(true);
        layout.IsSettingsVisible(false);
        layout.IsBackButtonVisible(NavigationViewBackButtonVisible::Collapsed);
        NavigationViewItem recovery_item;
        recovery_item.Content(box_value(L"Recovery"));
        recovery_item.Icon(SymbolIcon(Symbol::Save));
        recovery_item.Tag(box_value(L"recovery"));
        const auto high_contrast = Windows::UI::ViewManagement::AccessibilitySettings().HighContrast();
        high_contrast_=high_contrast;
        Border device_card;
        device_card.Width(200);
        device_card.Height(88);
        device_card.Margin(Thickness{10, 8, 10, 16});
        device_card.Padding(Thickness{12, 12, 12, 12});
        device_card.CornerRadius(CornerRadius{8, 8, 8, 8});
        if (!high_contrast) device_card.Background(surface(39, 39, 39));
        StackPanel device_info;
        device_info.Spacing(5);
        device_info.Children().Append(label(L"This device", 12));
        wchar_t computer[MAX_COMPUTERNAME_LENGTH + 1]{};
        DWORD computer_length = static_cast<DWORD>(std::size(computer));
        auto computer_name = label(GetComputerNameW(computer, &computer_length) ? computer : L"Windows PC", 15);
        computer_name.TextWrapping(TextWrapping::NoWrap);
        computer_name.TextTrimming(TextTrimming::CharacterEllipsis);
        device_info.Children().Append(computer_name);
        device_info.Children().Append(label(windows_release().c_str(), 12));
        device_card.Child(device_info);
        device_card.Visibility(Visibility::Collapsed);
        layout.PaneFooter(device_card);
        // Auto mode can start compact without a PaneClosing transition. Observe
        // the actual property so the wide footer never leaks into the icon rail.
        layout.RegisterPropertyChangedCallback(NavigationView::IsPaneOpenProperty(),[device_card](DependencyObject const& sender,DependencyProperty const&){device_card.Visibility(sender.as<NavigationView>().IsPaneOpen()?Visibility::Visible:Visibility::Collapsed);});
        layout.Loaded([device_card](IInspectable const& sender,RoutedEventArgs const&){device_card.Visibility(sender.as<NavigationView>().IsPaneOpen()?Visibility::Visible:Visibility::Collapsed);});
        layout.ContentTransitions(Media::Animation::TransitionCollection());
        if (!high_contrast) {
            layout.RequestedTheme(ElementTheme::Dark);
            layout.Background(surface(24, 27, 33));
            HWND hwnd{};
            if (SUCCEEDED(window_.as<::IWindowNative>()->get_WindowHandle(&hwnd))) {
                constexpr BOOL dark_caption = TRUE;
                constexpr auto corners = DWMWCP_ROUND;
                DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark_caption, sizeof(dark_caption));
                DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, sizeof(corners));
            }
        }
        StackPanel page;
        page.Padding(Thickness{36, 28, 36, 28});
        page.Spacing(14);
        page.Children().Append(label(L"Backup recovery", 30));
        page.Children().Append(label(
            L"Verify a local backup and review the games it contains. Verification does not change your saves.", 14));
        CommandBar commands;
        commands.DefaultLabelPosition(CommandBarDefaultLabelPosition::Right);
        commands.IsOpen(false);
        check_ = AppBarButton();
        check_.Label(L"Open local backup");
        check_.Icon(SymbolIcon(Symbol::OpenFile));
        check_.Click([this](auto const& sender, auto const& args) { choose_backup(sender, args); });
        commands.PrimaryCommands().Append(check_);
        recheck_ = AppBarButton();
        recheck_.Label(L"Check again");
        recheck_.Icon(SymbolIcon(Symbol::Refresh));
        recheck_.IsEnabled(false);
        recheck_.Click([this](auto const&, auto const&) {
            start_check(snapshot_path_, checksum_path_);
        });
        commands.PrimaryCommands().Append(recheck_);
        config_picker_ = AppBarButton();
        config_picker_.Label(L"Compare legacy destinations");
        config_picker_.Icon(SymbolIcon(Symbol::Folder));
        config_picker_.Click([this](auto const&, auto const&) { choose_config(); });
        commands.PrimaryCommands().Append(config_picker_);
        clear_config_ = AppBarButton();
        clear_config_.Label(L"Clear legacy destinations");
        clear_config_.IsEnabled(false);
        clear_config_.Click([this](auto const&, auto const&) {
            config_path_.clear();
            config_note_.Visibility(Visibility::Collapsed);
            clear_config_.IsEnabled(false);
            end_preview({});
            status_.Text(L"V5 destination comparison cleared.");
        });
        commands.SecondaryCommands().Append(clear_config_);
        page.Children().Append(commands);

        Grid workspace;
        workspace.RowSpacing(14);
        workspace.ColumnSpacing(16);
        ColumnDefinition command_column;
        workspace.ColumnDefinitions().Append(command_column);
        ColumnDefinition results_column;
        workspace.ColumnDefinitions().Append(results_column);
        RowDefinition first_row;
        first_row.Height(GridLength{1, GridUnitType::Auto});
        workspace.RowDefinitions().Append(first_row);
        RowDefinition second_row;
        second_row.Height(GridLength{1, GridUnitType::Auto});
        workspace.RowDefinitions().Append(second_row);
        Border controls;
        controls.Padding(Thickness{18, 15, 18, 18});
        controls.CornerRadius(CornerRadius{8, 8, 8, 8});
        controls.BorderThickness(Thickness{1, 1, 1, 1});
        if (!high_contrast) {
            controls.Background(surface(33, 38, 47));
            controls.BorderBrush(surface(51, 60, 74));
        }
        StackPanel command;
        command.Spacing(12);
        command.Children().Append(label(L"Verify a backup", 18));
        command.Children().Append(label(L"Use the matching .enc and .enc.sha256 files.", 13));
        key_ = PasswordBox();
        key_.Header(box_value(L"Recovery key (optional)"));
        key_.PlaceholderText(L"Enter the original snapshot key");
        key_.PasswordRevealMode(PasswordRevealMode::Hidden);
        key_.MaxLength(512);
        key_.MinHeight(36);
        command.Children().Append(key_);
        verification_ = ComboBox();
        verification_.Header(box_value(L"Verification"));
        verification_.Items().Append(box_value(L"Preview snapshot contents"));
        verification_.Items().Append(box_value(L"Verify save archive checksums"));
        verification_.Items().Append(box_value(L"Inspect files inside save archives"));
        verification_.SelectedIndex(0);
        command.Children().Append(verification_);
        config_note_ = label(L"legacy settings selected. Open a backup with its original key to compare destinations.", 13);
        config_note_.Visibility(Visibility::Collapsed);
        command.Children().Append(config_note_);
        status_ = label(L"Waiting for a local backup.", 13);
        command.Children().Append(status_);
        controls.Child(command);
        workspace.Children().Append(controls);

        Border results;
        results.Padding(Thickness{18, 15, 18, 18});
        results.CornerRadius(CornerRadius{8, 8, 8, 8});
        results.BorderThickness(Thickness{1, 1, 1, 1});
        if (!high_contrast) {
            results.Background(surface(33, 38, 47));
            results.BorderBrush(surface(51, 60, 74));
        }
        StackPanel contents;
        contents.Spacing(9);
        contents.Children().Append(label(L"Snapshot contents", 18));
        details_ = label(L"No snapshot open. Use the original recovery key to see the saved games.", 13);
        contents.Children().Append(details_);
        search_ = TextBox();
        search_.PlaceholderText(L"Search saved games");
        search_.Visibility(Visibility::Collapsed);
        search_.MinHeight(36);
        search_.TextChanged([this](auto const&, auto const&) { filter_rows(); });
        contents.Children().Append(search_);
        games_ = ListView();
        games_.MaxHeight(320);
        games_.Visibility(Visibility::Collapsed);
        contents.Children().Append(games_);
        results.Child(contents);
        workspace.Children().Append(results);
        page.Children().Append(workspace);
        workspace.SizeChanged([command_column, results_column, results](auto const&, const SizeChangedEventArgs& size) {
            const auto wide = size.NewSize().Width >= 740;
            command_column.Width(wide ? GridLength{320, GridUnitType::Pixel} : GridLength{1, GridUnitType::Star});
            results_column.Width(wide ? GridLength{1, GridUnitType::Star} : GridLength{0, GridUnitType::Pixel});
            Grid::SetColumn(results, wide ? 1 : 0);
            Grid::SetRow(results, wide ? 0 : 1);
        });
        ScrollViewer scroll;
        scroll.Content(page);
        scroll.HorizontalContentAlignment(HorizontalAlignment::Left);
        scroll.SizeChanged([page](auto const&, const SizeChangedEventArgs& size) {
            page.Width(static_cast<double>(size.NewSize().Width));
        });
        layout.Content(scroll);
        Grid library = demo_mode ? demo_library(high_contrast) : build_library(high_contrast);
        if (demo_mode) library.Children().GetAt(0).as<StackPanel>().Children().Append(build_library_tools());
        NavigationViewItem library_item;
        library_item.Content(box_value(L"Games"));
        library_item.Icon(SymbolIcon(Symbol::Library));
        library_item.Tag(box_value(L"games"));
        layout.MenuItems().Append(library_item);
        NavigationViewItem cloud_item;cloud_item.Content(box_value(L"Cloud"));cloud_item.Icon(SymbolIcon(Symbol::Sync));cloud_item.Tag(box_value(L"cloud"));layout.MenuItems().Append(cloud_item);
        NavigationViewItem devices_item;devices_item.Content(box_value(L"Pairing"));devices_item.Icon(SymbolIcon(Symbol::Link));devices_item.Tag(box_value(L"devices"));
        layout.MenuItems().Append(devices_item);
        NavigationViewItem activity_item;
        activity_item.Content(box_value(L"Activity"));
        activity_item.Icon(SymbolIcon(Symbol::Clock));
        activity_item.Tag(box_value(L"activity"));
        layout.MenuItems().Append(activity_item);
        const auto activity = build_activity(high_contrast);
        const auto devices = build_devices(high_contrast);
        const auto cloud = build_cloud(high_contrast);
        const auto settings = build_settings();
        NavigationViewItem settings_item;settings_item.Content(box_value(L"Settings"));settings_item.Icon(SymbolIcon(Symbol::Setting));settings_item.Tag(box_value(L"settings"));layout.MenuItems().Append(settings_item);
        const auto about = build_about(high_contrast);
        const std::array<FrameworkElement,6> views{library,cloud,devices,activity,settings,about};
        Grid page_host;
        for(const auto& view:views){view.Transitions(Media::Animation::TransitionCollection());view.Visibility(Visibility::Collapsed);page_host.Children().Append(view);}
        library.Visibility(Visibility::Visible);
        NavigationViewItem about_item;
        about_item.Content(box_value(L"About"));
        about_item.Icon(SymbolIcon(Symbol::Help));
        about_item.Tag(box_value(L"about"));
        layout.FooterMenuItems().Append(about_item);
        layout.SelectionChanged([this,views](NavigationView const&,
                NavigationViewSelectionChangedEventArgs const& args) {
            const auto item=args.SelectedItemContainer()?args.SelectedItemContainer():args.SelectedItem().try_as<NavigationViewItemBase>();
            if (item) {
                const auto tag = unbox_value_or<hstring>(item.Tag(), L"recovery");
                if(tag!=L"devices")cancel_device_pairing();else update_device_pairing_controls();
                const unsigned selected=tag==L"cloud"?1:tag==L"devices"?2:tag==L"activity"?3:tag==L"settings"?4:tag==L"about"?5:0;
                saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::tab_requested,selected);
                log_visible_ = tag == L"activity";
                if (log_visible_) refresh_log();
                for(unsigned index=0;index<views.size();++index)views[index].Visibility(index==selected?Visibility::Visible:Visibility::Collapsed);
                saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::tab_displayed,selected);
                if(!navigation_probe){if(tag==L"cloud")open_cloud_page();else if(tag==L"devices")refresh_device_cloud();else if(tag==L"activity" || tag==L"games")refresh_background_activity();else if(tag==L"settings")refresh_background_settings();}
            }
        });
        layout.SelectedItem(library_item);
        layout.Content(page_host);navigation_=layout;

        window_.Content(layout);
        HWND layout_window{};check_hresult(window_.as<::IWindowNative>()->get_WindowHandle(&layout_window));
        if(!saveborne::install_window_layout(layout_window))throw_last_error();
        install_tray(layout_window);
        if(isolated_fixture){
            struct LeftMonitor{bool found=false;RECT work{};} left;
            EnumDisplayMonitors(nullptr,nullptr,+[](HMONITOR monitor,HDC,LPRECT,LPARAM context)->BOOL{auto& selected=*reinterpret_cast<LeftMonitor*>(context);MONITORINFO info{sizeof(info)};if(GetMonitorInfoW(monitor,&info) && (!selected.found || info.rcWork.left<selected.work.left)){selected.found=true;selected.work=info.rcWork;}return TRUE;},reinterpret_cast<LPARAM>(&left));
            if(!left.found)throw_hresult(E_FAIL);
            const auto width=left.work.right-left.work.left,height=left.work.bottom-left.work.top;
            window_.AppWindow().MoveAndResize({static_cast<int>(left.work.left+20),static_cast<int>(left.work.top+20),static_cast<int>((std::min)(1100L,width-40)),static_cast<int>((std::min)(800L,height-40))});
        }
        // WinUI 1.8 can destroy a focused edit control after input services have
        // already gone away (#11653). Move focus synchronously while Closing
        // still has a live content island; Closed is too late for this cleanup.
        window_.AppWindow().Closing([weak=get_weak()](auto const&,auto const& args){
            if(const auto app=weak.get()){
                if(saveborne::close_to_tray(!isolated_fixture && !demo_mode,
                    app->tray_ && app->tray_->available(),app->quit_requested_,app->session_ending_)){
                    args.Cancel(true);app->window_.AppWindow().Hide();return;
                }
                if(!app->quit_requested_ && !app->session_ending_ &&
                    (app->profile_job_busy_ || app->cloud_busy_ || app->play_request_pending_ || app->warning_review_pending_ || app->background_preferences_pending_ || app->presentation_edit_busy_ || app->artwork_edit_busy_ || app->history_read_busy_ || app->catalog_refresh_busy_ || app->target_busy_ || app->update_busy_ || app->update_installing_)){
                    args.Cancel(true);
                    // Finish Closing before starting the cooperative Quit path;
                    // it can close immediately if the final worker just ended.
                    if(!app->window_.DispatcherQueue().TryEnqueue([weak=app->get_weak()]{if(const auto current=weak.get())current->quit_saveborne();}))
                        saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::close_prepared,ERROR_NOT_READY);
                    return;
                }
                app->prepare_window_close();
            }
        });
        if(navigation_probe)return;
        if(!isolated_fixture && !demo_mode){const auto weak=get_weak();const auto dispatcher=window_.DispatcherQueue();if(!notifications_.start([weak,dispatcher]{dispatcher.TryEnqueue([weak]{if(const auto app=weak.get())app->show_main_window();});}))record_event(L"Windows notifications are disabled or unavailable. Synchronization remains available; check Windows notification settings.");}
        if(saveborne::primary_ui_instance){HWND native{};check_hresult(window_.as<::IWindowNative>()->get_WindowHandle(&native));const auto weak=get_weak();saveborne::primary_ui_instance->bind(native,[weak]{if(const auto app=weak.get())app->show_main_window();},[weak]{if(const auto app=weak.get())app->refresh_background_activity();},[weak]{if(const auto app=weak.get())app->refresh_live_transfer();},
            [weak](saveborne::ReviewId id){
                if(const auto app=weak.get();app && !app->closing_ && !app->quit_requested_){
                    pending_review=id;review_requested_at=GetTickCount64();
                    app->show_main_window();app->refresh_background_activity();
                }
            });}
        if(!start_in_tray || !tray_ || !tray_->available())window_.Activate();
        window_.Closed([weak = get_weak()](auto const&, auto const&) {
            if (const auto app = weak.get()) {
                saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::exit,0);
                if(app->inventory_cancel_) app->inventory_cancel_->store(true);
                if(app->cloud_cancel_) saveborne_cloud_cancel_request(app->cloud_cancel_.get());
                if(app->device_enrollment_cancel_)saveborne_cloud_cancel_request(app->device_enrollment_cancel_.get());
            }
        });
        start_location_inventory();
        if (!initial_config.empty()) {
            config_path_ = initial_config;
            config_note_.Text(L"legacy settings selected for read-only review.");
            start_target_import(config_path_, TargetReadMode::Configuration);
        } else if (!demo_mode) start_target_import({}, TargetReadMode::Windows);
    }

    Grid build_library(bool high_contrast) {
        Grid root;
        root.Padding(Thickness{36, 28, 36, 28});
        root.RowSpacing(16);
        for (const auto unit : {GridUnitType::Auto, GridUnitType::Star, GridUnitType::Auto}) {
            RowDefinition row;
            row.Height(GridLength{1, unit});
            root.RowDefinitions().Append(row);
        }
        StackPanel header;
        header.Spacing(16);
        header.Children().Append(label(L"Games", 28));
        library_summary_ = label(L"Discovering games and saves…", 14);
        header.Children().Append(library_summary_);
        library_search_ = TextBox();
        library_search_.PlaceholderText(L"Search by title or emulator");
        library_search_.MaxWidth(420);
        library_search_.HorizontalAlignment(HorizontalAlignment::Stretch);
        library_search_.TextChanged([this](auto const&, auto const&) { filter_library(); });
        Grid search_slot;search_slot.MaxWidth(420);search_slot.HorizontalAlignment(HorizontalAlignment::Left);search_slot.Children().Append(library_search_);header.Children().Append(search_slot);
        root.SizeChanged([root,search_slot](auto const&,SizeChangedEventArgs const& size){const auto padding=size.NewSize().Width<760?24.0:36.0;root.Padding(Thickness{padding,24,padding,24});search_slot.Width(std::max(0.0,std::min(420.0,size.NewSize().Width-2*padding)));});
        header.Children().Append(build_library_tools());
        root.Children().Append(header);
        Grid workspace;
        workspace.ColumnSpacing(28);
        ColumnDefinition list_column;
        list_column.Width(GridLength{1, GridUnitType::Star});
        workspace.ColumnDefinitions().Append(list_column);
        ColumnDefinition details_column;
        details_column.Width(GridLength{340, GridUnitType::Pixel});
        workspace.ColumnDefinitions().Append(details_column);
        for (const auto unit : {GridUnitType::Star, GridUnitType::Auto}) {
            RowDefinition row;
            row.Height(GridLength{1, unit});
            workspace.RowDefinitions().Append(row);
        }
        library_list_ = ListView();
        library_list_.ItemContainerTransitions(nullptr);
        library_list_.ItemTemplate(Markup::XamlReader::Load(LR"(<DataTemplate xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"><StackPanel Spacing="4" Margin="12,9,12,9"><TextBlock FontSize="16" TextTrimming="CharacterEllipsis"/><TextBlock FontSize="13" TextTrimming="CharacterEllipsis"/><ProgressBar Height="3" Visibility="Collapsed" IsTabStop="False"/></StackPanel></DataTemplate>)").as<DataTemplate>());
        library_list_.ContainerContentChanging([this](ListViewBase const&, ContainerContentChangingEventArgs const& args) {
            if (args.InRecycleQueue()) return;
            const auto index = unbox_value<std::uint32_t>(args.Item());
            if (index >= library_data_.size()) return;
            const auto& game = library_data_[index];
            args.ItemContainer().ContextFlyout(game_menu(game));
            Automation::AutomationProperties::SetName(args.ItemContainer(), game.name + L", " + game.runtime_label() + L", " + visible_game_status(game).text);
            const auto content = args.ItemContainer().ContentTemplateRoot().try_as<StackPanel>();
            if (!content) return;
            content.Children().GetAt(0).as<TextBlock>().Text(game.name);
            paint_game_subtitle(content.Children().GetAt(1).as<TextBlock>(),game);
            paint_game_meter(content.Children().GetAt(2).as<ProgressBar>(),game);
            args.Handled(true);
        });
        library_list_.SelectionChanged([this](auto const&, auto const&) { select_library_game(); });
        workspace.Children().Append(library_list_);
        Border inspector;
        inspector.Padding(Thickness{22, 22, 22, 22});
        inspector.CornerRadius(CornerRadius{8, 8, 8, 8});
        inspector.VerticalAlignment(VerticalAlignment::Center);
        if (!high_contrast) inspector.Background(surface(39, 39, 39));
        StackPanel info;
        info.Spacing(12);
        SymbolIcon placeholder(Symbol::Library);
        placeholder.HorizontalAlignment(HorizontalAlignment::Center);
        library_artwork_=Image();library_artwork_.Height(200);library_artwork_.Stretch(Media::Stretch::UniformToFill);
        library_artwork_.ImageOpened([this](auto const&,auto const&){place_artwork();});
        library_artwork_.HorizontalAlignment(HorizontalAlignment::Left);library_artwork_.VerticalAlignment(VerticalAlignment::Top);
        library_artwork_.Visibility(Visibility::Collapsed);
        MenuFlyout artwork_menu;MenuFlyoutItem change_art;change_art.Text(L"Change artwork…");
        change_art.Click([this](auto const&,auto const&){if(library_list_.SelectedItem()){const auto i=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(i<library_data_.size()) change_game_artwork(library_data_[i]);}});
        Canvas artwork_canvas;artwork_canvas.Children().Append(library_artwork_);Grid artwork_frame;artwork_frame.Height(200);artwork_frame.Children().Append(artwork_canvas);artwork_frame.Children().Append(placeholder);
        artwork_frame.SizeChanged([this,artwork_frame](auto const&,SizeChangedEventArgs const& args){const auto width=args.NewSize().Width;if(width<=0)return;const auto height=width*9.0/16.0;art_view_w_=width;art_view_h_=height;artwork_frame.Height(height);Media::RectangleGeometry clip;clip.Rect(Windows::Foundation::Rect{0,0,width,static_cast<float>(height)});artwork_frame.Clip(clip);place_artwork();});
        artwork_menu.Items().Append(change_art);library_artwork_.ContextFlyout(artwork_menu);artwork_frame.ContextFlyout(artwork_menu);info.Children().Append(artwork_frame);
        artwork_placeholder_=placeholder;
        library_title_ = label(L"Your local saves", 24);
        library_status_ = label(L"Discovery is read-only", 16);
        library_detail_ = label(L"Select a discovered save to review its local location. Use the Games menu to add a portable save folder if it is not found automatically.", 14);
        Grid game_heading;game_heading.ColumnSpacing(8);
        ColumnDefinition game_title_column;game_title_column.Width(GridLength{1,GridUnitType::Star});game_heading.ColumnDefinitions().Append(game_title_column);
        ColumnDefinition game_actions_column;game_actions_column.Width(GridLength{1,GridUnitType::Auto});game_heading.ColumnDefinitions().Append(game_actions_column);
        game_heading.Children().Append(library_title_);
        library_actions_=Button();library_actions_.Content(SymbolIcon(Symbol::More));library_actions_.Width(44);library_actions_.Height(44);library_actions_.MinWidth(0);library_actions_.VerticalAlignment(VerticalAlignment::Top);library_actions_.IsEnabled(false);
        Automation::AutomationProperties::SetName(library_actions_,L"Game actions");ToolTipService::SetToolTip(library_actions_,box_value(L"Game actions"));
        Grid::SetColumn(library_actions_,1);game_heading.Children().Append(library_actions_);info.Children().Append(game_heading);
        info.Children().Append(library_status_);
        library_transfer_=ProgressBar();library_transfer_.Height(4);library_transfer_.Visibility(Visibility::Collapsed);library_transfer_.IsTabStop(false);info.Children().Append(library_transfer_);
        library_retry_=Button();
        library_retry_.MinHeight(44);
        library_retry_.HorizontalAlignment(HorizontalAlignment::Stretch);
        library_retry_.Visibility(Visibility::Collapsed);
        ToolTipService::SetToolTip(library_retry_,box_value(L"Retry this game's retained backups without capturing a new save."));
        info.Children().Append(library_retry_);
        library_setup_=Button();
        library_setup_.Content(box_value(L"Launch setup…"));
        library_setup_.MinHeight(44);
        library_setup_.HorizontalAlignment(HorizontalAlignment::Stretch);
        library_setup_.Visibility(Visibility::Collapsed);
        info.Children().Append(library_setup_);
        info.Children().Append(library_detail_);
        Grid recovery;recovery.ColumnSpacing(8);
        for(int column=0;column<3;++column){
            ColumnDefinition part;part.Width(column==0?GridLength{1,GridUnitType::Star}:GridLength{1,GridUnitType::Auto});
            recovery.ColumnDefinitions().Append(part);
        }
        library_versions_=Button();library_versions_.HorizontalAlignment(HorizontalAlignment::Stretch);
        library_history_=Button();library_history_.Content(SymbolIcon(Symbol::Clock));
        library_folder_=Button();library_folder_.Content(SymbolIcon(Symbol::Folder));
        Automation::AutomationProperties::SetName(library_history_,L"Backup history");
        Automation::AutomationProperties::SetName(library_folder_,L"Open save location");
        ToolTipService::SetToolTip(library_history_,box_value(L"Backup history"));
        ToolTipService::SetToolTip(library_folder_,box_value(L"Open save location"));
        Grid::SetColumn(library_history_,1);Grid::SetColumn(library_folder_,2);
        for(auto button:{library_versions_,library_history_,library_folder_}){
            button.MinWidth(44);button.MinHeight(44);button.Visibility(Visibility::Collapsed);
            recovery.Children().Append(button);
        }
        const auto selected_game=[this]() -> const LibraryGame* {
            const auto item=library_list_.SelectedItem();
            const auto index=item?unbox_value<std::uint32_t>(item):UINT32_MAX;
            return index<library_data_.size()?&library_data_[index]:nullptr;
        };
        library_setup_.Click([this,selected_game](auto const&,auto const&){
            if(const auto game=selected_game();game && game->launch_setup_needed && (game->enabled || !game->has_save))
                configure_game_launch(*game);
        });
        library_retry_.Click([this,selected_game](auto const&,auto const&){
            if(const auto game=selected_game())retry_game_upload(*game);
        });
        library_versions_.Click([this,selected_game](auto const&,auto const&){
            if(const auto game=selected_game())download_game_cloud_backup(*game);
        });
        library_history_.Click([this,selected_game](auto const&,auto const&){
            if(const auto game=selected_game())show_backup_history(game->id,game->name);
        });
        library_folder_.Click([this,selected_game](auto const&,auto const&){
            if(const auto game=selected_game())open_game_location(*game);
        });
        info.Children().Append(recovery);
        inspector.Child(info);
        ScrollViewer details_scroll;details_scroll.Content(inspector);details_scroll.HorizontalScrollMode(ScrollMode::Disabled);details_scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);details_scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);details_scroll.HorizontalContentAlignment(HorizontalAlignment::Stretch);details_scroll.VerticalContentAlignment(VerticalAlignment::Center);
        Grid::SetColumn(details_scroll, 1);
        workspace.Children().Append(details_scroll);
        workspace.SizeChanged([workspace,list_column, details_column, details_scroll,inspector](auto const&, const SizeChangedEventArgs& size) {
            const bool wide = size.NewSize().Width >= 760;
            list_column.Width(GridLength{1,GridUnitType::Star});
            details_column.Width(wide?GridLength{std::clamp(size.NewSize().Width*0.34,300.0,440.0),GridUnitType::Pixel}:GridLength{0,GridUnitType::Pixel});
            workspace.RowDefinitions().GetAt(1).Height(GridLength{wide?0.0:1.0,GridUnitType::Star});
            workspace.RowSpacing(wide?0:12);
            Grid::SetColumn(details_scroll, wide ? 1 : 0);
            Grid::SetRow(details_scroll, wide ? 0 : 1);
            inspector.MaxWidth(wide?440.0:520.0);
        });
        Grid::SetRow(workspace, 1);
        root.Children().Append(workspace);
        const auto footer = label(L"Local save targets · Discovery does not create backups or change saves", 13);
        Grid::SetRow(footer, 2);
        root.Children().Append(footer);
        return root;
    }

    void filter_library(std::wstring selected = {}) {
        if (!library_list_) return;
        if (const auto item = library_list_.SelectedItem(); item && selected.empty()) {
            const auto index = unbox_value<std::uint32_t>(item);
            if (index < library_data_.size()) selected = library_data_[index].id;
        }
        const auto query = library_search_.Text();
        std::vector<IInspectable> visible;
        int selected_index = -1;
        for (std::size_t index = 0; index < library_data_.size(); ++index) {
            const auto& game = library_data_[index];
            const auto matches = [&query](const std::wstring& text) {
                return query.empty() || FindNLSStringEx(LOCALE_NAME_USER_DEFAULT,
                    FIND_FROMSTART | NORM_IGNORECASE, text.data(), static_cast<int>(text.size()),
                    query.data(), static_cast<int>(query.size()), nullptr, nullptr, nullptr, 0) >= 0;
            };
            if (!matches(game.name) && !matches(game.runtime_label())) continue;
            if (game.id == selected) selected_index = static_cast<int>(visible.size());
            visible.push_back(box_value(static_cast<std::uint32_t>(index)));
        }
        const auto count = visible.size();
        library_list_.ItemsSource(single_threaded_observable_vector<IInspectable>(std::move(visible)));
        library_summary_.Text(std::to_wstring(count) + L" of " + std::to_wstring(library_data_.size()) + L" games · This device");
        if (count) library_list_.SelectedIndex(selected_index >= 0 ? selected_index : 0);
        else select_library_game();
    }

    void select_library_game() {
        if (backup_command_) backup_command_.IsEnabled(workspace_state_==WorkspaceState::Ready && !target_busy_);
        const auto item = library_list_.SelectedItem();
        const auto index = item ? unbox_value<std::uint32_t>(item) : UINT32_MAX;
        if (index >= library_data_.size()) {
            if (backup_command_) backup_command_.IsEnabled(false);
            library_actions_.IsEnabled(false);library_actions_.Flyout(nullptr);
            for(auto button:{library_setup_,library_retry_,library_versions_,library_history_,library_folder_})button.Visibility(Visibility::Collapsed);
            library_title_.Text(L"No matching saves");
            library_status_.Text(L"Backup status not checked");
            library_transfer_.IsIndeterminate(false);library_transfer_.Visibility(Visibility::Collapsed);
            library_detail_.Text(L"Discover saves or add a save folder from the Games menu. Try another search if the library is filtered.");
            return;
        }
        const auto& game = library_data_[index];
        library_actions_.Flyout(game_menu(game));library_actions_.IsEnabled(true);
        if (backup_command_) backup_command_.IsEnabled(workspace_state_==WorkspaceState::Ready && !target_busy_ && game.enabled && !game.path.empty());
        MenuFlyout artwork_menu;MenuFlyoutItem change_artwork;change_artwork.Text(L"Change artwork…");
        change_artwork.Click([this,game](auto const&,auto const&){change_game_artwork(game);});artwork_menu.Items().Append(change_artwork);library_artwork_.ContextFlyout(artwork_menu);
        library_title_.Text(game.name);
        paint_game_status(library_status_,game,false);
        paint_game_meter(library_transfer_,game);
        const bool ready=workspace_state_==WorkspaceState::Ready && !demo_mode;
        library_folder_.Visibility(game.path.empty()?Visibility::Collapsed:Visibility::Visible);
        library_history_.Visibility(ready && (game.has_save || !game.last_backup.empty())?Visibility::Visible:Visibility::Collapsed);
        library_versions_.Visibility(ready?Visibility::Visible:Visibility::Collapsed);
        paint_library_backups(game);
        load_game_artwork(game);
    }

    void paint_retry_button(){
        if(!library_retry_ || !library_list_ || closing_)return;
        const auto item=library_list_.SelectedItem();
        const auto index=item?unbox_value<std::uint32_t>(item):UINT32_MAX;
        const bool setup=index<library_data_.size() && workspace_state_==WorkspaceState::Ready && !demo_mode &&
            library_data_[index].launch_setup_needed && (library_data_[index].enabled || !library_data_[index].has_save);
        library_setup_.Visibility(setup?Visibility::Visible:Visibility::Collapsed);
        if(index>=library_data_.size() || workspace_state_!=WorkspaceState::Ready ||
            !queued_game_ids_.contains(library_data_[index].id)){
            library_retry_.Visibility(Visibility::Collapsed);return;
        }
        const auto& game=library_data_[index];
        const bool waiting=retry_requests_.contains(game.id);
        const auto caption=waiting?L"Retry requested":L"Retry queued upload";
        library_retry_.Content(box_value(caption));
        Automation::AutomationProperties::SetName(library_retry_,std::wstring(caption)+L" for "+game.name);
        library_retry_.IsEnabled(!waiting && !game.transfer);
        library_retry_.Visibility(Visibility::Visible);
    }
    void paint_library_backups(const LibraryGame& game){
        paint_retry_button();
        library_detail_.Text(game.cloud_caption.empty()?game.detail:game.detail+L"\n\n"+game.cloud_caption);
        std::wstring caption=game.conflicting_versions?L"Review versions":game.has_save?L"Cloud versions":L"Recover cloud save";
        if(!game.steam_recovery_route.empty()){
            caption=L"Recover cloud save";
            library_detail_.Text(game.detail+L"\n\nSteam found progress in this game's vault. Choose a backup and review the destination before playing.");
        }else if(game.cached_cloud_versions)caption+=L" ("+std::to_wstring(game.cached_cloud_versions)+L")";
        auto versions_label=label(caption.c_str(),14);
        versions_label.TextAlignment(TextAlignment::Center);
        library_versions_.Content(versions_label);
        Automation::AutomationProperties::SetName(library_versions_,caption);
        ToolTipService::SetToolTip(library_versions_,box_value(game.steam_recovery_route.empty()?L"Check Google Drive and review backups. Counts come from the last vault scan.":L"Review the vault used by this game's Steam shortcut."));
    }

    // Reuse the local overview already read by Activity, Pairing and Cloud.
    // Ignore a slower read if another page has displayed a newer revision.
    void update_library_vault(Windows::Data::Json::JsonObject const& overview){
        if(closing_ || quit_requested_ || library_data_.empty() || !library_list_)return;
        const auto sequence=static_cast<std::uint64_t>(overview.GetNamedNumber(L"profile_sequence"));
        if(sequence<library_vault_sequence_)return;
        std::map<std::wstring,Windows::Data::Json::JsonObject> known;
        for(const auto& item:overview.GetNamedArray(L"routes")){
            const auto route=item.GetObject();
            if(!route.GetNamedBoolean(L"selected") || !route.GetNamedBoolean(L"matches_current_key")
                || route.GetNamedString(L"provider")!=L"google-drive")continue;
            for(const auto& value:route.GetNamedObject(L"vault").GetNamedArray(L"games")){
                const auto row=value.GetObject();
                known.emplace(std::wstring(row.GetNamedString(L"target_id")),row);
            }
            break;
        }
        library_vault_sequence_=sequence;
        for(auto& game:library_data_){
            const auto found=known.find(game.id);
            game.cloud_caption.clear();game.conflicting_versions=false;game.cached_cloud_versions=0;
            if(found!=known.end()){
                const auto& row=found->second;
                game.cached_cloud_versions=static_cast<unsigned>(row.GetNamedNumber(L"version_count"));
                game.conflicting_versions=row.GetNamedBoolean(L"conflicting_versions");
                std::optional<bool> local;
                if(row.HasKey(L"this_device"))local=row.GetNamedBoolean(L"this_device");
                game.cloud_caption=saveborne::cloud_backup_caption(game.conflicting_versions,row.GetNamedString(L"created_at"),local);
            }
        }
        if(const auto selected=library_list_.SelectedItem()){
            const auto index=unbox_value<std::uint32_t>(selected);
            if(index<library_data_.size())paint_library_backups(library_data_[index]);
        }
    }

    void update_library(Windows::Data::Json::JsonArray const& source_rows) {
        Windows::Data::Json::JsonArray rows;for(const auto& row:source_rows)if(!hidden_library_ids_.contains(std::wstring(row.GetObject().GetNamedString(L"id"))))rows.Append(row);
        if (!library_list_) return;
        std::wstring selected;
        if (const auto item = library_list_.SelectedItem()) {
            const auto index = unbox_value<std::uint32_t>(item);
            if (index < library_data_.size()) selected = library_data_[index].id;
        }
        // Clear recycled containers before replacing their backing index table.
        library_list_.ItemsSource(nullptr);
        library_data_.clear();
        library_data_.reserve(rows.Size());
        for (const auto& value : rows) {
            const auto row = value.GetObject();
            const auto last=row.GetNamedString(L"last_backup",L"");
            const auto state = !row.GetNamedBoolean(L"enabled") ? std::wstring(L"Disabled") : last.empty()?std::wstring(L"Enabled · Backup not checked"):
                std::wstring(L"Last local backup: ")+saveborne::backup_time_caption(last);
            library_data_.push_back({std::wstring(row.GetNamedString(L"id")),
                std::wstring(row.GetNamedString(L"name")), std::wstring(row.GetNamedString(L"emulator")), state,
                std::wstring(L"Emulator\n")+std::wstring(row.GetNamedString(L"emulator"))});
        }
        for(std::uint32_t index=0;index<rows.Size();++index) {
            const auto row=rows.GetObjectAt(index);
            library_data_[index].path=row.GetNamedString(L"path");
            library_data_[index].kind=row.GetNamedString(L"kind");
            library_data_[index].enabled=row.GetNamedBoolean(L"enabled");
            auto& game=library_data_[index];game.title_id=row.GetNamedString(L"title_id",L"");game.last_backup=row.GetNamedString(L"last_backup",L"");game.last_backup_id=row.GetNamedString(L"last_backup_id",L"");game.artwork=row.GetNamedString(L"artwork_path",L"");game.severity=game.enabled && game.last_backup.empty()?1u:0u;
            game.display_emulator=row.GetNamedString(L"display_emulator",L"");
            game.has_save=row.GetNamedBoolean(L"save_available",true);game.rom_path=row.GetNamedString(L"rom_path",L"");
            game.cached_cloud_versions=static_cast<unsigned>(row.GetNamedNumber(L"cached_cloud_versions",0));
            if(!game.has_save){
                game.status=game.cached_cloud_versions?L"No local save · Cloud backup found":
                    row.GetNamedBoolean(L"possible_cloud_channel",false)?L"No local save · Possible Wii channel backup":L"No save detected yet";
                game.severity=0;game.platform=row.GetNamedString(L"platform",L"");
            }
            if(game.has_save && game.enabled && restored_games_.contains(game.id)){
                game.status=L"Restored locally · Cloud sync not verified";
                game.severity=1;
            }
            game.crop_x=row.GetNamedNumber(L"artwork_crop_x",0.5);game.crop_y=row.GetNamedNumber(L"artwork_crop_y",0.5);
            if(row.HasKey(L"game")) {const auto identity=row.GetNamedObject(L"game").GetNamedObject(L"identity");game.platform=identity.GetNamedString(L"platform",L"");}
            game.platform=display_platform(std::move(game.platform),game.emulator);
            if(game.platform.empty() && game.id.starts_with(L"lichii:"))game.platform=L"switch-store";
            game.detail=std::wstring(L"Platform\n")+platform_name(game.platform)+L"\n\nEmulator\n"+game.runtime_label()+L"\n\nLast local backup\n"+(game.last_backup.empty()?std::wstring(L"None yet"):saveborne::backup_time_caption(game.last_backup));
        }
        filter_library(std::move(selected));
        if(!navigation_probe && !isolated_fixture)refresh_background_activity();
    }

    static Grid demo_library(bool high_contrast) {
        struct Game {
            const wchar_t* name;
            const wchar_t* emulator;
            const wchar_t* status;
            const wchar_t* detail;
        };
        static constexpr Game games[] = {
            {L"Mario Kart Wii", L"Dolphin", L"Protected", L"Local and Steam Deck copies match. Last verified today at 18:42."},
            {L"The Legend of Zelda: Twilight Princess", L"Source port", L"Local change", L"A new local save is ready to back up after the game exits."},
            {L"Super Mario Galaxy", L"Dolphin", L"Needs review", L"Both devices changed since the last sync. Review both snapshots before choosing."},
            {L"Gran Turismo 4", L"PCSX2", L"Protected", L"Latest memory card snapshot verified yesterday at 22:10."},
            {L"Metroid Prime Trilogy", L"Dolphin", L"Local only", L"The Windows save is enrolled. A second device has not been linked for this game."},
        };
        StackPanel page;
        page.Padding(Thickness{0, 0, 0, 0});
        page.Spacing(16);
        page.Children().Append(label(L"Games", 28));
        page.Children().Append(label(L"Demo library · 5 games · 1 conflict to review", 14));
        TextBox search;
        search.Header(box_value(L"Find a game"));
        search.PlaceholderText(L"Search by title or emulator");
        search.MaxWidth(420);
        search.HorizontalAlignment(HorizontalAlignment::Left);
        page.Children().Append(search);

        page.HorizontalAlignment(HorizontalAlignment::Stretch);
        search.HorizontalAlignment(HorizontalAlignment::Left);
        page.SizeChanged([search](auto const&, const SizeChangedEventArgs& size) {
            search.Width((std::min)(420.0, static_cast<double>(size.NewSize().Width)));
        });
        Grid workspace;
        workspace.ColumnSpacing(28);
        ColumnDefinition library_column;
        library_column.Width(GridLength{1, GridUnitType::Star});
        workspace.ColumnDefinitions().Append(library_column);
        ColumnDefinition detail_column;
        detail_column.Width(GridLength{340, GridUnitType::Pixel});
        workspace.ColumnDefinitions().Append(detail_column);
        RowDefinition first;
        first.Height(GridLength{1, GridUnitType::Star});
        workspace.RowDefinitions().Append(first);
        RowDefinition second;
        second.Height(GridLength{1, GridUnitType::Auto});
        workspace.RowDefinitions().Append(second);
        ListView list;
        list.ItemContainerTransitions(nullptr);
        list.VerticalAlignment(VerticalAlignment::Stretch);
        workspace.Children().Append(list);
        Border inspector;
        inspector.Padding(Thickness{22, 22, 22, 22});
        inspector.CornerRadius(CornerRadius{8, 8, 8, 8});
        inspector.VerticalAlignment(VerticalAlignment::Center);
        if (!high_contrast) inspector.Background(surface(39, 39, 39));
        StackPanel info;
        info.Spacing(18);
        Image artwork;
        artwork.Height(240);
        artwork.HorizontalAlignment(HorizontalAlignment::Center);
        artwork.Stretch(Media::Stretch::Uniform);
        info.Children().Append(artwork);
        TextBlock title = label(L"Select a game", 24);
        info.Children().Append(title);
        TextBlock status = label(L"", 16);
        info.Children().Append(status);
        TextBlock detail = label(L"Select a game to see its save status.", 14);
        info.Children().Append(detail);
        info.Children().Append(label(L"Devices", 18));
        info.Children().Append(label(L"Windows PC · This device\nSteam Deck · Demo device", 14));
        info.Children().Append(label(L"Preview library · Sample save history", 12));
        inspector.Child(info);
        Grid::SetColumn(inspector, 1);
        workspace.Children().Append(inspector);
        workspace.SizeChanged([library_column, detail_column, inspector](auto const&, const SizeChangedEventArgs& size) {
            const bool wide = size.NewSize().Width >= 800;
            library_column.Width(GridLength{1, GridUnitType::Star});
            detail_column.Width(wide ? GridLength{340, GridUnitType::Pixel} : GridLength{0, GridUnitType::Pixel});
            Grid::SetColumn(inspector, wide ? 1 : 0);
            Grid::SetRow(inspector, wide ? 0 : 1);
        });

        list.SelectionChanged([detail, title, status, artwork](auto const& sender, auto const&) {
            const auto selected = sender.template as<ListView>().SelectedItem().template try_as<ListViewItem>();
            if (!selected) {
                title.Text(L"No matching games");
                detail.Text(L"Try another title or emulator.");
                status.Text(L"");
                artwork.Source(nullptr);
                artwork.Visibility(Visibility::Collapsed);
                return;
            }
            const auto index = unbox_value<std::int32_t>(selected.Tag());
            title.Text(games[index].name);
            status.Text(games[index].status);
            detail.Text(games[index].detail);
            const auto cover = game_cover(static_cast<std::size_t>(index));
            artwork.Source(cover);
            artwork.Visibility(cover ? Visibility::Visible : Visibility::Collapsed);
        });
        const auto populate = [](ListView const& list, hstring const& query) {
            const auto matches = [&query](const wchar_t* value) {
                return query.empty() || FindNLSStringEx(LOCALE_NAME_USER_DEFAULT,
                    FIND_FROMSTART | NORM_IGNORECASE, value, -1, query.data(),
                    static_cast<int>(query.size()), nullptr, nullptr, nullptr, 0) >= 0;
            };
            list.Items().Clear();
            for (std::size_t index = 0; index < std::size(games); ++index) {
                const auto& game = games[index];
                if (!matches(game.name) && !matches(game.emulator)) continue;
                ListViewItem item;
                item.Tag(box_value(static_cast<std::int32_t>(index)));
                StackPanel row;
                row.Spacing(7);
                row.Padding(Thickness{12, 16, 12, 16});
                row.Children().Append(label(game.name, 18));
                row.Children().Append(label((std::wstring(game.emulator) + L"   ·   " + game.status).c_str(), 13));
                StackPanel entry;
                entry.Orientation(Orientation::Horizontal);
                entry.Spacing(8);
                Image thumbnail;
                thumbnail.Width(48);
                thumbnail.Height(68);
                thumbnail.Stretch(Media::Stretch::Uniform);
                thumbnail.Source(game_cover(index));
                entry.Children().Append(thumbnail);
                entry.Children().Append(row);
                item.Content(entry);
                list.Items().Append(item);
            }
            if (list.Items().Size() > 0) list.SelectedIndex(0);
        };
        search.TextChanged([list, populate](IInspectable const& sender, auto const&) {
            populate(list, sender.as<TextBox>().Text());
        });
        populate(list, L"");
        Grid root;
        root.Padding(Thickness{36, 28, 36, 28});
        root.RowSpacing(16);
        RowDefinition header_row;
        header_row.Height(GridLength{1, GridUnitType::Auto});
        root.RowDefinitions().Append(header_row);
        RowDefinition content_row;
        content_row.Height(GridLength{1, GridUnitType::Star});
        root.RowDefinitions().Append(content_row);
        RowDefinition footer_row;
        footer_row.Height(GridLength{1, GridUnitType::Auto});
        root.RowDefinitions().Append(footer_row);
        root.Children().Append(page);
        Grid::SetRow(workspace, 1);
        root.Children().Append(workspace);
        auto footer = label(L"Demo data · Recovery can check your real local snapshots", 13);
        Grid::SetRow(footer, 2);
        root.Children().Append(footer);
        return root;
    }

    void update_workspace_state(WorkspaceState state) {
        workspace_state_=state;
        update_device_pairing_controls();
        if (!workspace_heading_) return;
        const wchar_t* heading=L"Opening Saveborne";
        const wchar_t* detail=L"Checking the protected profile and discovering saves. This does not change saves or create backups.";
        switch(state) {
        case WorkspaceState::MissingProfile:
            heading=L"Set up Saveborne";
            detail=L"Create protected Saveborne settings to start making local backups. Existing saves are kept. Optional migration is available below.";break;
        case WorkspaceState::Ready:
            heading=L"Local backup tools available";
            detail=L"Your protected profile is open. Use each game's menu for backups, restore and launch setup. Connect your cloud account to synchronize game progress.";break;
        case WorkspaceState::ConfigurationReview:
            heading=L"Reviewing legacy settings";
            detail=L"This view reads the selected configuration without changing it. Import a copy into a new Saveborne profile to use local backup tools. Existing profiles are never overwritten.";break;
        case WorkspaceState::Unavailable:
            heading=L"Profile needs attention";
            detail=L"Saveborne could not safely open the existing profile. It has not been replaced. Backup tools are held; see the discovery error and keep your existing settings and recovery key.";break;
        case WorkspaceState::Demo:
            heading=L"Sample library — profile actions disabled";
            detail=L"This is --demo mode. Close this window and open Saveborne.exe without arguments to discover real saves and use setup, local backups and history.";break;
        default:break;
        }
        workspace_heading_.Text(heading);workspace_detail_.Text(detail);
        const bool ready=state==WorkspaceState::Ready;
        setup_button_.Visibility(state==WorkspaceState::MissingProfile?Visibility::Visible:Visibility::Collapsed);
        import_button_.Visibility(state==WorkspaceState::MissingProfile || state==WorkspaceState::ConfigurationReview?Visibility::Visible:Visibility::Collapsed);
        if(history_command_) history_command_.IsEnabled(ready);
        if(settings_command_) settings_command_.IsEnabled(ready);
        if(backup_command_) backup_command_.IsEnabled(false);
        if(library_list_) select_library_game();
        if(state==WorkspaceState::MissingProfile && !setup_suggested_ && !demo_mode && !isolated_fixture && !closing_){setup_suggested_=true;navigate_device_page(L"settings");}
    }

    Border build_workspace_status() {
        Border card;card.Padding(Thickness{16,12,16,12});card.CornerRadius(CornerRadius{8,8,8,8});
        if(!Windows::UI::ViewManagement::AccessibilitySettings().HighContrast()) card.Background(surface(39,39,39));
        StackPanel content;content.Spacing(8);
        workspace_heading_=label(L"",18);workspace_detail_=label(L"",13);
        content.Children().Append(workspace_heading_);content.Children().Append(workspace_detail_);
        Grid actions;actions.ColumnSpacing(8);actions.RowSpacing(8);
        for(unsigned index=0;index<2;++index){ColumnDefinition column;column.Width(GridLength{1,GridUnitType::Star});actions.ColumnDefinitions().Append(column);}
        for(unsigned index=0;index<4;++index){RowDefinition row;row.Height(GridLength{1,GridUnitType::Auto});actions.RowDefinitions().Append(row);}
        setup_button_=Button();setup_button_.Content(box_value(L"Set up this device…"));
        setup_button_.Click([this](auto const&,auto const&){set_up_saveborne();});actions.Children().Append(setup_button_);
        import_button_=Button();import_button_.Content(box_value(L"Optional migration utility…"));
        import_button_.Click([this](auto const&,auto const&){import_legacy_profile();});actions.Children().Append(import_button_);
        const std::array<Button,2> buttons{setup_button_,import_button_};
        for(const auto& button:buttons)button.HorizontalAlignment(HorizontalAlignment::Stretch);
        actions.SizeChanged([buttons](auto const& sender,const SizeChangedEventArgs& size){
            const auto grid=sender.template as<Grid>();
            const bool wide=size.NewSize().Width>=520;
            grid.ColumnDefinitions().GetAt(1).Width(GridLength{wide?1.0:0.0,GridUnitType::Star});
            for(unsigned index=0;index<buttons.size();++index){
                Grid::SetColumn(buttons[index],wide?index%2:0);
                Grid::SetRow(buttons[index],wide?index/2:index);
            }
        });
        content.Children().Append(actions);card.Child(content);
        update_workspace_state(demo_mode?WorkspaceState::Demo:initial_config.empty()?WorkspaceState::Checking:WorkspaceState::ConfigurationReview);
        return card;
    }

    StackPanel build_library_tools() {
        StackPanel tools;target_commands_=CommandBar();target_commands_.DefaultLabelPosition(CommandBarDefaultLabelPosition::Right);target_commands_.HorizontalAlignment(HorizontalAlignment::Left);
        AppBarButton refresh;refresh.Label(L"Refresh");refresh.Icon(SymbolIcon(Symbol::Refresh));refresh.Click([this](auto const&,auto const&){start_target_import({},TargetReadMode::Windows);});target_commands_.PrimaryCommands().Append(refresh);
        library_smart_sync_=AppBarButton();library_smart_sync_.Label(L"SmartSync");library_smart_sync_.Icon(SymbolIcon(Symbol::Sync));ToolTipService::SetToolTip(library_smart_sync_,box_value(L"Sync all enabled games with Google Drive"));library_smart_sync_.Click([this](auto const&,auto const&){smart_sync_all_games();});target_commands_.PrimaryCommands().Append(library_smart_sync_);
        smart_sync_stop_=AppBarButton();smart_sync_stop_.Label(L"Stop after this game");smart_sync_stop_.Icon(SymbolIcon(Symbol::Cancel));smart_sync_stop_.Visibility(Visibility::Collapsed);smart_sync_stop_.Click([this](auto const&,auto const&){smart_sync_stop_requested_=true;});target_commands_.PrimaryCommands().Append(smart_sync_stop_);
        AppBarButton add;add.Label(L"Add save location…");add.Icon(SymbolIcon(Symbol::Add));MenuFlyout locations;MenuFlyoutItem folder;folder.Text(L"Save folder…");folder.Click([this](auto const&,auto const&){add_custom_save(false);});locations.Items().Append(folder);MenuFlyoutItem file;file.Text(L"Save file…");file.Click([this](auto const&,auto const&){add_custom_save(true);});locations.Items().Append(file);locations.Items().Append(MenuFlyoutSeparator());MenuFlyoutItem emulator;emulator.Text(L"Scan emulator location…");emulator.Click([this](auto const&,auto const&){choose_adapter_root();});locations.Items().Append(emulator);add.Flyout(locations);target_commands_.PrimaryCommands().Append(add);
        AppBarButton more;more.Label(L"More");more.Icon(SymbolIcon(Symbol::More));MenuFlyout options;MenuFlyoutItem hidden;hidden.Text(L"Hidden games…");hidden.Click([this](auto const&,auto const&){show_hidden_games();});options.Items().Append(hidden);more.Flyout(options);target_commands_.PrimaryCommands().Append(more);
        tools.Children().Append(target_commands_);targets_note_=label(L"",13);tools.Children().Append(targets_note_);
        library_smart_sync_status_=label(L"",13);library_smart_sync_status_.Visibility(Visibility::Collapsed);tools.Children().Append(library_smart_sync_status_);
        smart_sync_login_=Button();
        smart_sync_login_.Content(box_value(L"Reconnect Google Drive"));
        smart_sync_login_.Visibility(Visibility::Collapsed);
        smart_sync_login_.Click([this](auto const&,auto const&){
            if(closing_ || quit_requested_ || profile_job_busy_ || cloud_busy_ || smart_sync_running_ || !smart_sync_login_matches())return;
            run_cloud_action(L"reconnect",{},{},{},nullptr,0,nullptr,{},false,smart_sync_login_route_);
        });
        tools.Children().Append(smart_sync_login_);
        library_smart_sync_progress_=ProgressBar();library_smart_sync_progress_.Visibility(Visibility::Collapsed);Automation::AutomationProperties::SetName(library_smart_sync_progress_,L"SmartSync games checked");tools.Children().Append(library_smart_sync_progress_);
        location_note_=label(L"",12);return tools;
    }
    fire_and_forget refresh_console_catalogs(){
        const auto lifetime=get_strong();if(closing_ || quit_requested_ || catalog_refresh_busy_ || update_installing_ || demo_mode || !profile_mode_)co_return;
        catalog_refresh_busy_=true;struct PendingCatalog{bool& busy;~PendingCatalog(){busy=false;}} pending{catalog_refresh_busy_};
        try{catalog_refresh_button_.IsEnabled(false);catalog_refresh_status_.Text(L"Updating public console title catalogs…");
            const auto directory=profile_directory();const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_media(directory,"{\"action\":\"refresh_titles\"}");co_await ui;
            if(closing_ || quit_requested_)co_return;catalog_refresh_button_.IsEnabled(true);
            if(result.code){catalog_refresh_status_.Text(L"Catalog update failed. Cached names were retained.");co_return;}
            std::wstring message;const auto rows=Windows::Data::Json::JsonObject::Parse(result.json).GetNamedArray(L"sources");
            for(const auto& item:rows){const auto row=item.GetObject();if(!message.empty())message+=L" · ";message+=platform_name(std::wstring(row.GetNamedString(L"platform")));message+=row.GetNamedNumber(L"status")==0?L": "+std::to_wstring(static_cast<std::uint64_t>(row.GetNamedNumber(L"entries")))+L" entries":L": update unavailable; cached names kept";}
            catalog_refresh_status_.Text(message);if(target_busy_)inventory_refresh_pending_=true;else start_target_import({},TargetReadMode::Windows);
        }catch(...){if(closing_ || quit_requested_)co_return;catalog_refresh_button_.IsEnabled(true);catalog_refresh_status_.Text(L"Catalog update could not complete. Cached names were retained.");}
    }
    ScrollViewer build_settings() {
        StackPanel page;
        page.Spacing(16);
        page.Padding(Thickness{36,28,36,28});
        page.HorizontalAlignment(HorizontalAlignment::Stretch);
        page.Children().Append(label(L"Settings",28));
        page.Children().Append(build_workspace_status());
        const auto section=[this](const wchar_t* title,StackPanel& content){
            Border card;
            card.Padding(Thickness{20,18,20,18});
            card.CornerRadius(CornerRadius{8,8,8,8});
            if(!high_contrast_)card.Background(surface(39,39,39));
            content=StackPanel();
            content.Spacing(14);
            content.Children().Append(label(title,20));
            card.Child(content);
            return card;
        };
        Grid cards;
        for(unsigned index=0;index<2;++index){
            ColumnDefinition column;column.Width(GridLength{index==0?1.0:0.0,GridUnitType::Star});cards.ColumnDefinitions().Append(column);
        }
        StackPanel left_cards;left_cards.Spacing(16);
        StackPanel right_cards;right_cards.Spacing(16);right_cards.Visibility(Visibility::Collapsed);
        Grid::SetColumn(right_cards,1);
        cards.Children().Append(left_cards);cards.Children().Append(right_cards);
        StackPanel discovery;
        const auto discovery_card=section(L"Game discovery",discovery);
        discovery.Children().Append(build_settings_tools());
        Button locations;locations.Content(box_value(L"Add an emulator location…"));
        locations.Click([this](auto const&,auto const&){choose_adapter_root();});
        discovery.Children().Append(locations);
        left_cards.Children().Append(discovery_card);
        const auto background_card=build_background_settings();
        left_cards.Children().Append(background_card);
        StackPanel library;
        const auto library_card=section(L"Artwork and game names",library);
        Button artwork;artwork.Content(box_value(L"SteamGridDB settings…"));
        artwork.Click([this](auto const&,auto const&){configure_artwork();});
        library.Children().Append(artwork);
        catalog_refresh_status_=label(catalog_refresh_busy_?L"Updating public console title catalogs…":L"Console title catalogs are cached on this device.",13);
        catalog_refresh_button_=Button();catalog_refresh_button_.Content(box_value(L"Update title catalogs"));catalog_refresh_button_.IsEnabled(!catalog_refresh_busy_);
        catalog_refresh_button_.Click([this](auto const&,auto const&){refresh_console_catalogs();});
        library.Children().Append(catalog_refresh_button_);
        library.Children().Append(catalog_refresh_status_);
        library.Children().Append(label(L"PlayStation names use locally imported titles. Missing PS4 and PS5 IDs can also be looked up online. Counts include regional and product variants.",13));
        left_cards.Children().Append(library_card);
        StackPanel support;
        const auto support_card=section(L"Activity and diagnostics",support);
        support.Children().Append(label(L"Review transfer progress, warnings and errors from your games.",14));
        Button activity;activity.Content(box_value(L"Open Activity"));
        activity.Click([this](auto const&,auto const&){navigate_device_page(L"activity");});
        support.Children().Append(activity);
        Button diagnostics;diagnostics.Content(box_value(L"Open diagnostic reports"));
        diagnostics.Click([this](auto const&,auto const&){
            try {
                const auto directory=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"Diagnostics";
                if(std::filesystem::is_directory(directory))ShellExecuteW(nullptr,L"open",directory.c_str(),nullptr,nullptr,SW_SHOWNORMAL);
                else show_error(L"No diagnostic reports",L"Saveborne has no diagnostic folder on this device yet.");
            }catch(...){show_error(L"Diagnostic reports unavailable",L"Windows could not open the diagnostic folder.");}
        });
        support.Children().Append(diagnostics);
        left_cards.Children().Append(support_card);
        const auto updates_card=build_update_settings();left_cards.Children().Append(updates_card);
        page.Children().Append(cards);
        ScrollViewer scroll;
        scroll.Content(page);
        scroll.HorizontalContentAlignment(HorizontalAlignment::Stretch);
        scroll.SizeChanged([cards,left_cards,right_cards,discovery_card,background_card,library_card,support_card,updates_card,was_wide=false](auto const&,const SizeChangedEventArgs& size) mutable {
            const auto width=std::max(0.0,static_cast<double>(size.NewSize().Width));
            const bool wide=width>=980;
            if(wide==was_wide)return;
            was_wide=wide;
            // Each column keeps its own natural card heights. Reparent only at
            // the breakpoint; a short card must not stretch to its neighbour.
            left_cards.Children().Clear();right_cards.Children().Clear();
            cards.ColumnSpacing(wide?16:0);
            cards.ColumnDefinitions().GetAt(1).Width(GridLength{wide?1.0:0.0,GridUnitType::Star});
            right_cards.Visibility(wide?Visibility::Visible:Visibility::Collapsed);
            const std::array<Border,5> sections{discovery_card,background_card,library_card,support_card,updates_card};
            for(unsigned index=0;index<sections.size();++index){
                (wide && index%2?right_cards:left_cards).Children().Append(sections[index]);
            }
        });
        return scroll;
    }
    StackPanel build_settings_tools() {
        StackPanel tools;tools.Spacing(12);
        Button find;find.Content(box_value(L"Rescan installations"));find.Click([this](auto const&,auto const&){start_location_inventory();});tools.Children().Append(find);
        Button stop;stop.Content(box_value(L"Stop scan"));stop.Click([this](auto const&,auto const&){if(inventory_running_) {inventory_cancel_->store(true);++inventory_generation_;inventory_running_=false;location_note_.Text(L"Discovery stopped. Existing locations retained.");}});tools.Children().Append(stop);
        tools.Children().Append(location_note_);return tools;
    }
    fire_and_forget choose_title_database() {
        const auto lifetime = get_strong();
        try {
            Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());
            picker.CommitButtonText(L"Use title database");
            picker.FileTypeFilter().Append(L".csv");
            if (const auto file = co_await picker.PickSingleFileAsync()) {
                title_database_ = file.Path();
                targets_note_.Text(L"Title database selected. Scan Cemu saves to apply it.");
            }
        } catch (const hresult_error&) {
            targets_note_.Text(L"Couldn't select the title database.");
        }
    }

    fire_and_forget choose_cemu() {
        const auto lifetime = get_strong();
        try {
            Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());
            picker.CommitButtonText(L"Scan MLC folder");
            if (const auto folder = co_await picker.PickSingleFolderAsync()) {
                start_target_import(std::wstring(folder.Path()), TargetReadMode::Cemu);
            }
        } catch (const hresult_error&) {
            targets_note_.Text(L"Couldn't select the Cemu MLC folder.");
        }
    }

    std::string windows_discovery_request(const std::map<std::wstring,std::vector<std::wstring>>* selected_override=nullptr) {
        using namespace Windows::Data::Json;
        if(isolated_fixture && initial_config.empty()){
            JsonObject locations;const auto root=profile_directory()/L"FixtureLocations";
            locations.Insert(L"documents",JsonValue::CreateStringValue((root/L"Documents").wstring()));locations.Insert(L"roaming",JsonValue::CreateStringValue((root/L"Roaming").wstring()));locations.Insert(L"local",JsonValue::CreateStringValue((root/L"Local").wstring()));JsonObject request;request.Insert(L"locations",locations);return to_string(request.Stringify());
        }
        JsonObject locations;
        locations.Insert(L"documents", JsonValue::CreateStringValue(known_folder(FOLDERID_Documents)));
        locations.Insert(L"roaming", JsonValue::CreateStringValue(known_folder(FOLDERID_RoamingAppData)));
        locations.Insert(L"local", JsonValue::CreateStringValue(known_folder(FOLDERID_LocalAppData)));
        locations.Insert(L"home", JsonValue::CreateStringValue(known_folder(FOLDERID_Profile)));
        auto roots = selected_override?*selected_override:selected_roots_;
        for(const auto& path:saveborne::quiver_data_roots()) roots[L"discovered-quiver"].push_back(path);
        for (const auto& [key, paths] : discovered_save_roots_) {
            auto& target = roots[key];
            target.insert(target.end(), paths.begin(), paths.end());
        }
        std::vector<wchar_t> dolphin(32768);
        DWORD length = static_cast<DWORD>(dolphin.size() * sizeof(wchar_t));
        if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Dolphin Emulator", L"UserConfigPath",
                RRF_RT_REG_SZ, nullptr, dolphin.data(), &length) == ERROR_SUCCESS && dolphin[0]) {
            roots[L"dolphin"].emplace_back(dolphin.data());
        }
        length = static_cast<DWORD>(dolphin.size() * sizeof(wchar_t));
        if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\WheelWizard", L"AppDataLocation",
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, nullptr, dolphin.data(), &length) == ERROR_SUCCESS && dolphin[0]) {
            roots[L"wheelwizard"].emplace_back(dolphin.data());
        }
        JsonObject selected;
        for (const auto& [key, paths] : roots) {
            JsonArray values;
            for (const auto& path : paths) values.Append(JsonValue::CreateStringValue(path));
            selected.Insert(key, values);
        }
        locations.Insert(L"selected", selected);
        JsonObject executables;
        for (const auto& [key, paths] : discovered_executables_) {
            JsonArray values;
            for (const auto& path : paths) values.Append(JsonValue::CreateStringValue(path));
            executables.Insert(key, values);
        }
        locations.Insert(L"executables", executables);
        JsonObject request;
        request.Insert(L"locations", locations);
        if (!config_path_.empty()) request.Insert(L"config", JsonValue::CreateStringValue(config_path_));
        if (!title_database_.empty()) request.Insert(L"cemu_database", JsonValue::CreateStringValue(title_database_));
        return to_string(request.Stringify());
    }

    void start_location_inventory() {
        if(isolated_fixture) return;
        if (inventory_running_) return;
        std::wstring cache;
        std::vector<std::wstring> priority;
        try {
            const auto local = known_folder(FOLDERID_LocalAppData);
            cache = local + L"\\Saveborne\\cache\\installations-v1.json";
            priority = {local + L"\\Programs", local + L"\\Microsoft\\WinGet\\Packages"};
        } catch (const hresult_error&) {
            location_note_.Text(L"Automatic installation lookup is unavailable.");
            return;
        }
        inventory_cancel_ = std::make_shared<std::atomic_bool>(false);
        inventory_running_ = true;
        const auto generation = ++inventory_generation_;
        auto queue = window_.DispatcherQueue();
        std::thread([weak = get_weak(), queue, cache = std::move(cache), priority = std::move(priority),
                     cancel = inventory_cancel_, generation] {
            const auto background = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            auto report = [weak, queue, generation](std::vector<std::pair<std::wstring, std::wstring>> found,
                    std::vector<std::pair<std::wstring, std::wstring>> hints,
                    std::uint64_t examined, std::uint64_t skipped, bool finished, bool failed) {
                try { queue.TryEnqueue([weak, generation, found = std::move(found), hints = std::move(hints), examined, skipped, finished, failed] {
                    const auto app = weak.get();
                    if (!app || app->inventory_generation_ != generation) return;
                    bool changed = false;
                    for (const auto& [adapter, path] : found) {
                        auto& paths = app->discovered_executables_[adapter];
                        if (std::find(paths.begin(), paths.end(), path) == paths.end()) {
                            paths.push_back(path);
                            changed = true;
                        }
                    }
                    for (const auto& [key, path] : hints) {
                        auto& paths = app->discovered_save_roots_[key];
                        if (std::find(paths.begin(), paths.end(), path) == paths.end()) {
                            paths.push_back(path);
                            changed = true;
                        }
                    }
                    app->inventory_running_ = !finished;
                    auto note = std::wstring(failed ? L"Installation lookup stopped · partial results retained"
                        : finished ? L"Installation lookup finished" : L"Looking for installations");
                    note += L" · " + std::to_wstring(examined) + L" entries · " + std::to_wstring(skipped) + L" skipped";
                    app->location_note_.Text(note);
                    if (changed && app->automatic_discovery_requested_) {
                        if (app->target_busy_) app->inventory_refresh_pending_ = true;
                        else app->start_target_import({}, TargetReadMode::Windows);
                    }
                }); } catch (const hresult_error&) {
                    // Closing the window may disconnect its dispatcher.
                }
            };
            try {
                init_apartment(apartment_type::multi_threaded);
                struct ApartmentScope { ~ApartmentScope() { uninit_apartment(); } } apartment;
                using namespace Windows::Data::Json;
                std::vector<wchar_t> text(1'048'576);
                JsonArray catalog;
                std::set<std::wstring> known;
                std::vector<std::pair<std::wstring, std::wstring>> pending;
                std::vector<std::pair<std::wstring, std::wstring>> pending_hints;
                if (saveborne_location_catalog_load(cache.data(), cache.size(), text.data(), text.size()) == 0) {
                    for (const auto& value : JsonArray::Parse(text.data())) {
                        const auto entry = value.GetObject();
                        const std::wstring path(entry.GetNamedString(L"executable"));
                        const auto attributes = GetFileAttributesW(path.c_str());
                        if (attributes == INVALID_FILE_ATTRIBUTES || (attributes & FILE_ATTRIBUTE_DIRECTORY)) continue;
                        if (known.insert(path).second) {
                            catalog.Append(value);
                            pending.emplace_back(std::wstring(entry.GetNamedString(L"adapter")), path);
                        }
                    }
                }
                report(std::move(pending), {}, 0, 0, false, false);
                pending.clear();
                auto roots = saveborne::installed_application_roots();
                roots.insert(roots.end(), priority.begin(), priority.end());
                const auto volumes = saveborne::local_volume_roots();
                roots.insert(roots.end(), volumes.begin(), volumes.end());
                JsonArray roots_json;
                for (const auto& root : roots) roots_json.Append(JsonValue::CreateStringValue(root));
                const auto encoded = to_string(roots_json.Stringify());
                void* raw{};
                auto code = saveborne_location_search_create(reinterpret_cast<const std::uint8_t*>(encoded.data()), encoded.size(), &raw);
                if (code != 0) {
                    report({}, {}, 0, 0, true, true);
                } else {
                    std::unique_ptr<void, decltype(&saveborne_location_search_destroy)> search(raw, saveborne_location_search_destroy);
                    auto last_report = std::chrono::steady_clock::now();
                    bool dirty = false;
                    while (!cancel->load()) {
                        code = saveborne_location_search_step(search.get(), 1024, text.data(), text.size());
                        if (code != 0) { report(std::move(pending), std::move(pending_hints), 0, 0, true, true); break; }
                        const auto progress = JsonObject::Parse(text.data());
                        for (const auto& value : progress.GetNamedArray(L"found")) {
                            const auto entry = value.GetObject();
                            const std::wstring path(entry.GetNamedString(L"executable"));
                            if (known.insert(path).second) {
                                catalog.Append(value);
                                pending.emplace_back(std::wstring(entry.GetNamedString(L"adapter")), path);
                                dirty = true;
                            }
                        }
                        for (const auto& value : progress.GetNamedArray(L"save_hints")) {
                            const auto hint = value.GetObject();
                            const auto kind = hint.GetNamedString(L"kind");
                            const auto key = kind == L"quiver-library" ? L"discovered-quiver" : kind == L"retro-rewind-pack" ? L"discovered-retrorewind" : L"discovered-wii-nand";
                            pending_hints.emplace_back(key, std::wstring(hint.GetNamedString(L"path")));
                        }
                        const auto finished = progress.GetNamedBoolean(L"complete");
                        const auto now = std::chrono::steady_clock::now();
                        if (finished || now - last_report >= std::chrono::seconds(1)) {
                            if (dirty && !cancel->load()) {
                                const auto json = to_string(catalog.Stringify());
                                const auto saved = saveborne_location_catalog_save(cache.data(), cache.size(),
                                    reinterpret_cast<const std::uint8_t*>(json.data()), json.size());
                                dirty = saved != 0;
                            }
                            report(std::move(pending), std::move(pending_hints), static_cast<std::uint64_t>(progress.GetNamedNumber(L"entries_examined")),
                                static_cast<std::uint64_t>(progress.GetNamedNumber(L"skipped")), finished, false);
                            pending.clear();
                            pending_hints.clear();
                            last_report = now;
                        }
                        if (finished) break;
                        std::this_thread::sleep_for(std::chrono::milliseconds(2));
                    }
                }
            } catch (const hresult_error&) {
                report({}, {}, 0, 0, true, true);
            } catch (const std::exception&) {
                report({}, {}, 0, 0, true, true);
            }
            if (background) SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
        }).detach();
    }

    fire_and_forget review_retro_rewind_files() {
        const auto lifetime = get_strong();
        if (rewind_review_busy_) co_return;
        rewind_review_busy_ = true;
        try {
            const auto request = windows_discovery_request();
            const apartment_context ui;
            const auto started = std::chrono::steady_clock::now();
            co_await resume_background();
            std::vector<wchar_t> text(1'048'576);
            const auto code = saveborne_retro_rewind_files(reinterpret_cast<const std::uint8_t*>(request.data()),
                request.size(), text.data(), text.size());
            const auto milliseconds = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - started).count();
            co_await ui;
            rewind_review_busy_ = false;
            if (code != 0) {
                targets_note_.Text(L"Couldn't inspect the configured Retro Rewind save locations.");
                record_event(L"Retro Rewind location review failed (code " + std::to_wstring(code) + L").");
                co_return;
            }
            const auto files = Windows::Data::Json::JsonArray::Parse(text.data());
            std::wstring summary = L"Known and configured locations · " + std::to_wstring(milliseconds) + L" ms\n"
                L"Filename and size review only. Game profiles and file compatibility have not been verified.\n\n";
            for (const auto& value : files) {
                const auto file = value.GetObject();
                summary += file.GetNamedString(L"role") == L"rating" ? L"RRRating.pul · Retro Rewind ratings\n" : L"rksys.dat · Game profiles\n";
                summary += std::wstring(file.GetNamedString(L"path")) + L"\n"
                    + std::to_wstring(static_cast<std::uint64_t>(file.GetNamedNumber(L"bytes"))) + L" bytes\n\n";
            }
            if (files.Size() == 0) summary += L"No matching files were found in configured locations. Add a save location or let installation lookup finish.";
            TextBox contents;
            contents.Text(summary);
            contents.IsReadOnly(true);
            contents.TextWrapping(TextWrapping::WrapWholeWords);
            contents.MaxHeight(520);
            contents.MinWidth(460);
            ScrollViewer::SetVerticalScrollBarVisibility(contents, ScrollBarVisibility::Auto);
            ContentDialog dialog;
            dialog.XamlRoot(window_.Content().as<FrameworkElement>().XamlRoot());
            dialog.Title(box_value(L"Retro Rewind save files"));
            dialog.Content(contents);
            dialog.CloseButtonText(L"Close");
            record_event(L"Retro Rewind location review completed in " + std::to_wstring(milliseconds) + L" ms.");
            co_await dialog.ShowAsync();
        } catch (const hresult_error&) {
            rewind_review_busy_ = false;
            record_event(L"Retro Rewind location review could not be displayed.");
        }
    }

    fire_and_forget add_custom_save(bool file){
        const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;
        if(!profile_mode_ || workspace_state_!=WorkspaceState::Ready){show_error(L"Set up this device first",L"Finish Saveborne setup before adding a save. Existing files are kept.");co_return;}
        try{
            std::wstring path;if(file){Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());picker.FileTypeFilter().Append(L"*");if(const auto selected=co_await picker.PickSingleFileAsync())path=selected.Path();}else{Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());if(const auto selected=co_await picker.PickSingleFolderAsync())path=selected.Path();}if(closing_ || quit_requested_ || path.empty())co_return;
            // Reuse a discovered identity instead of hiding it behind a second
            // custom ID. Filter cheaply by spelling, then confirm object identity
            // so case-sensitive directories are never merged on name alone.
            const auto selected_path=std::filesystem::path(path).lexically_normal().make_preferred();const auto selected_text=selected_path.wstring();
            for(const auto& game:library_data_){
                if((game.kind==L"FILE")!=file)continue;
                const auto known_path=std::filesystem::path(game.path).lexically_normal().make_preferred();const auto known_text=known_path.wstring();
                if(CompareStringOrdinal(selected_text.data(),static_cast<int>(selected_text.size()),known_text.data(),static_cast<int>(known_text.size()),TRUE)!=CSTR_EQUAL)continue;
                std::error_code error;if(!std::filesystem::equivalent(saveborne::native_local_path(selected_path),saveborne::native_local_path(known_path),error) || error)continue;
                const auto existing=game;library_search_.Text(L"");filter_library(existing.id);
                library_summary_.Text(L"Already in your library · "+existing.name);
                record_event(L"Opened existing save entry; its identity, settings and backup history were kept.");co_return;
            }
            const auto default_name=file?std::filesystem::path(path).stem().wstring():std::filesystem::path(path).filename().wstring();TextBox name;name.Header(box_value(L"Game name"));name.MaxLength(512);name.Text(default_name);TextBox application;application.Header(box_value(L"Application or emulator"));application.MaxLength(256);application.Text(L"Custom game");
            StackPanel form;form.Spacing(12);form.Children().Append(name);form.Children().Append(application);form.Children().Append(label(L"Add this exact save to the library. Files stay where they are. Before backing up, use Properties → Game executable to identify its writer, or configure Launch setup for cloud play.",14));
            ContentDialog confirm;confirm.XamlRoot(window_.Content().XamlRoot());confirm.Title(box_value(file?L"Add a save file":L"Add a save folder"));confirm.Content(form);confirm.PrimaryButtonText(L"Add game");confirm.CloseButtonText(L"Cancel");confirm.DefaultButton(ContentDialogButton::Close);if(co_await confirm.ShowAsync()!=ContentDialogResult::Primary || closing_ || quit_requested_)co_return;
            std::wstring title;auto candidate=std::filesystem::path(path);for(unsigned depth=0;depth<4 && !candidate.empty();++depth,candidate=candidate.parent_path()){const auto leaf=candidate.filename().wstring();const bool sony=leaf.size()==9 && (_wcsnicmp(leaf.c_str(),L"CUSA",4)==0 || _wcsnicmp(leaf.c_str(),L"PPSA",4)==0) && leaf.find_first_not_of(L"0123456789",4)==std::wstring::npos;if(sony || (leaf.size()==16 && leaf.find_first_not_of(L"0123456789abcdefABCDEF")==std::wstring::npos && leaf.find_first_not_of(L"0")!=std::wstring::npos)){title=leaf;break;}}
            const auto entered_name=name.Text();const auto registered_name=title.size()==9 && std::wstring(entered_name.c_str())==default_name?hstring{title}:entered_name;
            using namespace Windows::Data::Json;JsonObject change;change.Insert(L"operation",JsonValue::CreateStringValue(L"save_custom"));change.Insert(L"id",JsonValue::CreateNullValue());change.Insert(L"name",JsonValue::CreateStringValue(registered_name));change.Insert(L"emulator",JsonValue::CreateStringValue(application.Text()));change.Insert(L"kind",JsonValue::CreateStringValue(file?L"FILE":L"DIR"));change.Insert(L"path",JsonValue::CreateStringValue(path));change.Insert(L"title_id",JsonValue::CreateStringValue(title));edit_game(LibraryGame{},change);
        }catch(...){if(!closing_ && !quit_requested_)show_error(L"Save was not added",L"The selected location could not be registered. Existing files were kept.");}
    }
    fire_and_forget choose_adapter_root() {
        const auto lifetime = get_strong();
        if(closing_ || quit_requested_ || demo_mode) co_return;
        bool owned=false;const auto finish=[this,&owned]()noexcept{if(owned){owned=false;finish_profile_job();}};
        struct Release{decltype(finish)& call;~Release(){call();}} release{finish};
        try {
            ComboBox choice;
            choice.HorizontalAlignment(HorizontalAlignment::Stretch);
            for (const auto& [name, key] : std::array<std::pair<const wchar_t*, const wchar_t*>, 25>{{
                {L"Cemu MLC", L"cemu"}, {L"Dolphin User", L"dolphin"}, {L"PrimeHack User", L"primehack"},
                {L"melonDS", L"melonds"}, {L"mGBA", L"mgba"}, {L"DuckStation memory cards", L"duckstation"},
                {L"PCSX2 memory cards", L"pcsx2"}, {L"PPSSPP SAVEDATA", L"ppsspp"},
                {L"RPCS3 savedata", L"rpcs3"}, {L"Vita3K savedata", L"vita3k"},
                {L"RetroArch saves", L"retroarch"}, {L"RMG saves", L"rmg"},
                {L"Azahar Nintendo 3DS", L"azahar"}, {L"Citra Nintendo 3DS", L"citra"},
                {L"Ryujinx user save store", L"ryujinx"}, {L"Yuzu user save store", L"yuzu"},
                {L"Suyu user save store", L"suyu"}, {L"xemu HDD file", L"xemu-hdd"},
                {L"Lichii user save store", L"lichii"},
                {L"xemu EEPROM file", L"xemu-eeprom"}, {L"Xenia content store", L"xenia"},
                {L"MAME saves", L"mame"}, {L"ScummVM saves", L"scummvm"},
                {L"Quiver library or Apps", L"quiver"}, {L"Wheel Wizard app data", L"wheelwizard"}
            }}) {
                ComboBoxItem item;
                item.Content(box_value(hstring(name)));
                item.Tag(box_value(hstring(key)));
                choice.Items().Append(item);
            }
            choice.SelectedIndex(0);
            ContentDialog dialog;
            dialog.XamlRoot(window_.Content().as<FrameworkElement>().XamlRoot());
            dialog.Title(box_value(L"Add save location"));
            dialog.Content(choice);
            dialog.PrimaryButtonText(L"Choose location");
            dialog.CloseButtonText(L"Cancel");
            if (co_await dialog.ShowAsync() != ContentDialogResult::Primary || closing_ || quit_requested_) co_return;
            const auto key = unbox_value<hstring>(choice.SelectedItem().as<ComboBoxItem>().Tag());
            std::wstring path;
            if (key == L"xemu-hdd" || key == L"xemu-eeprom") {
                Microsoft::Windows::Storage::Pickers::FileOpenPicker picker(window_.AppWindow().Id());
                picker.FileTypeFilter().Append(L"*");
                if (const auto file = co_await picker.PickSingleFileAsync()) path = file.Path();
            } else {
                Microsoft::Windows::Storage::Pickers::FolderPicker picker(window_.AppWindow().Id());
                if (const auto folder = co_await picker.PickSingleFolderAsync()) path = folder.Path();
            }
            if (closing_ || quit_requested_ || path.empty()) co_return;
            if(!co_await wait_for_profile_work(L"Save-location setup queued after the current transfer…"))co_return;
            auto updated=selected_roots_;
            updated[std::wstring(key)].push_back(std::move(path));
            if(profile_mode_ && !demo_mode) {
                const auto request=windows_discovery_request(&updated);const auto directory=profile_directory();const apartment_context ui;
                profile_job_busy_=true;owned=true;targets_note_.Text(L"Saving this location for future sessions…");
                co_await resume_background();const auto result=saveborne::remember_profile_discovery(directory,request);co_await ui;
                finish();if(closing_ || quit_requested_)co_return;
                if(result.code!=0) {show_error(L"Could not save this location",L"The location could not be stored in your Saveborne profile. Existing settings were retained. Try again after other operations finish.");co_return;}
                record_event(L"Selected save location stored in the encrypted profile.");
            }
            selected_roots_=std::move(updated);
            if(target_busy_)inventory_refresh_pending_=true;else start_target_import({}, TargetReadMode::Windows);
        } catch (...) {
            finish();if(closing_ || quit_requested_)co_return;
            targets_note_.Text(L"Couldn't select the save location.");
        }
    }

    void start_target_import(std::wstring source = {}, TargetReadMode mode = TargetReadMode::Configuration) {
        if(demo_mode) return;
        if(mode==TargetReadMode::Configuration) {profile_mode_=false;update_workspace_state(demo_mode?WorkspaceState::Demo:WorkspaceState::ConfigurationReview);}
        if(isolated_fixture && !initial_config.empty()) {mode=TargetReadMode::Configuration;source=initial_config;}
        if (target_busy_) {
            targets_note_.Text(L"Save discovery is already running.");
            return;
        }
        if (source.empty()) source = config_path_;
        std::string request;
        if (mode == TargetReadMode::Windows) {
            automatic_discovery_requested_ = true;
            try {
                request = windows_discovery_request();
            } catch (const hresult_error&) {
                targets_note_.Text(L"Couldn't resolve the Windows save locations.");
                return;
            }
        }
        targets_note_.Text(L"Reading save targets…");
        target_busy_ = true;
        target_commands_.IsEnabled(false);
        config_picker_.IsEnabled(false);
        const auto generation = ++target_generation_;
        saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::discovery_started,static_cast<unsigned>(mode));
        auto queue = window_.DispatcherQueue();
        std::thread([weak = get_weak(), queue, config = std::move(source), request = std::move(request),
                     database = title_database_, profile = profile_directory(), use_profile = profile_mode_, mode, generation] {
            const auto background = mode == TargetReadMode::Windows
                && SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            std::vector<wchar_t> text(1'048'576);
            std::uint32_t code{};
            std::uint32_t catalog_code=5;
            auto workspace=WorkspaceState::ConfigurationReview;
            switch (mode) {
                case TargetReadMode::Windows:
                    if(use_profile) {
                        const auto result=saveborne::discover_profile_saves(profile,request);
                        catalog_code=result.catalog_code;
                        workspace=result.code==0?WorkspaceState::Ready:result.code==23?WorkspaceState::MissingProfile:WorkspaceState::Unavailable;
                        if(result.code!=23) {
                            code=result.code;
                            if(code==0 && result.json.size()<text.size()) std::copy(result.json.begin(),result.json.end(),text.begin());
                            else if(code==0) code=3;
                            break;
                        }
                    }
                    code = saveborne_discover_windows(reinterpret_cast<const std::uint8_t*>(request.data()),
                        request.size(), text.data(), text.size());
                    break;
                case TargetReadMode::Cemu:
                    code = database.empty()
                        ? saveborne_discover_cemu(config.data(), config.size(), text.data(), text.size())
                        : saveborne_discover_cemu_with_titles(config.data(), config.size(),
                            database.data(), database.size(), text.data(), text.size());
                    break;
                case TargetReadMode::Configuration:
                    code = saveborne_configured_targets(config.data(), config.size(), text.data(), text.size());
                    break;
            }
            // Log fixed result codes before dispatch: a closing window or stale
            // UI generation must not erase the only evidence of a failed scan.
            saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::discovery_finished,code);
            if(mode==TargetReadMode::Windows && use_profile && workspace==WorkspaceState::Ready)
                saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::catalog_finished,catalog_code);
            try {
                queue.TryEnqueue([weak, code, catalog_code, generation, workspace, mode, text = std::move(text)] {
                    const auto app = weak.get();
                    if (!app || app->closing_ || app->target_generation_ != generation) return;
                    app->target_busy_ = false;
                    app->target_commands_.IsEnabled(true);
                    app->config_picker_.IsEnabled(app->check_.IsEnabled());
                    // This scan captured its protected settings before a name,
                    // artwork or discovery edit. Keep the current library until
                    // the coalesced refresh reads the new settings; an old scan
                    // must not paint over a successful edit (or flash an old
                    // failure while its replacement is already requested).
                    if(mode==TargetReadMode::Windows && app->inventory_refresh_pending_){
                        app->inventory_refresh_pending_=false;
                        app->start_target_import({},TargetReadMode::Windows);
                        return;
                    }
                    if(mode==TargetReadMode::Windows) app->update_workspace_state(demo_mode?WorkspaceState::Demo:workspace);
                    if (code != 0) {
                        app->targets_note_.Text(L"Couldn't read save targets from the selected source.");
                        app->show_error(L"Save discovery failed",L"Couldn't read save targets from the selected source. Previous results were retained.");
                        if (app->library_summary_) app->library_summary_.Text(L"Discovery could not complete · Previous results retained");
                        app->record_event(L"Save discovery failed (status "+std::to_wstring(code)+L").");
                        if(code==6 && app->inventory_refresh_pending_){app->inventory_refresh_pending_=false;app->start_target_import({},TargetReadMode::Windows);}
                        return;
                    }
                    try {
                        const auto rows = Windows::Data::Json::JsonArray::Parse(text.data());
                        app->targets_note_.Text(L"");
                        app->update_library(rows);
                        if(workspace==WorkspaceState::Ready)app->ensure_background_sync();
                        app->record_event(L"Configured target metadata read successfully.");
                        if(mode==TargetReadMode::Windows && workspace==WorkspaceState::Ready) {
                            if(catalog_code==0) app->record_event(L"Game database refreshed; ROM-only entries remain launch metadata.");
                            else {
                                app->targets_note_.Text(L"Saves are available. The game database could not be updated; existing records were retained.");
                                app->record_event(L"Game database unavailable; discovery results retained (status "+std::to_wstring(catalog_code)+L").");
                            }
                        }
                        if (app->inventory_refresh_pending_) {
                            app->inventory_refresh_pending_ = false;
                            app->start_target_import({}, TargetReadMode::Windows);
                        }
                        app->refresh_first_save_library();
                    } catch (const hresult_error&) {
                        app->targets_note_.Text(L"Couldn't display save targets from the selected source.");
                        app->record_event(L"Configured target display failed.");
                    }
                });
            } catch (const hresult_error&) {
                // The user can close the window during a configuration read.
            }
            if (background) SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
        }).detach();
    }

    static ScrollViewer build_about(bool high_contrast) {
        StackPanel page;
        page.Padding(Thickness{36, 28, 36, 28});
        page.Spacing(18);
        page.Children().Append(label(L"About", 28));
        Border product;
        product.Padding(Thickness{24, 22, 24, 22});
        product.CornerRadius(CornerRadius{8, 8, 8, 8});
        if (!high_contrast) product.Background(surface(39, 39, 39));
        StackPanel summary;
        summary.Spacing(10);
        summary.Children().Append(label(L"Saveborne", 26));
        summary.Children().Append(label(L"Game saves, across devices", 16));
        summary.Children().Append(label(L"Development preview · Core 0.1.0 · Windows x64", 13));
        summary.Children().Append(label(L"Native Windows game-save backups and cloud synchronization. This is a development preview. Pair your devices to share protected saves.", 14));
        HyperlinkButton source;
        source.Content(box_value(L"Project source on GitHub"));
        source.NavigateUri(Windows::Foundation::Uri(L"https://github.com/999marvin/Saveborne-Windows"));
        source.HorizontalAlignment(HorizontalAlignment::Left);
        summary.Children().Append(source);
        product.Child(summary);
        page.Children().Append(product);
        Expander preview;
        preview.Header(box_value(L"Preview capabilities"));
        preview.HorizontalAlignment(HorizontalAlignment::Stretch);
        preview.Content(label(L"Discover games, create encrypted backups, review history and restore saves from each game's menu. Google Drive supports verified cloud transfers and guarded Steam launch/exit synchronization. Connect a new device with a temporary local-network code, then choose the same cloud vault. Activity shows transfer progress and retained warnings.", 14));
        page.Children().Append(preview);
        page.Children().Append(label(L"Core dependencies", 20));
        page.Children().Append(label(L"Versions from Cargo.lock. Expand a component for its declared license and package source.", 13));
        struct Dependency { const wchar_t* name; const wchar_t* version; const wchar_t* license; };
        static constexpr Dependency dependencies[] = {
            {L"base64", L"0.22.1", L"MIT OR Apache-2.0"},
            {L"chacha20poly1305", L"0.10.1", L"Apache-2.0 OR MIT"},
            {L"getrandom", L"0.2.17", L"MIT OR Apache-2.0"},
            {L"flate2", L"1.1.11", L"MIT OR Apache-2.0"},
            {L"hkdf", L"0.12.4", L"MIT OR Apache-2.0"},
            {L"hmac", L"0.12.1", L"MIT OR Apache-2.0"},
            {L"pbkdf2", L"0.12.2", L"MIT OR Apache-2.0"},
            {L"reqwest", L"0.13.5", L"MIT OR Apache-2.0"},
            {L"log", L"0.4.35", L"MIT OR Apache-2.0"},
            {L"tracing", L"0.1.44", L"MIT"},
            {L"mio", L"1.2.5", L"MIT"},
            {L"form_urlencoded", L"1.2.3", L"MIT OR Apache-2.0"},
            {L"subtle", L"2.6.1", L"BSD-3-Clause"},
            {L"csv", L"1.4.0", L"Unlicense OR MIT"},
            {L"rawzip", L"0.5.3", L"MIT"},
            {L"rusqlite", L"0.41.1", L"MIT"},
            {L"libsqlite3-sys", L"0.39.1", L"MIT; bundled SQLite 3.54.1 is public domain"},
            {L"roxmltree", L"0.21.2", L"MIT OR Apache-2.0"},
            {L"unicode-casefold", L"0.2.0", L"MIT/Apache-2.0"},
            {L"serde", L"1.0.229", L"MIT OR Apache-2.0"},
            {L"serde_json", L"1.0.154", L"MIT OR Apache-2.0"},
            {L"sha2", L"0.10.9", L"MIT OR Apache-2.0"},
            {L"tar", L"0.4.46", L"MIT OR Apache-2.0"},
            {L"toml", L"1.2.3+spec-1.1.0", L"MIT OR Apache-2.0"},
            {L"zeroize", L"1.9.2", L"Apache-2.0 OR MIT"},
        };
        for (const auto& dependency : dependencies) {
            Expander component;
            component.HorizontalAlignment(HorizontalAlignment::Stretch);
            component.Header(box_value(hstring(std::wstring(dependency.name) + L" · " + dependency.version)));
            StackPanel info;
            info.Spacing(8);
            info.Children().Append(label(dependency.license, 14));
            HyperlinkButton package;
            package.Content(box_value(L"Package source and license information"));
            package.NavigateUri(Windows::Foundation::Uri(hstring(std::wstring(L"https://crates.io/crates/")
                + dependency.name + L"/" + dependency.version)));
            package.HorizontalAlignment(HorizontalAlignment::Left);
            info.Children().Append(package);
            component.Content(info);
            page.Children().Append(component);
        }
        HyperlinkButton sdk;
        sdk.Content(box_value(L"Windows App SDK 1.8 · Microsoft documentation"));
        sdk.NavigateUri(Windows::Foundation::Uri(L"https://learn.microsoft.com/windows/apps/windows-app-sdk/"));
        sdk.HorizontalAlignment(HorizontalAlignment::Left);
        page.Children().Append(sdk);
        ScrollViewer scroll;
        scroll.Content(page);
        scroll.HorizontalContentAlignment(HorizontalAlignment::Left);
        scroll.SizeChanged([page](auto const&, const SizeChangedEventArgs& size) {
            page.Width(static_cast<double>(size.NewSize().Width));
        });
        return scroll;
    }

    struct ActivityEntry {
        std::wstring text,target;
        IInspectable item() const {
            return single_threaded_vector<hstring>(std::vector<hstring>{hstring(text),hstring(target)});
        }
    };
    void view_activity_game(const std::wstring& target){
        if(closing_ || quit_requested_ || target.empty())return;
        if(!library_list_ || std::count_if(library_data_.begin(),library_data_.end(),
                [&](const auto& game){return game.id==target;})!=1){
            log_count_.Text(L"Game unavailable. Refresh Games to check this save location.");
            return;
        }
        navigate_device_page(L"games");
        library_search_.Text(L"");
        filter_library(target);
        if(const auto selected=library_list_.SelectedItem()){
            library_list_.ScrollIntoView(selected);
            library_list_.Focus(FocusState::Programmatic);
        }
    }

    Grid build_activity(bool high_contrast) {
        Grid page;
        page.Padding(Thickness{36, 28, 36, 28});
        page.RowSpacing(16);
        RowDefinition heading;
        heading.Height(GridLength{1, GridUnitType::Auto});
        page.RowDefinitions().Append(heading);
        RowDefinition body;
        body.Height(GridLength{1, GridUnitType::Star});
        page.RowDefinitions().Append(body);
        StackPanel header;
        header.Spacing(12);
        header.Children().Append(label(L"Activity", 30));
        Grid search;
        ColumnDefinition query,filter;
        query.Width(GridLength{1,GridUnitType::Star});
        filter.Width(GridLength{1,GridUnitType::Auto});
        search.ColumnDefinitions().Append(query);search.ColumnDefinitions().Append(filter);
        search.ColumnSpacing(12);
        log_search_=TextBox();log_search_.PlaceholderText(L"Search games, messages or codes");log_search_.MaxLength(160);
        Automation::AutomationProperties::SetName(log_search_,L"Search activity");
        log_filter_=ComboBox();log_filter_.MinWidth(154);
        Automation::AutomationProperties::SetName(log_filter_,L"Filter by severity");
        for(const auto item:{L"All events",L"Needs attention",L"Errors",L"Warnings",L"Information"})log_filter_.Items().Append(box_value(item));
        log_filter_.SelectedIndex(0);
        Grid::SetColumn(log_filter_,1);
        search.Children().Append(log_search_);search.Children().Append(log_filter_);
        header.Children().Append(search);
        CommandBar actions;
        actions.DefaultLabelPosition(CommandBarDefaultLabelPosition::Right);
        actions.HorizontalAlignment(HorizontalAlignment::Left);
        AppBarButton background_refresh;background_refresh.Label(L"Refresh");background_refresh.Icon(SymbolIcon(Symbol::Refresh));
        background_refresh.Click([this](auto const&,auto const&){refresh_background_activity();});
        actions.PrimaryCommands().Append(background_refresh);
        log_copy_=AppBarButton();log_copy_.Label(L"Copy results");log_copy_.Icon(SymbolIcon(Symbol::Copy));
        log_copy_.Click([this](auto const&,auto const&){
            try{
                std::wstring text;
                for(const auto& line:log_lines_)if(matches_log(line))text+=line.text+L"\r\n";
                if(text.empty())return;
                Windows::ApplicationModel::DataTransfer::DataPackage data;
                data.SetText(text);Windows::ApplicationModel::DataTransfer::Clipboard::SetContent(data);
                log_count_.Text(L"Copied matching events in chronological order.");
            }catch(...){log_count_.Text(L"Clipboard unavailable. Try copying again.");}
        });
        actions.PrimaryCommands().Append(log_copy_);
        AppBarButton reset;reset.Label(L"Reset filters");reset.Icon(SymbolIcon(Symbol::Filter));
        reset.Click([this](auto const&,auto const&){log_search_.Text(L"");log_filter_.SelectedIndex(0);});
        actions.PrimaryCommands().Append(reset);
        AppBarButton diagnostic_folder;diagnostic_folder.Label(L"Open diagnostic logs");diagnostic_folder.Click([](auto const&,auto const&){const auto& folder=saveborne::diagnostic_log.directory();if(!folder.empty())ShellExecuteW(nullptr,L"open",folder.c_str(),nullptr,nullptr,SW_SHOWNORMAL);});actions.SecondaryCommands().Append(diagnostic_folder);
        AppBarButton launch_diagnostics;launch_diagnostics.Label(L"Open launch diagnostics");launch_diagnostics.Click([this](auto const&,auto const&){try{if(profile_mode_ && !demo_mode){const auto folder=profile_directory()/L"Diagnostics"/L"Launcher";if(std::filesystem::is_directory(folder))ShellExecuteW(nullptr,L"open",folder.c_str(),nullptr,nullptr,SW_SHOWNORMAL);else show_error(L"No launch log yet",L"This build records diagnostics when a game is launched through Saveborne.");}}catch(...){show_error(L"Launch log unavailable",L"The diagnostic folder could not be opened.");}});actions.SecondaryCommands().Append(launch_diagnostics);
        AppBarButton notification_test;notification_test.Label(L"Test Windows notification");notification_test.Click([this](auto const&,auto const&){if(!notifications_.show(saveborne::NativeNotice::test))show_error(L"Windows notifications unavailable",L"Enable Saveborne notifications in Windows Settings. Notifications also require a normal, non-administrator launch.");});actions.SecondaryCommands().Append(notification_test);
        AppBarButton clear;clear.Label(L"Clear session log");
        clear.Click([this](auto const&,auto const&){log_lines_.clear();log_dirty_=true;refresh_log();});
        actions.SecondaryCommands().Append(clear);
        header.Children().Append(actions);
        log_count_=label(L"",13);header.Children().Append(log_count_);
        page.Children().Append(header);
        log_list_=ListView();
        log_list_.SelectionMode(ListViewSelectionMode::None);
        Automation::AutomationProperties::SetName(log_list_,L"Session activity, newest first");
        log_list_.ItemTemplate(Markup::XamlReader::Load(LR"(<DataTemplate xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation">
          <Grid Margin="6,8" ColumnSpacing="16">
            <Grid.ColumnDefinitions><ColumnDefinition Width="112"/><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
            <StackPanel Spacing="2">
              <TextBlock FontSize="13" FontWeight="SemiBold"/>
              <TextBlock FontSize="12" FontFamily="Consolas" Opacity="0.8"/>
            </StackPanel>
            <TextBlock Grid.Column="1" VerticalAlignment="Center" FontSize="14" TextWrapping="Wrap" IsTextSelectionEnabled="True"/>
            <ContentControl Grid.Column="2" VerticalAlignment="Center" IsTabStop="False"/>
          </Grid></DataTemplate>)").as<DataTemplate>());
        log_list_.ContainerContentChanging([high_contrast,weak=get_weak()](ListViewBase const&,ContainerContentChangingEventArgs const& args){
            if(args.InRecycleQueue())return;
            const auto root=args.ItemContainer().ContentTemplateRoot().try_as<Grid>();
            if(!root)return;
            const auto entry=args.Item().as<Windows::Foundation::Collections::IVector<hstring>>();
            const auto line=entry.GetAt(0);
            const std::wstring target(entry.GetAt(1));
            const auto action=root.Children().GetAt(2).as<ContentControl>();
            action.Content(nullptr);
            if(!target.empty()){
                Button view;view.Content(box_value(L"View game"));
                view.Click([weak,target](auto const&,auto const&){
                    if(auto app=weak.get())app->view_activity_game(target);
                });
                action.Content(view);
            }
            const auto row=saveborne::activity_line(line);
            const auto meta=root.Children().GetAt(0).as<StackPanel>();
            const auto level=meta.Children().GetAt(0).as<TextBlock>();
            level.Text(hstring(row.level));
            if(!high_contrast)level.Foreground(row.severity==2?surface(255,111,111):row.severity==1?surface(255,185,76):surface(120,205,250));
            meta.Children().GetAt(1).as<TextBlock>().Text(hstring(row.time));
            root.Children().GetAt(1).as<TextBlock>().Text(hstring(row.message));
            Automation::AutomationProperties::SetName(args.ItemContainer(),line);
            args.Handled(true);
        });
        Border panel;panel.CornerRadius(CornerRadius{8,8,8,8});panel.Padding(Thickness{4,4,4,4});
        if(!high_contrast)panel.Background(surface(39,40,43));
        panel.Child(log_list_);Grid::SetRow(panel,1);page.Children().Append(panel);
        log_filter_.SelectionChanged([this](auto const&,auto const&){log_dirty_=true;refresh_log();});
        log_search_.TextChanged([this](auto const&,auto const&){log_dirty_=true;refresh_log();});
        record_event(L"Saveborne preview started. Recovery checks are read-only.");
        return page;
    }

    Media::SolidColorBrush game_status_brush(unsigned severity){return severity==2?surface(255,111,111):severity==1?surface(255,185,76):surface(225,225,225);}
    saveborne::LaunchDashboardStatus visible_game_status(LibraryGame const& game){
        return saveborne::visible_sync_status(game.status,game.severity,!game.transfer && queued_game_ids_.contains(game.id));
    }
    void paint_game_subtitle(TextBlock text,LibraryGame const& game){
        paint_game_status(text,game,true);
    }
    void paint_game_status(TextBlock text,LibraryGame const& game,bool include_emulator){
        text.Inlines().Clear();if(!high_contrast_)text.Foreground(game_status_brush(0));else text.ClearValue(TextBlock::ForegroundProperty());
        if(include_emulator){Documents::Run emulator;emulator.Text(game.runtime_label()+L" · ");text.Inlines().Append(emulator);}
        auto [value,severity]=visible_game_status(game);
        if(value.starts_with(L"Enabled · ")){Documents::Run enabled;enabled.Text(L"Enabled · ");text.Inlines().Append(enabled);value=value.substr(10);}
        Documents::Run status;status.Text(value);if(!high_contrast_)status.Foreground(game_status_brush(severity));text.Inlines().Append(status);
    }
    void paint_game_meter(ProgressBar bar,LibraryGame const& game){
        if(!bar)return;bar.IsIndeterminate(game.transfer && game.transfer->indeterminate);bar.Value(game.transfer?game.transfer->percent:0);
        bar.Visibility(game.transfer?Visibility::Visible:Visibility::Collapsed);Automation::AutomationProperties::SetName(bar,game.name+L" · "+game.status);
    }
    void repaint_game_statuses(){
        update_tray_activity();
        paint_retry_button();
        if(!library_list_)return;
        if(const auto panel=library_list_.ItemsPanelRoot())for(const auto& child:panel.Children()){
            const auto container=child.try_as<ListViewItem>();if(!container)continue;
            const auto visible=library_list_.IndexFromContainer(container);if(visible<0 || static_cast<unsigned>(visible)>=library_list_.Items().Size())continue;
            const auto index=unbox_value<std::uint32_t>(library_list_.Items().GetAt(visible));if(index>=library_data_.size())continue;
            const auto content=container.ContentTemplateRoot().try_as<StackPanel>();if(!content || content.Children().Size()<2)continue;
            const auto& game=library_data_[index];paint_game_subtitle(content.Children().GetAt(1).as<TextBlock>(),game);Automation::AutomationProperties::SetName(container,game.name+L", "+game.runtime_label()+L", "+visible_game_status(game).text);
            if(content.Children().Size()>2)paint_game_meter(content.Children().GetAt(2).as<ProgressBar>(),game);
        }
        if(const auto selected=library_list_.SelectedItem()){const auto index=unbox_value<std::uint32_t>(selected);if(index<library_data_.size()){paint_game_status(library_status_,library_data_[index],false);paint_game_meter(library_transfer_,library_data_[index]);}}
    }
    Windows::Foundation::IAsyncOperation<bool> wait_for_profile_work(std::wstring text){
        const auto lifetime=get_strong();const apartment_context ui;
        const bool waiting=profile_job_busy_ || cloud_busy_;if(waiting)targets_note_.Text(text);
        while(!closing_ && !quit_requested_ && (profile_job_busy_ || cloud_busy_)){
            co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        }
        if(!closing_ && waiting && targets_note_.Text()==text)targets_note_.Text(L"");
        co_return !closing_ && !quit_requested_;
    }
    void finish_profile_job()noexcept{
        profile_job_busy_=false;
        if(closing_)return;
        try{if(device_pairing_connect_)update_device_pairing_controls();}catch(...){}
        if(activity_completion_queued_ || (!activity_refresh_pending_ && !live_transfer_pending_))return;
        try{const auto weak=get_weak();activity_completion_queued_=true;if(!window_.DispatcherQueue().TryEnqueue([weak]{if(const auto app=weak.get()){app->activity_completion_queued_=false;if(app->activity_refresh_pending_)app->refresh_background_activity();if(app->live_transfer_pending_)app->refresh_live_transfer();}}))activity_completion_queued_=false;}catch(...){activity_completion_queued_=false;}
    }
    struct LiveOwnerWatch{
        std::shared_ptr<void> owner;std::function<void()> changed;HANDLE wait=nullptr;
        LiveOwnerWatch(std::shared_ptr<void> process,std::function<void()> callback):owner(std::move(process)),changed(std::move(callback)){RegisterWaitForSingleObject(&wait,owner.get(),[](void* context,BOOLEAN){try{auto& self=*static_cast<LiveOwnerWatch*>(context);self.changed();}catch(...){}},this,INFINITE,WT_EXECUTEONLYONCE);}
        ~LiveOwnerWatch(){if(wait)UnregisterWaitEx(wait,INVALID_HANDLE_VALUE);}
    };
    fire_and_forget refresh_live_transfer(){
        const auto lifetime=get_strong();if(closing_ || !profile_mode_ || demo_mode)co_return;if(profile_job_busy_){live_transfer_pending_=true;co_return;}live_transfer_pending_=false;
        const auto generation=++live_transfer_generation_,activity=activity_generation_;
        try{const auto profile=profile_directory();const apartment_context ui;co_await resume_background();auto transfer=saveborne::read_live_transfer(profile);co_await ui;
            if(generation!=live_transfer_generation_ || activity!=activity_generation_)co_return;if(profile_job_busy_){live_transfer_pending_=true;co_return;}
            if(!transfer){if(!live_transfer_targets_.empty()){clear_live_transfer_meters();repaint_game_statuses();refresh_background_activity();}co_return;}
            const auto found=live_transfer_bindings_.find(transfer->binding);if(found==live_transfer_bindings_.end()){if(!live_transfer_targets_.empty()){clear_live_transfer_meters();repaint_game_statuses();}if(live_transfer_unknown_binding_!=transfer->binding){live_transfer_unknown_binding_=transfer->binding;refresh_background_activity();}co_return;}live_transfer_unknown_binding_.clear();
            const auto owner=std::make_pair(transfer->pid,transfer->born);if(owner!=live_transfer_owner_ || !live_owner_watch_ || !live_owner_watch_->wait){live_transfer_owner_=owner;const auto weak=get_weak();const auto queue=window_.DispatcherQueue();live_owner_watch_=std::make_unique<LiveOwnerWatch>(transfer->owner,[weak,queue,owner]{queue.TryEnqueue([weak,owner]{if(const auto app=weak.get()){if(app->live_transfer_owner_==owner){app->live_owner_watch_.reset();app->live_transfer_owner_={};}app->refresh_live_transfer();}});});}
            const auto previous=live_transfer_targets_;clear_live_transfer_meters();for(const auto& id:found->second){auto game=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& value){return value.id==id;});if(game==library_data_.end())continue;game->status=saveborne::transfer_progress_text(transfer->stage,transfer->complete,transfer->total);game->severity=0;game->transfer=saveborne::transfer_meter(transfer->stage,transfer->complete,transfer->total);live_transfer_targets_.insert(id);}repaint_game_statuses();
            if(!previous.empty() && previous!=live_transfer_targets_)refresh_background_activity();
        }catch(...){if(!live_transfer_targets_.empty()){clear_live_transfer_meters();repaint_game_statuses();refresh_background_activity();}}
    }
    void clear_live_transfer_meters(){for(auto& game:library_data_)if(live_transfer_targets_.contains(game.id) && game.transfer){game.transfer.reset();game.status=L"Checking transfer result…";game.severity=0;}live_transfer_targets_.clear();}
    void refresh_first_save_library(){
        if(closing_ || isolated_fixture || demo_mode || !profile_mode_ || profile_job_busy_ || target_busy_ || !first_save_refresh_pending_)return;
        first_save_refresh_pending_=false;start_target_import({},TargetReadMode::Windows);
    }
    void focus_pending_review(Windows::Data::Json::JsonObject const& overview){
        if(!pending_review || closing_ || quit_requested_)return;
        if(GetTickCount64()-review_requested_at>60000){pending_review.reset();return;}
        if(!library_list_ || library_data_.empty() || target_busy_ || workspace_state_!=WorkspaceState::Ready)return;
        const auto requested=saveborne::review_binding(*pending_review);
        pending_review.reset();
        for(const auto& item:overview.GetNamedArray(L"launch_status")){
            const auto row=item.GetObject();
            const auto ids=row.GetNamedArray(L"target_ids");
            if(!saveborne::matches_game_review(requested,to_string(row.GetNamedString(L"binding_id")),
                static_cast<unsigned>(row.GetNamedNumber(L"stage")),static_cast<unsigned>(row.GetNamedNumber(L"code")),
                row.GetNamedBoolean(L"acknowledged",false),ids.Size()))continue;
            if(saveborne::offers_drive_sign_in(static_cast<unsigned>(row.GetNamedNumber(L"code")))){
                cloud_sign_in_requested_=std::wstring(row.GetNamedString(L"route_id",L""));
                if(const auto current=navigation_.SelectedItem().try_as<NavigationViewItem>();current && unbox_value_or<hstring>(current.Tag(),L"")==L"cloud")open_cloud_page();
                else navigate_device_page(L"cloud");
                return;
            }
            const std::wstring id(ids.GetStringAt(0));
            const auto match=[&](const auto& game){return game.id==id;};
            if(std::count_if(library_data_.begin(),library_data_.end(),match)!=1)break;
            navigate_device_page(L"games");
            library_search_.Text(L"");filter_library(id);
            if(const auto selected=library_list_.SelectedItem()){
                library_list_.ScrollIntoView(selected);
                if(saveborne::offers_launch_setup(static_cast<unsigned>(row.GetNamedNumber(L"code")))){
                    if(library_setup_.Visibility()==Visibility::Visible){
                        library_setup_.Focus(FocusState::Programmatic);
                        targets_note_.Text(L"Choose Launch setup to check the program, game arguments and starting folder. Then retry from Steam.");
                    }else targets_note_.Text(L"Check this game's current settings in the game menu before retrying.");
                }else{
                    library_versions_.Focus(FocusState::Programmatic);
                    const auto game=std::find_if(library_data_.begin(),library_data_.end(),match);
                    if(game==library_data_.end())return;
                    targets_note_.Text(L"Checking cloud versions for this game. No saves have been replaced.");
                    download_game_cloud_backup(*game,saveborne::SteamReview{requested,std::wstring(row.GetNamedString(L"route_id",L"")),
                        row.GetNamedNumber(L"sequence"),static_cast<unsigned>(row.GetNamedNumber(L"code"))});
                }
            }
            return;
        }
        record_event(L"The requested game review is no longer available. Refresh Games to check the latest status.");
    }
    fire_and_forget refresh_background_activity(){
        const auto lifetime=get_strong();if(closing_ || !profile_mode_ || demo_mode)co_return;if(profile_job_busy_){activity_refresh_pending_=true;co_return;}activity_refresh_pending_=false;
        const auto generation=++activity_generation_;
        try{const auto profile=profile_directory();const apartment_context ui;co_await resume_background();auto result=saveborne::profile_cloud_overview(profile);for(unsigned attempt=0;result.code==6 && attempt<7;++attempt){Sleep(20);result=saveborne::profile_cloud_overview(profile);}co_await ui;if(generation!=activity_generation_)co_return;if(profile_job_busy_){activity_refresh_pending_=true;co_return;}if(result.code){record_event(L"Background session state could not be read. Existing records were kept.");co_return;}
            const auto overview=Windows::Data::Json::JsonObject::Parse(result.json);
            if(overview.GetNamedNumber(L"profile_sequence")<static_cast<double>(last_restore_sequence_))co_return;
            last_restore_sequence_=0;
            update_library_vault(overview);
            const bool host_idle=overview.GetNamedString(L"launch_host",L"unavailable")==L"idle";
            live_transfer_bindings_.clear();
            for(const auto& item:overview.GetNamedArray(L"launch_status")){
                const auto row=item.GetObject();const auto stage=static_cast<std::uint32_t>(row.GetNamedNumber(L"stage")),code=static_cast<std::uint32_t>(row.GetNamedNumber(L"code"));const auto sequence=static_cast<std::uint64_t>(row.GetNamedNumber(L"sequence"));
                const auto binding=to_string(row.GetNamedString(L"binding_id",L""));if(!binding.empty())for(const auto& target:row.GetNamedArray(L"target_ids"))live_transfer_bindings_[binding].emplace_back(target.GetString());
                for(const auto& target:row.GetNamedArray(L"target_ids")){
                    const std::wstring id(target.GetString());if(sequence<launch_status_seen_[id] || !accept_recorded_launch_status(id,sequence))continue;
                    auto match=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& game){return game.id==id;});
                    // Discovery can finish after the startup status read. Defer
                    // logging until it supplies the game's actual display name.
                    if(match==library_data_.end())continue;
                    auto& game=*match;
                    if(saveborne::first_save_discovery_due(game.has_save,stage,sequence,first_save_refresh_seen_[id])){first_save_refresh_seen_[id]=sequence;first_save_refresh_pending_=true;}
                    if(saveborne::obsolete_first_save_notice(game.has_save,stage,code))continue;
                    restored_games_.erase(id);
                    game.steam_recovery_route.clear();
                    if(!game.has_save && stage==6 && code==128 && !row.GetNamedBoolean(L"acknowledged",false))
                        game.steam_recovery_route=row.GetNamedString(L"route_id",L"");
                    const bool acknowledged=row.GetNamedBoolean(L"acknowledged",false);const auto display=saveborne::launch_dashboard_status(stage,code,host_idle,acknowledged);game.status=display.text;game.severity=display.severity;if(host_idle || (stage!=1 && stage!=4))game.transfer.reset();
                    game.launch_setup_needed=stage==6 && !acknowledged && saveborne::offers_launch_setup(code);
                    if(host_idle && !acknowledged && !code && stage>=1 && stage<=4)for(const auto& session_item:overview.GetNamedArray(L"game_sessions")){
                        const auto session=session_item.GetObject();const auto ids=session.GetNamedArray(L"target_ids");
                        if(ids.Size() && ids.GetStringAt(0)==id && session.GetNamedString(L"phase")==L"waiting_for_stable_saves"){
                            game.status=L"Backup interrupted · review Launch setup";game.severity=1;break;
                        }
                    }
                    if(host_idle && sequence>tray_launch_sequence_){
                        tray_launch_sequence_=sequence;
                        tray_last_=L"Last session: "+game.status+L" - "+game.name;
                    }
                    if(launch_status_seen_[id]<sequence){
                        launch_status_seen_[id]=sequence;
                        const std::wstring severity=game.severity==2?L"ERROR":game.severity==1?L"WARNING":L"INFO";
                        const auto explanation=code && code!=11 && code!=6?saveborne::launch_status_text(stage,code):std::wstring{};
                        record_event(L"["+severity+(code?L" "+std::to_wstring(code):L"")+L"] "+game.name.substr(0,96)+L" · "+game.status+(!explanation.empty() && explanation!=game.status?L" · "+explanation:L""),id);
                    }
                }
            }
            // The helper posts activity after releasing its lease. Do not read
            // preferences on individual progress events or while it is writing.
            if(host_idle && !quit_requested_ && !background_preferences_pending_)
                refresh_background_settings(false,true);
            repaint_game_statuses();
            if(const auto selected=library_list_.SelectedItem()){
                const auto index=unbox_value<std::uint32_t>(selected);
                if(index<library_data_.size())paint_library_backups(library_data_[index]);
            }
            focus_pending_review(overview);
            refresh_first_save_library();
            refresh_live_transfer();
            if(!log_visible_)co_return;
            // Keep each retained game's phase visible even when another game's
            // launch-status row exists. Suppress repeated refresh/IPC messages.
            std::set<std::pair<std::wstring,std::wstring>> seen;
            for(const auto& item:overview.GetNamedArray(L"game_sessions")){
                const auto row=item.GetObject();const std::wstring phase(row.GetNamedString(L"phase"));
                if(phase==L"completed")continue;
                const auto ids=row.GetNamedArray(L"target_ids");if(!ids.Size())continue;
                const std::wstring id(ids.GetStringAt(0));
                const auto game=std::find_if(library_data_.begin(),library_data_.end(),[&](const auto& value){return value.id==id;});
                if(game==library_data_.end())continue;
                const auto state=std::make_pair(id,phase+(host_idle?L":idle":L":observed"));
                if(!seen.insert(state).second || activity_sessions_seen_.contains(state))continue;
                if(host_idle && phase==L"review_required"){
                    record_event(L"[INFO] "+game->name.substr(0,96)+L" · Earlier session retained for review. See Backup history for saved copies.",id);
                }else if(host_idle && (phase==L"syncing" || phase==L"pending_sync")){
                    record_event(L"[WARNING] "+game->name.substr(0,96)+L" · Unfinished upload on record. Choose Retry queued upload in Games.",id);
                }else{
                    record_event((host_idle?std::wstring(L"[WARNING] "):std::wstring(L"[INFO] "))+game->name.substr(0,96)+L" · Recorded session: "+phase+(host_idle?L". Open Launch setup to review or retry.":L"."),id);
                }
            }
            activity_sessions_seen_=std::move(seen);
        }catch(...){record_event(L"Background activity could not be read.");}
    }
    void record_event(std::wstring_view event,std::wstring_view target={}) {
        if(closing_)return;
        SYSTEMTIME now{};
        GetLocalTime(&now);
        wchar_t timestamp[24]{};
        swprintf_s(timestamp, L"%02u:%02u:%02u.%03u  ", now.wHour, now.wMinute,
            now.wSecond, now.wMilliseconds);
        const bool append=log_visible_ && !log_dirty_ && log_list_ && !closing_;
        if (log_lines_.size() == 256) {
            if(append && matches_log(log_lines_.front()) && log_list_.Items().Size())log_list_.Items().RemoveAtEnd();
            log_lines_.pop_front();
        }
        log_lines_.push_back({std::wstring(timestamp) + std::wstring(event.substr(0, 1024)),std::wstring(target)});
        if(append){
            if(matches_log(log_lines_.back()))log_list_.Items().InsertAt(0,log_lines_.back().item());
            update_log_count();
        }else{
            log_dirty_=true;
            if(log_visible_)refresh_log();
        }
    }

    bool matches_log(const ActivityEntry& line) const {
        return saveborne::activity_matches(line.text,log_filter_.SelectedIndex(),log_search_.Text());
    }
    void refresh_log() {
        if (closing_ || !log_dirty_ || !log_list_) return;
        const auto items=log_list_.Items();
        items.Clear();
        for(auto it=log_lines_.rbegin();it!=log_lines_.rend();++it)
            if(matches_log(*it))items.Append(it->item());
        log_dirty_=false;
        update_log_count();
    }
    void update_log_count(){
        const auto items=log_list_.Items();
        log_copy_.IsEnabled(items.Size()!=0);
        const auto summary=items.Size()?std::to_wstring(items.Size())+L" of "+std::to_wstring(log_lines_.size())+L" events · Newest first":
            log_lines_.empty()?std::wstring(L"No events this session"):std::wstring(L"No matches · Try resetting filters");
        log_count_.Text(summary+L"  ·  Preview "+std::wstring(to_hstring(saveborne::preview_build)));
    }

    fire_and_forget choose_backup(IInspectable const&, RoutedEventArgs const&) {
        const auto lifetime = get_strong();
        enable_file_commands(false);
        try {
            using Microsoft::Windows::Storage::Pickers::FileOpenPicker;
            const auto owner = window_.AppWindow().Id();
            FileOpenPicker snapshot_picker(owner);
            snapshot_picker.CommitButtonText(L"Use backup");
            snapshot_picker.FileTypeFilter().Append(L".enc");
            const auto snapshot = co_await snapshot_picker.PickSingleFileAsync();
            if (!snapshot) {
                enable_file_commands(true);
                co_return;
            }
            FileOpenPicker checksum_picker(owner);
            checksum_picker.CommitButtonText(L"Use checksum");
            checksum_picker.FileTypeFilter().Append(L".sha256");
            const auto checksum = co_await checksum_picker.PickSingleFileAsync();
            if (!checksum) {
                enable_file_commands(true);
                co_return;
            }
            std::wstring snapshot_path(snapshot.Path());
            std::wstring checksum_path(checksum.Path());
            snapshot_path_.swap(snapshot_path);
            checksum_path_.swap(checksum_path);
            start_check(snapshot_path_, checksum_path_);
        } catch (const std::exception&) {
            end_check(L"Couldn't start the backup check. Try again.", {});
        } catch (const hresult_error&) {
            end_check(L"Couldn't open the selected files.", {});
        }
    }

    fire_and_forget choose_config() {
        const auto lifetime = get_strong();
        enable_file_commands(false);
        try {
            using Microsoft::Windows::Storage::Pickers::FileOpenPicker;
            FileOpenPicker picker(window_.AppWindow().Id());
            picker.CommitButtonText(L"Use legacy settings");
            picker.FileTypeFilter().Append(L".json");
            if (const auto config = co_await picker.PickSingleFileAsync()) {
                config_path_ = config.Path();
                start_target_import();
                config_note_.Visibility(Visibility::Visible);
                end_preview({});
                status_.Text(L"Ready to compare destinations.");
            }
        } catch (const hresult_error&) {
            status_.Text(L"Couldn't open the legacy settings picker.");
        } catch (const std::exception&) {
            status_.Text(L"Couldn't use the selected legacy settings.");
        }
        enable_file_commands(true);
    }

    void enable_file_commands(bool enabled) {
        check_.IsEnabled(enabled);
        recheck_.IsEnabled(enabled && !snapshot_path_.empty());
        config_picker_.IsEnabled(enabled && !target_busy_);
        clear_config_.IsEnabled(enabled && !config_path_.empty());
    }

    void start_check(std::wstring encrypted, std::wstring checksum) {
        const auto key = std::make_shared<RecoveryKey>();
        const auto verification = verification_.SelectedIndex();
        {
            const auto password = key_.Password();
            key->supplied = !password.empty();
            key->too_long = password.size() > key->bytes.size();
            if (!key->too_long) {
                for (const auto character : password) {
                    if (character <= 0x7f) key->bytes[key->length++] = static_cast<std::uint8_t>(character);
                }
            }
        }
        if (verification > 0 && !key->supplied) {
            end_check(L"Enter the original recovery key to verify the embedded archives.", {});
            return;
        }
        key_.Password(L"");
        key_.IsEnabled(false);
        enable_file_commands(false);
        end_preview({});
        status_.Text(verification == 2 ? L"Inspecting save archive contents…"
            : verification == 1 ? L"Verifying embedded save archives…"
            : key->supplied ? L"Authenticating the snapshot…" : L"Checking checksum and structure…");
        record_event(verification == 2 ? L"Recovery file-layout verification started."
            : verification == 1 ? L"Recovery archive-digest verification started."
            : L"Recovery snapshot verification started.");
        auto queue = window_.DispatcherQueue();
        std::thread([weak = get_weak(), queue, key, config = config_path_, verification,
                     encrypted = std::move(encrypted), checksum = std::move(checksum)] {
            const auto started = std::chrono::steady_clock::now();
            std::uint32_t result_code = 6;
            std::wstring message;
            std::wstring preview;
            try {
                if (key->supplied) {
                    std::vector<wchar_t> text(16384);
                    const auto code = key->length == 0 || key->too_long ? 7u : saveborne_preview_snapshot(
                        encrypted.data(), encrypted.size(), checksum.data(), checksum.size(),
                        key->bytes.data(), key->length, config.data(), config.size(),
                        static_cast<std::uint32_t>(verification), text.data(), text.size());
                    result_code = code;
                    message = code == 0
                        ? (verification == 2 ? L"Archive checksums and Windows file layouts verified."
                           : verification == 1 ? L"Recovery key and embedded archive checksums verified."
                                           : L"Recovery key verified.")
                        : failure_message(code);
                    if (code == 0) preview = text.data();
                } else {
                    SaveborneSnapshotInfo info{};
                    const auto code = saveborne_inspect_snapshot(encrypted.data(), encrypted.size(),
                                                             checksum.data(), checksum.size(), &info);
                    result_code = code;
                    if (code != 0) {
                        message = failure_message(code);
                    } else if (!config.empty()) {
                        message = L"Checksum verified. Enter the original key to compare legacy destinations.";
                    } else {
                        message = L"Checksum and encrypted file structure verified. Frames: " + std::to_wstring(info.frame_count);
                    }
                }
            } catch (const std::exception&) {
                result_code = 6;
                message = L"The backup check could not be completed.";
            }
            const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - started).count();
            try {
                queue.TryEnqueue([weak, result_code, elapsed,
                                  message = std::move(message), preview = std::move(preview)] {
                    if (const auto app = weak.get()) {
                        app->record_event(L"Recovery result " + std::to_wstring(result_code)
                            + L" · " + std::to_wstring(elapsed) + L" ms");
                        app->end_check(message, preview, result_code!=0);
                    }
                });
            } catch (const hresult_error&) {
                // The window can close while the read-only verification is running.
            }
        }).detach();
    }

    void end_check(const std::wstring& message, const std::wstring& preview, bool failed=true) {
        if(failed) show_error(L"Backup verification failed",message);
        record_event(message);
        status_.Text(message);
        end_preview(preview);
        key_.IsEnabled(true);
        enable_file_commands(true);
    }

    void end_preview(std::wstring_view preview) {
        rows_.clear();
        constexpr std::wstring_view separator = L"\r\n\r\n";
        const auto boundary = preview.find(separator);
        if (boundary == std::wstring_view::npos) {
            details_.Text(L"Enter the original key when opening a snapshot to see its games.");
        } else {
            details_.Text(hstring(preview.substr(0, boundary)));
            auto lines = preview.substr(boundary + separator.size());
            while (!lines.empty()) {
                const auto newline = lines.find(L"\r\n");
                const auto row = lines.substr(0, newline);
                if (!row.empty()) rows_.emplace_back(row);
                if (newline == std::wstring_view::npos) break;
                lines.remove_prefix(newline + 2);
            }
        }
        search_.Visibility(rows_.empty() ? Visibility::Collapsed : Visibility::Visible);
        games_.Visibility(search_.Visibility());
        search_.Text(L"");
        filter_rows();
    }

    void filter_rows() {
        const auto search = search_.Text();
        games_.Items().Clear();
        for (const auto& row : rows_) {
            if (search.empty() || FindNLSStringEx(LOCALE_NAME_USER_DEFAULT,
                    FIND_FROMSTART | NORM_IGNORECASE, row.data(), static_cast<int>(row.size()),
                    search.data(), static_cast<int>(search.size()), nullptr, nullptr, nullptr, 0) >= 0) {
                games_.Items().Append(box_value(hstring(row)));
            }
        }
    }

    ListView library_list_{nullptr};
    Image library_artwork_{nullptr};SymbolIcon artwork_placeholder_{nullptr};std::uint64_t artwork_generation_=0;
    std::wstring displayed_artwork_game_;
    std::set<std::wstring> artwork_attempted_;std::map<std::wstring,std::wstring> unavailable_artwork_attempted_;bool artwork_fetch_busy_=false;
    double art_view_w_=1,art_view_h_=1,art_crop_x_=0.5,art_crop_y_=0.5;
    TextBox library_search_{nullptr};
    TextBlock library_summary_{nullptr}, library_title_{nullptr}, library_status_{nullptr}, library_detail_{nullptr};
    bool has_login_holds_=false;
    std::set<std::wstring> queued_game_ids_,retry_requests_;
    Button library_retry_{nullptr};
    Button library_setup_{nullptr},library_actions_{nullptr},library_versions_{nullptr},library_history_{nullptr},library_folder_{nullptr};
    std::vector<LibraryGame> library_data_;
    TextBlock targets_note_{nullptr};
    std::uint64_t target_generation_{};
    std::wstring title_database_;
    std::map<std::wstring, std::vector<std::wstring>> selected_roots_;
    CommandBar target_commands_{nullptr};
    bool target_busy_{};
    bool profile_job_busy_{};
    bool artwork_edit_busy_{},history_read_busy_{},catalog_refresh_busy_{};
    Button catalog_refresh_button_{nullptr};
    TextBlock catalog_refresh_status_{nullptr};
    std::vector<std::wstring> queued_backups_;
    bool quit_requested_=false,session_ending_=false;
    std::unique_ptr<saveborne::TrayIcon> tray_;
    std::wstring tray_batch_,tray_queue_,tray_last_;
    std::uint64_t tray_launch_sequence_=0;
    std::atomic_bool presentation_edit_busy_{};
    std::atomic_bool play_request_pending_{};
    bool local_play_confirmation_open_{};
    std::shared_ptr<void> local_play_deferred_cloud_;
    std::atomic_bool warning_review_pending_{};
    std::atomic_bool background_preferences_pending_{};
    std::atomic_bool closing_{};
    bool setup_suggested_{};
    WorkspaceState workspace_state_=WorkspaceState::Checking;
    TextBlock workspace_heading_{nullptr},workspace_detail_{nullptr};
    Button setup_button_{nullptr},import_button_{nullptr};
    AppBarButton backup_command_{nullptr},history_command_{nullptr},settings_command_{nullptr};
    std::shared_ptr<saveborne::GoogleApplicationRegistration> cloud_registration_;
    std::shared_ptr<void> cloud_cancel_;
    std::shared_ptr<void> device_enrollment_cancel_;
    std::shared_ptr<DeviceEnrollmentView> device_enrollment_view_;
    std::uint64_t device_pairing_generation_=0;
    Border device_pairing_code_box_{nullptr};
    StackPanel device_pairing_host_{nullptr},device_pairing_join_{nullptr};
    TextBlock device_pairing_setup_{nullptr},device_pairing_code_{nullptr},device_pairing_status_{nullptr};
    CheckBox device_pairing_artwork_{nullptr};
    TextBox device_pairing_input_{nullptr};
    Button device_pairing_start_{nullptr},device_pairing_connect_{nullptr},device_pairing_cancel_{nullptr},device_pairing_switch_{nullptr};
    ProgressRing device_pairing_progress_{nullptr};
    TextBlock cloud_status_{nullptr},cloud_registration_note_{nullptr},cloud_key_note_{nullptr},cloud_route_note_{nullptr},cloud_badge_{nullptr},cloud_provider_note_{nullptr};
    TextBlock cloud_usage_{nullptr},cloud_inventory_{nullptr},cloud_last_check_{nullptr},cloud_budget_note_{nullptr};
    Button cloud_budget_change_{nullptr};
    TextBlock cloud_quota_note_{nullptr},cloud_quota_detail_{nullptr};ProgressBar cloud_quota_bar_{nullptr};
    TextBlock cloud_budget_used_{nullptr};ProgressBar cloud_budget_bar_{nullptr};
    std::wstring cloud_budget_usage_route_;std::optional<std::uint64_t> cloud_budget_used_bytes_;
    Expander cloud_advanced_{nullptr};
    Button cloud_refresh_{nullptr},cloud_sign_in_{nullptr},cloud_reconnect_{nullptr},cloud_list_{nullptr},cloud_more_{nullptr},cloud_create_{nullptr},cloud_select_{nullptr},cloud_resume_{nullptr},cloud_history_{nullptr},cloud_cancel_button_{nullptr};
    ComboBox cloud_accounts_{nullptr},cloud_vaults_{nullptr},cloud_routes_{nullptr};
    ProgressBar cloud_progress_{nullptr};
    Windows::Data::Json::JsonArray cloud_account_rows_{nullptr},cloud_vault_rows_{nullptr},cloud_route_rows_{nullptr};
    std::wstring cloud_client_id_,cloud_verified_route_;
    std::optional<std::wstring> cloud_sign_in_requested_;
    bool cloud_storage_checked_=false;
    bool cloud_busy_=false,cloud_loading_=false,cloud_profile_open_=false,cloud_key_ready_=false,cloud_key_valid_=false;
    bool cloud_last_action_ok_=false;
    bool smart_sync_running_=false,smart_sync_stop_requested_=false;
    std::wstring smart_sync_game_state_,smart_sync_login_route_;
    Button smart_sync_login_{nullptr};
    AppBarButton library_smart_sync_{nullptr},smart_sync_stop_{nullptr};
    Button cloud_smart_sync_{nullptr},cloud_smart_sync_stop_{nullptr};
    TextBlock library_smart_sync_status_{nullptr},cloud_smart_sync_status_{nullptr};
    ProgressBar library_smart_sync_progress_{nullptr},cloud_smart_sync_progress_{nullptr};
    bool cloud_vault_picker_open_=false;
    Button cloud_backup_action_{nullptr};
    int cloud_next_offset_=-1;
    std::uint64_t cloud_generation_=0;
    std::deque<std::pair<std::wstring,std::wstring>> error_messages_;
    bool error_dialog_visible_{};
    TextBox peer_host_{nullptr},peer_port_{nullptr};
    PasswordBox peer_code_{nullptr};
    CheckBox peer_legacy_{nullptr};
    TextBlock peer_status_{nullptr};
    TextBlock peer_name_{nullptr},peer_connection_{nullptr};
    StackPanel device_cloud_devices_{nullptr};
    TextBlock device_cloud_status_{nullptr},device_pairing_last_{nullptr};
    Button device_cloud_refresh_{nullptr};
    bool device_cloud_loading_=false;
    bool peer_saved_=false,peer_dialog_open_=false;
    Button peer_pair_{nullptr},peer_check_{nullptr},peer_compare_{nullptr};
    ListView peer_results_{nullptr};
    bool profile_mode_=initial_config.empty();
    bool rewind_review_busy_{};
    TextBlock location_note_{nullptr};
    std::map<std::wstring, std::vector<std::wstring>> discovered_executables_;
    std::map<std::wstring, std::vector<std::wstring>> discovered_save_roots_;
    std::shared_ptr<std::atomic_bool> inventory_cancel_;
    std::uint64_t inventory_generation_{};
    bool inventory_running_{};
    bool automatic_discovery_requested_{};
    bool inventory_refresh_pending_{};
    std::deque<ActivityEntry> log_lines_;
    ListView log_list_{nullptr};
    TextBox log_search_{nullptr};
    ComboBox log_filter_{nullptr};
    AppBarButton log_copy_{nullptr};
    TextBlock log_count_{nullptr};
    bool log_visible_{};
    bool log_dirty_{};
    Window window_{nullptr};
    ProgressBar library_transfer_{nullptr};
    saveborne::NativeNotifications notifications_;
    std::map<std::wstring,std::uint64_t> launch_status_seen_;
    std::map<std::wstring,std::uint64_t> first_save_refresh_seen_;
    bool first_save_refresh_pending_=false;
    std::set<std::wstring> restored_games_;
    std::uint64_t last_restore_sequence_=0;
    std::map<std::wstring,std::uint64_t> game_cloud_status_sequence_;
    std::uint64_t cloud_profile_sequence_=0,library_vault_sequence_=0;
    std::set<std::pair<std::wstring,std::wstring>> activity_sessions_seen_;
    std::uint64_t activity_generation_=0;
    bool activity_refresh_pending_=false,activity_completion_queued_=false,live_transfer_pending_=false;
    std::uint64_t live_transfer_generation_=0;
    std::map<std::string,std::vector<std::wstring>> live_transfer_bindings_;
    std::set<std::wstring> live_transfer_targets_;
    std::pair<std::uint32_t,std::uint64_t> live_transfer_owner_{};
    std::string live_transfer_unknown_binding_;
    std::unique_ptr<LiveOwnerWatch> live_owner_watch_;
    CheckBox background_enabled_{nullptr},background_notifications_{nullptr},background_metered_{nullptr},background_startup_{nullptr};Button background_save_{nullptr},background_retry_{nullptr};TextBlock background_status_{nullptr};std::uint64_t background_sequence_=0;bool background_checked_=false;
    Windows::Data::Json::JsonObject background_policy_baseline_{nullptr};
    Button background_queue_refresh_{nullptr};
    TextBlock background_queue_summary_{nullptr};
    StackPanel background_queue_rows_{nullptr};
    std::uint64_t background_refresh_generation_=0;
    std::set<std::wstring> hidden_library_ids_;
    bool high_contrast_=false;
    NavigationView navigation_{nullptr};
    PasswordBox key_{nullptr};
    ComboBox verification_{nullptr};
    AppBarButton check_{nullptr};
    AppBarButton recheck_{nullptr};
    AppBarButton config_picker_{nullptr};
    AppBarButton clear_config_{nullptr};
    TextBlock status_{nullptr};
    TextBlock config_note_{nullptr};
    TextBlock details_{nullptr};
    TextBox search_{nullptr};
    ListView games_{nullptr};
    std::vector<std::wstring> rows_;
    std::wstring config_path_;
    std::wstring snapshot_path_;
    std::wstring checksum_path_;
    Markup::IXamlMetadataProvider metadata_ = XamlTypeInfo::XamlControlsXamlMetaDataProvider();
    static inline int startup_error{};
};
}

int WINAPI wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
    saveborne::MainInstance main_instance;
    int watch_count=0;const auto watch_args=CommandLineToArgvW(GetCommandLineW(),&watch_count);
#if !defined(SAVEBORNE_ENABLE_UI_PROBES) || SAVEBORNE_ENABLE_UI_PROBES != 1
    // Refuse BEFORE WinUI/runtime initialization. Offscreen dialogs can still
    // interfere with a foreground game; ordinary builds cannot run these probes.
    if(watch_args && watch_count>=2 && (std::wstring_view(watch_args[1])==L"--navigation-probe" || std::wstring_view(watch_args[1])==L"--update-probe" || std::wstring_view(watch_args[1])==L"--first-save-recovery-probe" || std::wstring_view(watch_args[1])==L"--cloud-setup-probe" || std::wstring_view(watch_args[1])==L"--notification-probe" || std::wstring_view(watch_args[1])==L"--fixture-profile" || std::wstring_view(watch_args[1])==L"--fixture-config" || std::wstring_view(watch_args[1])==L"--device-setup-probe")){LocalFree(watch_args);return ERROR_NOT_SUPPORTED;}
#endif
    if(watch_args){if(watch_count==2 && std::wstring_view(watch_args[1])==L"--register-preview"){LocalFree(watch_args);const bool registered=saveborne::register_current_runtime(saveborne::current_executable());if(registered)saveborne::update_agent_startup_runtime();return registered?0:ERROR_GEN_FAILURE;}if(watch_count==3 && std::wstring_view(watch_args[1])==L"--crash-watch"){const std::wstring token(watch_args[2]);LocalFree(watch_args);return saveborne::crash_watch_entry(token);}LocalFree(watch_args);}
    try {
        winrt::init_apartment(winrt::apartment_type::single_threaded);
        const PACKAGE_VERSION minimum{};
        winrt::check_hresult(MddBootstrapInitialize2(0x00010008, L"", minimum, MddBootstrapInitializeOptions_None));
        struct RuntimeScope {
            ~RuntimeScope() { MddBootstrapShutdown(); }
        } runtime;
        int argument_count{};
        const auto arguments = CommandLineToArgvW(GetCommandLineW(), &argument_count);
        if (!arguments) return static_cast<int>(GetLastError());
        struct ArgumentsScope { LPWSTR* value; ~ArgumentsScope() { LocalFree(value); } } arguments_scope{arguments};
        if(argument_count==2 && std::wstring_view(arguments[1])==L"--notification-probe"){saveborne::NativeNotifications notifications;if(!notifications.start())return ERROR_NOT_SUPPORTED;return notifications.show(saveborne::NativeNotice::test,true)?0:ERROR_NOT_READY;}
        if (argument_count == 2 && std::wstring_view(arguments[1]) == L"--start-in-tray") App::start_in_tray = true;
        else if(argument_count==3 && std::wstring_view(arguments[1])==L"--review-game"){
            App::pending_review=saveborne::parse_review_id(winrt::to_string(winrt::hstring(arguments[2])));
            if(!App::pending_review)return ERROR_INVALID_PARAMETER;
            App::review_requested_at=GetTickCount64();
        }
        else if (argument_count == 2 && std::wstring_view(arguments[1]) == L"--demo") App::demo_mode = true;
        else if(argument_count==2 && std::wstring_view(arguments[1])==L"--cloud-setup-probe") App::cloud_setup_probe=true;
        else if(argument_count==2 && std::wstring_view(arguments[1])==L"--navigation-probe") App::navigation_probe=true;
        else if(argument_count==4 && std::wstring_view(arguments[1])==L"--first-save-recovery-probe"){App::first_save_recovery_probe=true;App::navigation_probe=true;App::isolated_fixture=true;App::initial_profile=arguments[2];App::fixture_snapshot=arguments[3];}
        else if(argument_count==3 && std::wstring_view(arguments[1])==L"--fixture-profile") {App::isolated_fixture=true;App::initial_profile=arguments[2];}
#if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
        else if(argument_count==2 && std::wstring_view(arguments[1])==L"--update-probe"){App::update_probe=true;App::isolated_fixture=true;App::navigation_probe=true;}
        else if(argument_count==3 && std::wstring_view(arguments[1])==L"--device-setup-probe"){
            const auto profile=std::filesystem::path(arguments[2]),root=std::filesystem::canonical(profile.parent_path());
            if(root.parent_path()!=std::filesystem::canonical(std::filesystem::temp_directory_path()) || !root.filename().wstring().starts_with(L"saveborne-setup-ui-fixture-") || (profile.filename()!=L"Ready" && profile.filename()!=L"Empty"))return ERROR_INVALID_PARAMETER;
            if(GetFileAttributesW(profile.c_str())!=INVALID_FILE_ATTRIBUTES && (GetFileAttributesW(profile.c_str())&FILE_ATTRIBUTE_REPARSE_POINT))return ERROR_INVALID_PARAMETER;
            App::isolated_fixture=true;App::device_setup_probe=true;App::initial_profile=profile.wstring();
            if(profile.filename()==L"Ready"){const auto created=saveborne::create_profile(profile);if(created.code && created.code!=5)return static_cast<int>(created.code);}
        }
#endif
        else if (argument_count == 3 && std::wstring_view(arguments[1]) == L"--config") App::initial_config = arguments[2];
        else if (argument_count == 3 && std::wstring_view(arguments[1]) == L"--profile-dir") App::initial_profile = arguments[2];
        else if (argument_count == 5 && std::wstring_view(arguments[1]) == L"--config" && std::wstring_view(arguments[3]) == L"--profile-dir") {
            App::initial_config=arguments[2];App::initial_profile=arguments[4];
        }
        else if (argument_count == 5 && std::wstring_view(arguments[1]) == L"--fixture-config" && std::wstring_view(arguments[3]) == L"--profile-dir") {
            App::isolated_fixture=true;App::initial_config=arguments[2];App::initial_profile=arguments[4];
        }
        else if(argument_count>=2 && std::wstring_view(arguments[1]).starts_with(L"----AppNotificationActivated:")){}
        else if (argument_count != 1) return ERROR_INVALID_PARAMETER;
        if(argument_count==1 || App::start_in_tray || App::pending_review || (argument_count>=2 && std::wstring_view(arguments[1]).starts_with(L"----AppNotificationActivated:"))){if(saveborne::register_current_runtime(saveborne::current_executable()))saveborne::update_agent_startup_runtime();if(!main_instance.acquire(L"Local\\Saveborne.MainUI.v6",true,!App::start_in_tray)){
            if(App::pending_review)saveborne::focus_cloud_review(*App::pending_review);
            return 0;
        }saveborne::primary_ui_instance=&main_instance;}
        if(!App::cloud_setup_probe && !App::navigation_probe && !App::isolated_fixture){
            PWSTR local=nullptr;
            if(SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData,KF_FLAG_DONT_VERIFY,nullptr,&local)) && local){const auto folder=std::filesystem::path(local)/L"Saveborne"/L"Diagnostics";CoTaskMemFree(local);saveborne::diagnostic_log.open(folder);}
            else CoTaskMemFree(local);
            SetUnhandledExceptionFilter(saveborne::diagnostic_crash);
            if(!saveborne::start_crash_watcher())saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::native_failure,ERROR_NOT_READY);
        }
        Application::Start([](auto&&) { winrt::make<App>(); });
        return App::startup_error;
    } catch (const winrt::hresult_error& error) {
        saveborne::diagnostic_log.write(saveborne::DiagnosticEvent::xaml_failure,static_cast<unsigned>(error.code().value));
        return static_cast<int>(error.code());
    }
}
