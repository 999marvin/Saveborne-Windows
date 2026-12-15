#include "background_agent.h"
#include "background_queue.h"
#include "launcher_job.h"
#include "launch_host_state.h"
#include "native_notifications.h"
#include "diagnostic_log.h"
#include "cloud_cancellation.h"
#include <winrt/Windows.Networking.Connectivity.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <atomic>
#include <memory>
#include <thread>
#include <set>
namespace saveborne {
namespace {
struct AgentEvents{HANDLE owner=nullptr,stop=nullptr,wake=nullptr,network=nullptr,reconnected=nullptr;~AgentEvents(){for(const auto handle:{owner,stop,wake,network,reconnected})if(handle)CloseHandle(handle);}};
bool network_ready(bool allow_metered){using namespace winrt::Windows::Networking::Connectivity;const auto profile=NetworkInformation::GetInternetConnectionProfile();if(!profile || profile.GetNetworkConnectivityLevel()!=NetworkConnectivityLevel::InternetAccess)return false;const auto cost=profile.GetConnectionCost();return allow_metered || (cost.NetworkCostType()==NetworkCostType::Unrestricted && !cost.Roaming() && !cost.OverDataLimit());}
}
std::uint32_t run_background_agent(const std::filesystem::path& profile,const std::string& scan,const std::string& client,NativeNotifications& notifications,const wchar_t* scope)noexcept{
    try{
        using namespace winrt::Windows::Data::Json;using namespace winrt::Windows::Networking::Connectivity;
        ProfileJobResult initial;for(unsigned attempt=0;attempt<6;++attempt){initial=profile_launch_settings(profile,"{\"action\":\"background_read\"}");if(initial.code!=6 || attempt==5)break;Sleep(30*(attempt+1));}if(initial.code)return initial.code;if(!JsonObject::Parse(initial.json).GetNamedObject(L"policy").GetNamedBoolean(L"enabled"))return 0;
        auto events=std::make_shared<AgentEvents>();const auto owner=agent_object_name(L"owner",scope),stop=agent_object_name(L"stop",scope),wake=agent_object_name(L"wake",scope);
        const auto sid_begin=owner.find(L"S-1-"),sid_end=owner.rfind(L'.');if(sid_begin==std::wstring::npos || sid_end<=sid_begin)return 7;const auto sddl=L"D:P(A;;GA;;;"+owner.substr(sid_begin,sid_end-sid_begin)+L")";PSECURITY_DESCRIPTOR descriptor=nullptr;if(!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(),SDDL_REVISION_1,&descriptor,nullptr))return 7;struct FreeDescriptor{PSECURITY_DESCRIPTOR value;~FreeDescriptor(){LocalFree(value);}} free_descriptor{descriptor};SECURITY_ATTRIBUTES security{sizeof(security),descriptor,FALSE};
        events->owner=CreateMutexW(&security,FALSE,owner.c_str());if(!events->owner)return 7;const auto acquired=WaitForSingleObject(events->owner,0);if(acquired!=WAIT_OBJECT_0 && acquired!=WAIT_ABANDONED)return 0;struct Ownership{HANDLE handle;~Ownership(){ReleaseMutex(handle);}} ownership{events->owner};events->stop=CreateEventW(&security,TRUE,FALSE,stop.c_str());events->wake=CreateEventW(&security,FALSE,FALSE,wake.c_str());const auto network=agent_object_name(L"network",scope);events->network=CreateEventW(&security,FALSE,FALSE,network.c_str());events->reconnected=CreateEventW(&security,FALSE,FALSE,agent_object_name(L"google-reconnected",scope).c_str());
        if(!events->stop || !events->wake || !events->network || !events->reconnected)return 7;ResetEvent(events->stop);
        DiagnosticLog log;log.open(profile/L"Diagnostics"/L"Agent");CloudCancellation cancelled;
        std::jthread monitor([events,&cancelled]{WaitForSingleObject(events->stop,INFINITE);cancelled.request();});
        struct StopMonitor{std::shared_ptr<AgentEvents> events;~StopMonitor(){SetEvent(events->stop);}} stop_monitor{events};
        winrt::event_token network_token{};bool observing=false;try{network_token=NetworkInformation::NetworkStatusChanged([events](auto const&){SetEvent(events->network);});observing=true;}catch(...){}
        struct Unsubscribe{bool active;winrt::event_token token;~Unsubscribe(){if(active)try{NetworkInformation::NetworkStatusChanged(token);}catch(...){}}} unsubscribe{observing,network_token};
        const auto background=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN);struct Priority{bool active;~Priority(){if(active)SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_END);}} priority{background!=0};
        DWORD wait=0;unsigned failures=0;std::uint32_t last_notice=0;bool handoff=false;BackgroundHistoryRetries history_retries;
        while(!cancelled.requested()){
            if(wait){HANDLE handles[]{events->stop,events->wake,events->network,events->reconnected};const auto signal=WaitForMultipleObjects(4,handles,FALSE,wait);if(signal==WAIT_OBJECT_0 || signal==WAIT_FAILED)break;if(signal==WAIT_OBJECT_0+1){history_retries.requested();failures=0;}else if(signal==WAIT_OBJECT_0+2){history_retries.network_changed();}else if(signal==WAIT_OBJECT_0+3){history_retries.reconnected();}}
            wait=INFINITE;if(cancelled.requested())break;
            if(std::wstring_view(scope)==L"Background.v6"){const auto runtime=current_runtime();wchar_t self[32768]{};const auto length=GetModuleFileNameW(nullptr,self,32768);if(runtime && length && length<32768 && _wcsicmp(self,runtime->launcher.c_str())!=0){handoff=true;break;}}
            const auto state=read_upload_queue(profile);if(state.code){log.write(DiagnosticEvent::native_failure,state.code);if(state.code!=6)break;wait=250;continue;}
            const auto view=JsonObject::Parse(state.json),policy=view.GetNamedObject(L"policy");if(!policy.GetNamedBoolean(L"enabled"))break;const auto targets=view.GetNamedArray(L"queued_targets");
            std::set<std::wstring> queued;
            for(const auto& item:targets)queued.emplace(item.GetString());
            const auto eligible=history_retries.ready(queued,wait);
            if(eligible.empty())continue;
            // Setup may be completed or replaced after an idle agent started.
            // Read only the app registration; user OAuth remains in the profile.
            std::shared_ptr<GoogleApplicationRegistration> registration;const std::string empty_client;const std::string* effective_client=&client;
            if(std::wstring_view(scope)==L"Background.v6"){wchar_t module[32768]{};const auto length=GetModuleFileNameW(nullptr,module,32768);if(length && length<32768)registration=read_google_application_registration(std::filesystem::path(module).parent_path()/L"Saveborne.Google.json");if(!registration || registration->code==96)registration=read_google_application_registration(profile.parent_path()/L"GoogleApp"/L"Saveborne.Google.json");effective_client=registration && !registration->code?&registration->json:&empty_client;}
            if(effective_client->empty()){log.write(DiagnosticEvent::cloud_finished,41);continue;}bool online=false;try{online=network_ready(policy.GetNamedBoolean(L"allow_metered"));}catch(...){}if(!online){if(!observing)wait=300000;continue;}
            if(launch_host_state(profile)!=LaunchHostState::idle){wait=30000;continue;}
            const bool notify=policy.GetNamedBoolean(L"notifications");bool first_target=true;
            std::uint32_t result=0;std::wstring attempted;bool no_work=false;
            for(const auto& target:eligible){if(cancelled.requested())break;attempted=target;
                if(notify){JsonObject label_request;label_request.Insert(L"action",JsonValue::CreateStringValue(L"label"));label_request.Insert(L"target_id",JsonValue::CreateStringValue(target));const auto label=profile_launch_settings(profile,winrt::to_string(label_request.Stringify()));notifications.game_name(label.code?winrt::hstring{}:JsonObject::Parse(label.json).GetNamedString(L"name",L""));notifications.show(NativeNotice::saving,last_notice!=0 || !first_target);}first_target=false;
                const auto progress=+[](void* context,std::uint32_t stage,std::uint64_t done,std::uint64_t total){auto& notice=*static_cast<NativeNotifications*>(context);if(stage==6 || stage==11 || stage==13)notice.verifying();else if(stage==10 || stage==12)notice.transfer(done,total);};
                log.write(DiagnosticEvent::cloud_started,0);const auto retried=retry_pending_launch_sync(profile,winrt::to_string(target),scan,*effective_client,cancelled.token(),notify?progress:nullptr,&notifications);result=retried.code;log.write(DiagnosticEvent::cloud_finished,result);if(result)break;no_work=retried.json==no_pending_upload;history_retries.completed(target);
            }
            if(cancelled.requested())break;
            if(!result){
                failures=0;
                const auto review=history_retries.review_code(view.GetNamedNumber(L"login_count",0)>0);
                last_notice=review?review:history_retries.delayed_code();
                if(notify){
                    if(last_notice)notifications.game_name({});
                    notifications.show(review?NativeNotice::review:(last_notice?NativeNotice::queued:no_work?NativeNotice::queue_changed:NativeNotice::complete),no_work && !last_notice,last_notice);
                }
                wait=0;
            }
            else if(result==44){
                wait=history_retries.unavailable(attempted);
                if(notify)notifications.show(NativeNotice::queued,last_notice==result,result);
                last_notice=result;
            }
            else if(result==6){wait=30000u*(1u<<(std::min)(failures++,3u));if(notify)notifications.show(NativeNotice::queued,last_notice==result,result);last_notice=result;}
            else{
                const bool delayed=result==109 && history_retries.next(attempted).has_value();
                if(!delayed)history_retries.hold(attempted,result);
                if(notify)notifications.show(delayed?NativeNotice::queued:NativeNotice::review,last_notice==result,result);
                last_notice=result;
                // Re-read immediately so another game can run during this delay.
                wait=0;
            }
        }
        log.write(DiagnosticEvent::exit,0);return handoff?ERROR_REVISION_MISMATCH:0;
    }catch(...){return 7;}
}
}
