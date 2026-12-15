#include "launcher_job.h"
#include "windows_fs_safety.h"
#include "main_instance.h"
#include "launch_status.h"
#include "launch_host_state.h"
#include "profile_store.h"
#include "diagnostic_log.h"
#include "live_transfer.h"
#include <Windows.h>
#include <roapi.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <string_view>
#include <cmath>
#include <limits>
namespace {
// Kernel sharing lease, held through preflight, owned play and postgame capture.
// A stale filename is harmless after a crash; no secret or mutable state inside.
struct ExecutionLease {
    saveborne::PinnedLocalDirectory directory;
    HANDLE file=INVALID_HANDLE_VALUE;
    const wchar_t* leaf=L"launch-host.lock";
    ~ExecutionLease(){if(file!=INVALID_HANDLE_VALUE){CloseHandle(file);if(std::wstring_view(leaf)==L"launch-host.lock")saveborne::announce_activity();}}
    std::uint32_t acquire(const std::filesystem::path& profile,const wchar_t* name=L"launch-host.lock"){
        leaf=name;
        if(!directory.open(profile))return 22;
        return retry();
    }
    std::uint32_t retry(){
        if(!saveborne::open_relative_file(directory.leaf_handle(),leaf,GENERIC_READ|GENERIC_WRITE,0,3,nullptr,file)){const auto error=GetLastError();return error==ERROR_SHARING_VIOLATION || error==ERROR_LOCK_VIOLATION?6u:22u;}
        return saveborne::ordinary_file(file)?0u:22u;
    }
};
struct Apartment {
    HRESULT status=RoInitialize(RO_INIT_MULTITHREADED);
    // A worker can be called repeatedly on a thread without a persistent COM
    // apartment. Drop cached activation factories before releasing our apartment.
    ~Apartment() {if(SUCCEEDED(status)) {winrt::clear_factory_cache();RoUninitialize();}}
    bool valid() const noexcept {return SUCCEEDED(status) || status==RPC_E_CHANGED_MODE;}
};
bool opaque_id(std::wstring_view id) {
    if(id.size()!=32) return false;
    for(const auto c:id) if(!((c>=L'0' && c<=L'9') || (c>=L'a' && c<=L'f') || (c>=L'A' && c<=L'F'))) return false;
    return true;
}
struct StatusRecorder{
    const std::filesystem::path& profile;const std::string& binding;saveborne::LauncherJobResult& result;saveborne::DiagnosticLog& log;std::uint32_t stage=0,last_progress=0;
    void progress(std::uint32_t value) noexcept{if(value!=last_progress){last_progress=value;log.write(saveborne::DiagnosticEvent::launch_stage,value);}}
    void record(std::uint32_t value,std::uint32_t code=0) noexcept{if(value==2 && result.local_only)value=9;stage=value;const auto saved=saveborne::record_owned_launch_status(profile,binding,value,code);if(saved.code)log.write(saveborne::DiagnosticEvent::launch_status_failed,saved.code);progress(value);saveborne::announce_activity();}
    ~StatusRecorder(){
        if(!stage)return;
        const auto code=saveborne::launch_display_code(result);
        if(code){record(saveborne::postgame_retry_pending(result) || !result.code ? 7u : 6u,code);return;}
        record(result.awaiting_first_save?8u:result.local_only?10u:result.cloud_completed?5u:7u);
    }
};
}
namespace saveborne {
SessionReceipt session_receipt(std::wstring_view session,const std::wstring& json) noexcept {
    try {
        if(!opaque_id(session))return SessionReceipt::invalid;
        const auto reply=winrt::Windows::Data::Json::JsonObject::Parse(json);
        if(std::wstring_view(reply.GetNamedString(L"session_id"))!=session)return SessionReceipt::invalid;
        const auto state=reply.GetNamedString(L"state");
        if(state==L"captured" && !reply.GetNamedString(L"snapshot_id").empty())return SessionReceipt::captured;
        if(state==L"no_save_yet" && !reply.HasKey(L"snapshot_id"))return SessionReceipt::no_save;
        if(state==L"completed")return SessionReceipt::completed;
        if(state==L"held")return SessionReceipt::held;
    } catch(...) {}
    return SessionReceipt::invalid;
}
ProfileJobResult record_owned_launch_status(const std::filesystem::path& profile,const std::string& binding,std::uint32_t stage,std::uint32_t code) noexcept{
    try{
        if(binding.size()!=32 || binding.find_first_not_of("0123456789abcdefABCDEF")!=std::string::npos)return {1,{}};
        const auto request=std::string("{\"action\":\"record_status\",\"binding_id\":\"")+binding+"\",\"stage\":"+std::to_string(stage)+",\"code\":"+std::to_string(code)+"}";
        // Only retry noncommitted status writes. The worker reloads current
        // configuration and uses CAS; no launch/capture/provider work is replayed.
        ProfileJobResult result;
        for(unsigned attempt=0;attempt<8;++attempt){
            if(attempt)Sleep(20);
            result=profile_launch_settings(profile,request);
            if(result.code!=5 && result.code!=6)return result;
        }
        return result;
    }catch(...){return {7,{}};}
}
ProfileJobResult hold_pending_launch_sync(const std::filesystem::path& profile,const std::string& request) noexcept{
    try{ExecutionLease lease;if(const auto status=lease.acquire(profile))return {status,{}};const auto result=profile_launch_settings(profile,request);if(!result.code)announce_activity();return result;}catch(...){return {7,{}};}
}
ProfileJobResult retry_pending_launch_sync(const std::filesystem::path& profile,const std::string& target,const std::string& scan,const std::string& client,const void* cancel,CloudProgress progress,void* context,std::wstring_view expected_route) noexcept{
    try{
        Apartment apartment;if(!apartment.valid())return {7,{}};
        struct NotifyRelease{bool active=false;~NotifyRelease(){if(active)announce_activity();}} released;
        CloudTransferLease transfer;
        if(const auto code=transfer.acquire(profile))return {code,{}};
        released.active=true;
        using namespace winrt::Windows::Data::Json;
        JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",JsonValue::CreateStringValue(winrt::to_hstring(target)));
        const auto loaded=profile_launch_settings(profile,winrt::to_string(read.Stringify()));if(loaded.code)return loaded;
        const auto model=JsonObject::Parse(loaded.json);
        if(!expected_route.empty()){
            const auto binding=model.GetNamedObject(L"binding",nullptr);
            // The launch settings view exposes a route ID only for cloud bindings.
            if(!binding || std::wstring_view(binding.GetNamedString(L"route_id",L""))!=expected_route)
                return {5,queued_vault_changed};
        }
        const auto sessions=model.GetNamedArray(L"retryable_sessions");if(!sessions.Size())return {0,no_pending_upload};
        LiveTransferWriter live(profile,winrt::to_string(JsonObject::Parse(loaded.json).GetNamedObject(L"binding").GetNamedString(L"id")),announce_transfer);
        struct TransferRelay{LiveTransferWriter* live;CloudProgress progress;void* context;};TransferRelay relay{&live,progress,context};
        const auto report=+[](void* context,std::uint32_t stage,std::uint64_t done,std::uint64_t total){auto& relay=*static_cast<TransferRelay*>(context);relay.live->update(stage,done,total);if(relay.progress)relay.progress(relay.context,stage,done,total);};
        std::uint32_t first_error=0;
        for(const auto& item:sessions){const auto foreground_now=launch_host_state(profile,L"launch-request.lock");if(foreground_now!=LaunchHostState::idle){if(!first_error)first_error=foreground_now==LaunchHostState::busy?6u:22u;break;}JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"synchronize_session"));request.Insert(L"session_id",item.GetObject().GetNamedValue(L"id"));request.Insert(L"scan",JsonObject::Parse(winrt::to_hstring(scan)));
            const auto result=profile_cloud_job(profile,client,winrt::to_string(request.Stringify()),cancel,report,&relay);
            if(stop_upload_retries(result.code,first_error))break;
            if(!result.code){
                const auto receipt=session_receipt(item.GetObject().GetNamedString(L"id"),result.json);
                if(receipt!=SessionReceipt::completed && receipt!=SessionReceipt::held){first_error=138;break;}
                if(receipt==SessionReceipt::held && !first_error)first_error=88;
            }
        }
        record_owned_launch_status(profile,winrt::to_string(JsonObject::Parse(loaded.json).GetNamedObject(L"binding").GetNamedString(L"id")),first_error?((first_error==109 || first_error==44)?7u:6u):5u,first_error);announce_activity();
        // Every retained session already returned completed. An unrelated
        // profile read racing a settings edit cannot undo that confirmation.
        if(first_error)return {first_error,{}};
        return {0,LR"({"state":"completed"})"};
    }catch(...){return {7,{}};}
}
std::optional<std::string> parse_launch_arguments(std::span<const std::wstring> arguments) noexcept {
    try {
        if((arguments.size()!=2 && arguments.size()!=3) || arguments[0]!=L"--launch-id" || !opaque_id(arguments[1]) || (arguments.size()==3 && arguments[2]!=L"--local-only")) return std::nullopt;
        std::string id;id.reserve(32);for(const auto c:arguments[1]) id+=static_cast<char>(c);return id;
    } catch(...) {return std::nullopt;}
}
LauncherJobResult run_local_launcher_job(const std::filesystem::path& profile,
    const std::string& binding,const std::string& scan,const std::wstring& device,
    const void* cancel,bool hide_game,const std::string& client,LauncherProgress progress,void* progress_context,bool local_only) noexcept {
    LauncherJobResult result;
    result.local_only=local_only;
    DiagnosticLog log;
    struct FinishTrace{DiagnosticLog& log;LauncherJobResult& result;ULONGLONG began=GetTickCount64();~FinishTrace(){log.write(DiagnosticEvent::launch_result,result.code);if(result.game_observed)log.write(DiagnosticEvent::game_exit,static_cast<unsigned>(result.game_exit_code));log.write(DiagnosticEvent::launch_elapsed_ms,static_cast<unsigned>((std::min)(GetTickCount64()-began,static_cast<ULONGLONG>(MAXDWORD))));}} trace{log,result};
    try {
        Apartment apartment;if(!apartment.valid()) return result;
        // Validate host metadata before crossing the spawn boundary.
        if(device.empty() || device.size()>128 || winrt::to_string(device).size()>256) {result.code=1;return result;}
        for(const auto c:device) if(c<32 || (c>=127 && c<=159)) {result.code=1;return result;}
        if(saveborne_cloud_cancel_requested(cancel)){result.code=48;return result;}
        ExecutionLease request_gate;if(const auto code=request_gate.acquire(profile,L"launch-request.lock")){result.code=code;return result;}
        // Opening diagnostics creates directories. Wait until the existing
        // profile is pinned so a stale Steam shortcut cannot create one.
        log.open(profile/L"Diagnostics"/L"Launcher");
        ExecutionLease lease;auto acquired=lease.acquire(profile);
        // A transfer can close both handles between the failed acquisition
        // and the marker probe. Retry once at that boundary under launch intent.
        const auto began=GetTickCount64();
        bool waiting=false;
        while(acquired==6){
            const auto marker=launch_host_state(profile,L"launch-background.lock");
            if(marker!=LaunchHostState::busy || GetTickCount64()-began>=30000){
                acquired=lease.retry();
                result.transfer_wait_expired=acquired==6 && marker==LaunchHostState::busy &&
                    !saveborne_cloud_cancel_requested(cancel) &&
                    launch_host_state(profile,L"launch-background.lock")==LaunchHostState::busy;
                break;
            }
            if(!waiting && progress)progress(progress_context,4,0,0);
            waiting=true;
            if(saveborne_cloud_cancel_requested(cancel)){result.code=48;return result;}
            Sleep(50);
            acquired=lease.retry();
        }
        if(acquired){result.code=acquired;return result;}
        if(saveborne_cloud_cancel_requested(cancel)){result.code=48;return result;}
        LiveTransferWriter live(profile,binding,announce_transfer);
        StatusRecorder status{profile,binding,result,log};status.record(1);
        if(progress)progress(progress_context,1,0,0);
        using namespace winrt::Windows::Data::Json;
        SYSTEMTIME before{};GetSystemTime(&before);wchar_t stamp[40]{};swprintf_s(stamp,L"%04u-%02u-%02uT%02u:%02u:%02uZ",before.wYear,before.wMonth,before.wDay,before.wHour,before.wMinute,before.wSecond);
        JsonObject preflight;preflight.Insert(L"scan",JsonObject::Parse(winrt::to_hstring(scan)));preflight.Insert(L"created_at",JsonValue::CreateStringValue(stamp));preflight.Insert(L"device",JsonValue::CreateStringValue(device));
        preflight.Insert(L"local_only",JsonValue::CreateBooleanValue(local_only));
        struct Observers{StatusRecorder* status;LiveTransferWriter* live;LauncherProgress progress;void* context;};Observers observers{&status,&live,progress,progress_context};
        const auto observe=[](void* context,std::uint32_t phase,std::uint64_t done,std::uint64_t total){auto& observer=*static_cast<Observers*>(context);if(phase==2){observer.status->record(2);observer.live->clear();}else observer.status->progress(phase);if(phase>=101 && phase<=113)observer.live->update(phase-100,done,total);if(observer.progress)observer.progress(observer.context,phase,done,total);};
        const auto launch=client.empty() && !local_only?launch_local_profile_game_with_sources(profile,binding,scan,hide_game,cancel):launch_cloud_profile_game_with_sources(profile,binding,winrt::to_string(preflight.Stringify()),client,hide_game,cancel,observe,&observers);
        result.code=launch.code==81?classified_launch_error(launch.native_start_error):launch.code;if(launch.code!=0) return result;
        // Anything after accepted spawn is potentially uncertain until decoded.
        result.code=82;
        const auto state=JsonObject::Parse(launch.json);
        const std::wstring session(state.GetNamedString(L"session_id"));
        const double exit=state.GetNamedNumber(L"exit_code");
        if(!opaque_id(session) || state.GetNamedString(L"phase")!=L"waiting_for_stable_saves" || !std::isfinite(exit) || std::trunc(exit)!=exit || exit<std::numeric_limits<std::int32_t>::min() || exit>std::numeric_limits<std::int32_t>::max()) return result;
        result.game_exit_code=static_cast<std::int32_t>(exit);result.game_observed=true;
        status.record(3);
        if(progress)progress(progress_context,3,0,0);
        SYSTEMTIME now{};GetSystemTime(&now);wchar_t timestamp[40]{};
        swprintf_s(timestamp,L"%04u-%02u-%02uT%02u:%02u:%02uZ",now.wYear,now.wMonth,now.wDay,now.wHour,now.wMinute,now.wSecond);
        JsonObject request;request.Insert(L"session_id",JsonValue::CreateStringValue(session));request.Insert(L"scan",JsonObject::Parse(winrt::to_hstring(scan)));
        request.Insert(L"created_at",JsonValue::CreateStringValue(timestamp));request.Insert(L"device",JsonValue::CreateStringValue(device));
        const auto captured=capture_profile_game_session(profile,winrt::to_string(request.Stringify()),cancel);
        result.code=captured.code?captured.code:138u;
        result.capture_status=captured.json;
        if(captured.code)return result;
        const auto capture=session_receipt(session,captured.json);
        if(capture==SessionReceipt::no_save){result.awaiting_first_save=true;result.code=0;return result;}
        if(capture!=SessionReceipt::captured)return result;
        // StatusRecorder runs after a possible move of the returned JSON string.
        result.capture_confirmed=true;
        if(result.game_exit_code==0 && !client.empty() && state.GetNamedBoolean(L"cloud_session",false)){
            status.record(4);
            JsonObject sync;sync.Insert(L"action",JsonValue::CreateStringValue(L"synchronize_session"));sync.Insert(L"session_id",JsonValue::CreateStringValue(session));sync.Insert(L"scan",JsonObject::Parse(winrt::to_hstring(scan)));
            struct Relay{LauncherProgress callback;void* context;StatusRecorder* status;LiveTransferWriter* live;};Relay relay{progress,progress_context,&status,&live};
            const auto transfer=[](void* context,std::uint32_t stage,std::uint64_t done,std::uint64_t total){const auto& relay=*static_cast<Relay*>(context);relay.status->progress(100+stage);relay.live->update(stage,done,total);if(relay.callback)relay.callback(relay.context,100+stage,done,total);};
            const auto sent=profile_cloud_job(profile,client,winrt::to_string(sync.Stringify()),cancel,transfer,&relay);
            if(sent.code){result.code=sent.code;return result;}
            const auto receipt=session_receipt(session,sent.json);
            if(receipt==SessionReceipt::held){result.code=88;return result;}
            if(receipt!=SessionReceipt::completed)return result;
            result.cloud_completed=true;
        }
        result.code=0;
        return result;
    } catch(...) {return result;}
}
}
