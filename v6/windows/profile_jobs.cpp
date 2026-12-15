#include "profile_jobs.h"
#include "launch_host_state.h"
#include "recovery_pins.h"
#include <Windows.h>
#include <shellapi.h>
#include <shlobj.h>
#include <objbase.h>
#include <roapi.h>
#include <thread>
#include <chrono>
#include <memory>
#include "profile_key.h"
#include "profile_store.h"
#include "profile_process_guard.h"
#include "process_inventory.h"
#include "windows_fs_safety.h"
#include <vector>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>

namespace {
using saveborne::detail::RestorePins;
using saveborne::detail::pin_recovery_path;
using saveborne::detail::rename_recovery_path;
std::uint32_t open_google_browser(void*,const wchar_t* text,std::size_t length) noexcept {
    try {
        if(!text || length==0 || length>8192) return 1;
        const std::wstring url(text,length);
        if(!url.starts_with(L"https://accounts.google.com/o/oauth2/v2/auth?") || url.find_first_of(L"\r\n\t")!=std::wstring::npos || url.find(L'\0')!=std::wstring::npos) return 1;
        std::uint32_t result=1;
        std::thread presenter([&] {
            const auto apartment=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE);
            if(FAILED(apartment)) return;
            SHELLEXECUTEINFOW info{};info.cbSize=sizeof(info);
            info.fMask=SEE_MASK_NOASYNC|SEE_MASK_FLAG_NO_UI;info.lpVerb=L"open";info.lpFile=url.c_str();info.nShow=SW_SHOWNORMAL;
            if(ShellExecuteExW(&info)) result=0;
            CoUninitialize();
        });
        presenter.join();return result;
    } catch(...) {return 1;}
}
thread_local std::wstring blocking_program;
std::uint32_t check_processes(void*,const wchar_t* id,std::size_t id_length,const wchar_t* emulator,std::size_t emulator_length,
    const SaveborneWideName* bindings,std::size_t count) noexcept {
    try {
        const auto inventory=saveborne::take_process_inventory();
        const std::wstring target(id,id_length),label(emulator,emulator_length);
        const auto inspect=[&](const std::wstring& binding) {
            const auto result=saveborne::evaluate_process_guard(inventory,target,label,binding);
            switch(result.decision) {
            case saveborne::ProcessDecision::closed:return 0u;
            case saveborne::ProcessDecision::running:
                for(const auto& process:inventory.processes){
                    if(process.pid==result.pid && process.executable.find_first_of(L"/\\\r\n")==std::wstring::npos){
                        blocking_program=process.executable;
                        break;
                    }
                }
                return 1u;
            case saveborne::ProcessDecision::binding_required:return 3u;
            default:return 2u;
            }
        };
        if(count==0) return inspect({});
        for(std::size_t index=0;index<count;++index) {const auto status=inspect(std::wstring(bindings[index].text,bindings[index].length));if(status!=0) return status;}
        return 0;
    } catch(...) {return 2;}
}
}
namespace saveborne {
std::wstring take_blocking_program() noexcept {
    std::wstring name;name.swap(blocking_program);return name;
}
ProfileJobResult profile_media(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory root;if(!root.open(profile))return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};
        const auto catalog=profile/L"Catalog-v1",artwork=catalog/L"Artwork";
        if(ensure_private_profile_directory(catalog)!=KeyStatus::ok || ensure_private_profile_directory(artwork)!=KeyStatus::ok)return {105,{}};
        PinnedLocalDirectory catalog_pin,artwork_pin;if(!catalog_pin.open(catalog) || !artwork_pin.open(artwork))return {105,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        const auto code=saveborne_profile_media(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());return {code,code==0?std::wstring(text.data()):std::wstring{}};
    }catch(...){return {104,{}};}
}
ProfileJobResult commit_profile_recovery(const std::filesystem::path& profile,const std::string& request) noexcept {
    CloudTransferLease transfer;
    if(const auto code=transfer.acquire(profile))return {code,{}};
    return recover_profile_snapshot(profile,request);
}
ProfileJobResult recover_profile_snapshot(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory profile_pin;if(!profile_pin.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};
        RestorePins pins;std::vector<wchar_t> text(1048576);const auto parent=profile.wstring();
        PWSTR home{};if(FAILED(SHGetKnownFolderPath(FOLDERID_Profile,KF_FLAG_DONT_VERIFY,nullptr,&home)))return {83,{}};
        const std::unique_ptr<wchar_t,decltype(&CoTaskMemFree)> home_storage(home,CoTaskMemFree);const std::wstring home_path(home);
        const auto code=saveborne_profile_recovery(parent.data(),parent.size(),key.data(),key.size(),home_path.data(),home_path.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),check_processes,pin_recovery_path,rename_recovery_path,&pins,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    }catch(...){return {7,{}};}
}
GoogleApplicationRegistration::~GoogleApplicationRegistration() {if(!json.empty()) SecureZeroMemory(json.data(),json.size());}
std::shared_ptr<GoogleApplicationRegistration> read_google_application_registration(const std::filesystem::path& path) {
    auto result=std::make_shared<GoogleApplicationRegistration>();
    try {
        PinnedLocalDirectory guard;if(!guard.open(path.parent_path())) {result->code=98;return result;}
        HANDLE file=INVALID_HANDLE_VALUE;
        if(!open_relative_file(guard.leaf_handle(),path.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,file)) {
            result->code=GetLastError()==ERROR_FILE_NOT_FOUND || GetLastError()==ERROR_PATH_NOT_FOUND?96u:98u;return result;
        }
        const auto close=[](void* handle){CloseHandle(handle);};const std::unique_ptr<void,decltype(close)> handle(file,close);
        LARGE_INTEGER size{};if(!GetFileSizeEx(file,&size) || size.QuadPart<1 || size.QuadPart>16384) {result->code=97;return result;}
        result->json.resize(static_cast<std::size_t>(size.QuadPart));DWORD read=0;
        if(!ReadFile(file,result->json.data(),static_cast<DWORD>(result->json.size()),&read,nullptr) || read!=result->json.size()) {result->code=97;return result;}
        std::vector<wchar_t> text(4096);
        result->code=saveborne_google_client_id(reinterpret_cast<const std::uint8_t*>(result->json.data()),result->json.size(),text.data(),text.size());
        if(result->code==0) result->metadata=text.data();else result->code=97;
        return result;
    } catch(...) {result->code=97;return result;}
}
ProfileJobResult profile_cloud_overview(const std::filesystem::path& profile) noexcept {
    try {
        if(!std::filesystem::exists(profile)) return {23,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        const auto code=saveborne_profile_cloud_overview(parent.data(),parent.size(),key.data(),key.size(),text.data(),text.size());if(code)return {code,{}};
        std::wstring value(text.data());if(value.empty() || value.back()!=L'}')return {7,{}};value.pop_back();const auto host=launch_host_state(profile);value+=L",\"launch_host\":\"";value+=host==LaunchHostState::idle?L"idle":host==LaunchHostState::busy?L"busy":L"unavailable";value+=L"\"}";return {0,std::move(value)};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_target_settings(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        PWSTR home{};if(FAILED(SHGetKnownFolderPath(FOLDERID_Profile,KF_FLAG_DONT_VERIFY,nullptr,&home))) return {91,{}};
        const std::unique_ptr<wchar_t,decltype(&CoTaskMemFree)> storage(home,CoTaskMemFree);
        const std::wstring home_path(home);const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        const auto code=saveborne_profile_target_settings(parent.data(),parent.size(),key.data(),key.size(),home_path.data(),home_path.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_presentation_edit(const std::filesystem::path& profile,const std::string& change) noexcept {
    try {
        struct Apartment{HRESULT status=RoInitialize(RO_INIT_MULTITHREADED);~Apartment(){if(SUCCEEDED(status)){winrt::clear_factory_cache();RoUninitialize();}}} apartment;
        if(FAILED(apartment.status) && apartment.status!=RPC_E_CHANGED_MODE)return {7,{}};
        using namespace winrt::Windows::Data::Json;
        const auto edit=JsonObject::Parse(winrt::to_hstring(change));
        const auto operation=edit.GetNamedString(L"operation");
        if(operation!=L"rename" && operation!=L"artwork")return {1,{}};
        ProfileJobResult result{6,{}};
        for(unsigned attempt=0;attempt<5;++attempt){
            result=profile_target_settings(profile,"{\"action\":\"read\"}");
            if(!result.code){
                const auto current=JsonObject::Parse(result.json);JsonObject request;
                request.Insert(L"action",JsonValue::CreateStringValue(L"edit"));
                request.Insert(L"expected_revision",current.GetNamedValue(L"revision"));
                request.Insert(L"change",edit);
                result=profile_target_settings(profile,winrt::to_string(request.Stringify()));
            }
            if(result.code!=5 && result.code!=6)return result;
            if(attempt<4)std::this_thread::sleep_for(std::chrono::milliseconds(25*(attempt+1)));
        }
        return result;
    }catch(...){return {7,{}};}
}
ProfileJobResult confirm_profile_recovery_key_file(const std::filesystem::path& profile,const std::filesystem::path& source,bool consent) noexcept {
    if(!consent) return {60,{}};
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        RecoveryKeyReadFile file;const auto status=file.open(source);if(status!=KeyStatus::ok) return {status==KeyStatus::unsafe_path?72u:status==KeyStatus::invalid_key_file?71u:70u,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_confirm_recovery_key_file(parent.data(),parent.size(),key.data(),key.size(),file.get(),1,text.data(),text.size());return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult discover_profile_steam_accounts(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        const auto code=saveborne_profile_steam_accounts(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult remember_profile_discovery(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();const auto code=saveborne_profile_remember_discovery(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size());return {code,{}};
    } catch(...) {return {7,{}};}
}
namespace detail {
std::uint32_t profile_process_check(void* context,const wchar_t* id,std::size_t id_length,const wchar_t* emulator,std::size_t emulator_length,const SaveborneWideName* bindings,std::size_t count) noexcept {
    return check_processes(context,id,id_length,emulator,emulator_length,bindings,count);
}
}
ProfileJobResult capture_profile_game_session(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        const auto code=saveborne_profile_session_capture(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),cancel,check_processes,nullptr,text.data(),text.size());
        return {code,(code==0 || code==86 || code==87 || code==119)?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult export_profile_recovery_key(const std::filesystem::path& profile,
    const std::filesystem::path& destination,bool consent) noexcept {
    if(!consent) return {60,{}};
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        RecoveryKeyFile file;const auto status=file.create(destination);
        if(status!=KeyStatus::ok) return {status==KeyStatus::already_exists?61u:status==KeyStatus::unsafe_path?62u:63u,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_export_recovery_key(parent.data(),parent.size(),key.data(),key.size(),
            file.get(),1,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult connect_profile_google(const std::filesystem::path& profile,const std::string& client,
    const std::string& request,const void* cancel,GoogleBrowser browser,void* context,CloudProgress progress) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_google_connect(parent.data(),parent.size(),key.data(),key.size(),
            reinterpret_cast<const std::uint8_t*>(client.data()),client.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),
            cancel,browser?browser:open_google_browser,progress,context,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_cloud_job(const std::filesystem::path& profile,const std::string& client,
    const std::string& request,const void* cancel,CloudProgress progress,void* context) noexcept {
    try {
        struct Apartment{HRESULT status=RoInitialize(RO_INIT_MULTITHREADED);~Apartment(){if(SUCCEEDED(status)){winrt::clear_factory_cache();RoUninitialize();}}} apartment;
        if(FAILED(apartment.status) && apartment.status!=RPC_E_CHANGED_MODE)return {7,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        winrt::Windows::Data::Json::JsonObject parsed;
        if(!winrt::Windows::Data::Json::JsonObject::TryParse(winrt::to_hstring(request),parsed) || !parsed.HasKey(L"action") || parsed.GetNamedValue(L"action").ValueType()!=winrt::Windows::Data::Json::JsonValueType::String)return {1,{}};
        const auto action=parsed.GetNamedString(L"action");
        CloudTransferLease transfer;
        if(action==L"synchronize_game" || action==L"resolve_local_game" || action==L"resolve_cloud_game") {
            if(const auto code=transfer.acquire(profile))return {code,{}};
        }
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto downloads=profile/L"Downloads-v1";
        if(ensure_private_profile_directory(downloads)!=KeyStatus::ok)return {22,{}};
        PinnedLocalDirectory downloads_pin;if(!downloads_pin.open(downloads))return {22,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        RestorePins restore_pins;
        const auto code=saveborne_profile_cloud_automatic(parent.data(),parent.size(),key.data(),key.size(),
            reinterpret_cast<const std::uint8_t*>(client.data()),client.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),
            cancel,check_processes,pin_recovery_path,rename_recovery_path,&restore_pins,progress,context,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult create_profile(const std::filesystem::path& profile) noexcept {
    try {
        if(ensure_private_profile_directory(profile)!=KeyStatus::ok) return {22,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;auto status=load_profile_key(profile,key);
        if(status==KeyStatus::missing) status=create_profile_key(profile,key);
        if(status!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::uint64_t sequence=0;
        return {saveborne_profile_create(parent.data(),parent.size(),key.data(),key.size(),&sequence),{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult create_profile_from_recovery_file(const std::filesystem::path& profile,const std::filesystem::path& source,bool consent) noexcept {
    if(!consent)return {60,{}};
    try {
        RecoveryKeyReadFile file;const auto opened=file.open(source);
        if(opened!=KeyStatus::ok)return {opened==KeyStatus::unsafe_path?72u:opened==KeyStatus::invalid_key_file?71u:70u,{}};
        // Validate before creating the storage key/directory. Keep the same pinned
        // handle through creation; no path reopen or secret bytes in native UI.
        if(const auto valid=saveborne_recovery_key_file_validate(file.get());valid)return {valid,{}};
        if(ensure_private_profile_directory(profile)!=KeyStatus::ok)return {22,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};
        ProfileKey key;auto status=load_profile_key(profile,key);
        if(status==KeyStatus::missing)status=create_profile_key(profile,key);
        if(status!=KeyStatus::ok)return {21,{}};
        const auto parent=profile.wstring();std::uint64_t sequence=0;
        return {saveborne_profile_create_from_recovery_key_file(parent.data(),parent.size(),key.data(),key.size(),file.get(),1,&sequence),{}};
    }catch(...){return {7,{}};}
}
ProfileJobResult compare_profile_saves(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        const auto code=saveborne_profile_compare(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_peer_job(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        const auto code=saveborne_profile_peer(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult discover_profile_saves(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        if(!std::filesystem::exists(profile)) return {23,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        // A metadata cache failure must not make saves disappear. The read-only
        // fallback performs the same scan without creating/repairing a catalog.
        PinnedLocalDirectory catalog_guard;const auto catalog=profile/L"Catalog-v1";
        const auto indexed=ensure_private_profile_directory(catalog)==KeyStatus::ok && catalog_guard.open(catalog);
        std::uint32_t catalog_code=2;
        std::uint32_t code=6;
        // Startup status reads and installation discovery can overlap an atomic
        // profile commit. Retry only the explicit Busy result, off the UI thread.
        for(unsigned attempt=0;attempt<6;++attempt){
        code=indexed
            ?saveborne_profile_discover_indexed(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size(),&catalog_code)
            :saveborne_profile_discover(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());
        if(code!=6 || attempt==5)break;Sleep(30*(attempt+1));
        }
        return {code,code==0?std::wstring(text.data()):std::wstring{},catalog_code};
    } catch(...) {return {7,{}};}
}
ProfileJobResult bind_profile_game(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();return {saveborne_profile_bind_process(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size()),{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult import_profile(const std::filesystem::path& source,const std::filesystem::path& profile) noexcept {
    try {
        if(ensure_private_profile_directory(profile)!=KeyStatus::ok) return {22,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;auto status=load_profile_key(profile,key);
        if(status==KeyStatus::missing) status=create_profile_key(profile,key);
        if(status!=KeyStatus::ok) return {21,{}};
        const auto input=source.wstring(),parent=profile.wstring();std::uint64_t sequence=0;
        const auto code=saveborne_profile_import(input.data(),input.size(),parent.data(),parent.size(),key.data(),key.size(),&sequence);
        return {code,{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult backup_profile_save(const std::filesystem::path& profile,const std::string& request) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        const auto code=saveborne_profile_backup(parent.data(),parent.size(),key.data(),key.size(),
            reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),check_processes,nullptr,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_game_history(const std::filesystem::path& profile,const std::wstring& target,std::size_t offset) noexcept {
    try {
        const auto parent=profile.wstring();std::vector<wchar_t> text(131072);
        const auto code=saveborne_profile_game_history(parent.data(),parent.size(),target.data(),target.size(),offset,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
ProfileJobResult profile_backup_history(const std::filesystem::path& profile) noexcept {
    try {
        const auto parent=profile.wstring();std::vector<wchar_t> text(1048576);
        const auto code=saveborne_profile_backup_history(parent.data(),parent.size(),text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    } catch(...) {return {7,{}};}
}
}
