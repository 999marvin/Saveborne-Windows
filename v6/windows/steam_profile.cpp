#include "profile_jobs.h"
#include "profile_key.h"
#include "steam_file_transaction.h"
#include "process_inventory.h"
#include "steam_artwork.h"
#include "steam_icon.h"
#include "steam_client_state.h"
#include <roapi.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <algorithm>
#include <memory>
#include <cstring>
#include <cwctype>
#include <utility>
namespace {
struct ClientHandle {HANDLE value=nullptr;DWORD pid=0;ClientHandle()=default;ClientHandle(HANDLE h,DWORD p=0):value(h),pid(p){}ClientHandle(ClientHandle const&)=delete;ClientHandle& operator=(ClientHandle const&)=delete;ClientHandle(ClientHandle&& other)noexcept:value(std::exchange(other.value,nullptr)),pid(other.pid){}~ClientHandle(){if(value && value!=INVALID_HANDLE_VALUE)CloseHandle(value);}};
struct Clients {std::uint32_t status=135;std::vector<ClientHandle> processes;};
bool exited_since_snapshot(DWORD pid){const auto current=saveborne::take_process_inventory();return current.complete && std::none_of(current.processes.begin(),current.processes.end(),[&](const auto& entry){return entry.pid==pid;});}
Clients steam_clients(std::filesystem::path const& installation,saveborne::SteamClientDiagnostic* diagnostic=nullptr){
    struct Detail {saveborne::SteamClientDiagnostic* output;std::uint32_t stage=1;~Detail(){if(output){output->stage=stage;output->windows_error=GetLastError();}}} detail{diagnostic};
    Clients result;saveborne::PinnedLocalDirectory directory;if(!directory.open(installation))return result;
    detail.stage=2;ClientHandle own;if(!OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&own.value))return result;std::vector<std::uint8_t> own_sid(16384);DWORD size=0;if(!GetTokenInformation(own.value,TokenUser,own_sid.data(),static_cast<DWORD>(own_sid.size()),&size))return result;
    detail.stage=3;const auto inventory=saveborne::take_process_inventory();if(!inventory.complete)return result;
    for(auto const& item:inventory.processes){if(!saveborne::steam_client_name(item.executable))continue;
        detail.stage=4;ClientHandle process{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,FALSE,item.pid),item.pid};if(!process.value){if(GetLastError()==ERROR_INVALID_PARAMETER || exited_since_snapshot(item.pid))continue;return result;}
        if(WaitForSingleObject(process.value,0)==WAIT_OBJECT_0)continue;std::wstring image(32768,L'\0');DWORD length=static_cast<DWORD>(image.size());if(!QueryFullProcessImageNameW(process.value,0,image.data(),&length)){if(WaitForSingleObject(process.value,0)==WAIT_OBJECT_0)continue;return result;}image.resize(length);if(!saveborne::steam_client_image(installation,std::move(image)))continue;
        ClientHandle token;if(!OpenProcessToken(process.value,TOKEN_QUERY,&token.value)){if(WaitForSingleObject(process.value,0)==WAIT_OBJECT_0)continue;return result;}std::vector<std::uint8_t> sid(16384);if(!GetTokenInformation(token.value,TokenUser,sid.data(),static_cast<DWORD>(sid.size()),&size))return result;if(!EqualSid(reinterpret_cast<TOKEN_USER*>(own_sid.data())->User.Sid,reinterpret_cast<TOKEN_USER*>(sid.data())->User.Sid))return result; // Foreign client may share this installation; never close it or claim the library is idle.
        result.processes.push_back(std::move(process));
    }
    detail.stage=0;SetLastError(0);result.status=result.processes.empty()?0u:130u;return result;
}
struct Host{std::unique_ptr<saveborne::SteamFileTransaction> transaction;std::filesystem::path path;std::wstring installation;};
using Closed=std::uint32_t(*)(void*,const wchar_t*,std::size_t);
using Inspect=std::uint32_t(*)(void*,const wchar_t*,std::size_t,std::uint8_t*,std::uint8_t*,std::size_t,std::size_t*,std::uint32_t*);
using Publish=std::uint32_t(*)(void*,const wchar_t*,std::size_t,const std::uint8_t*,const std::uint8_t*,std::size_t,std::uint32_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t);
using Recover=std::uint32_t(*)(void*,const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,std::uint32_t);
extern "C" std::uint32_t saveborne_profile_publish_steam(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,Closed,Inspect,Publish,Recover,void*,wchar_t*,std::size_t);
std::uint32_t closed(void* opaque,const wchar_t* root,std::size_t length)noexcept{
    try{
        auto& host=*static_cast<Host*>(opaque);host.installation=std::wstring(root,length);return saveborne::inspect_steam_for_setup(host.installation);
    }catch(...){return 135;}
}
std::uint32_t inspect(void* opaque,const wchar_t* path,std::size_t length,std::uint8_t* id,std::uint8_t* output,std::size_t capacity,std::size_t* written,std::uint32_t* present)noexcept{
    try{auto& host=*static_cast<Host*>(opaque);host.transaction.reset();host.path=std::wstring(path,length);host.transaction=std::make_unique<saveborne::SteamFileTransaction>();if(host.transaction->open(host.path)!=saveborne::SteamFileStatus::ok)return 134;const auto before=host.transaction->original();if(before && before->size()>capacity)return 134;std::copy(host.transaction->identity().begin(),host.transaction->identity().end(),id);*present=before?1u:0u;*written=before?before->size():0;if(before)std::copy(before->begin(),before->end(),output);return 0;}catch(...){return 134;}
}
bool checkpoint(void* opaque,saveborne::SteamFileStep step)noexcept{auto& host=*static_cast<Host*>(opaque);return step==saveborne::SteamFileStep::replacement_published || closed(opaque,host.installation.data(),host.installation.size())==0;}
std::uint32_t publish(void* opaque,const wchar_t* path,std::size_t length,const std::uint8_t* identity,const std::uint8_t* before,std::size_t before_size,std::uint32_t present,const std::uint8_t* after,std::size_t after_size,const std::uint8_t* job,std::size_t job_size)noexcept{
    try{auto& host=*static_cast<Host*>(opaque);if(!host.transaction || host.path!=std::filesystem::path(std::wstring(path,length)) || closed(opaque,host.installation.data(),host.installation.size()))return 130;std::array<std::uint8_t,32> id{};std::copy_n(identity,32,id.begin());if(host.transaction->stage(std::string(reinterpret_cast<const char*>(job),job_size),{after,after_size})!=saveborne::SteamFileStatus::ok)return 134;const auto result=host.transaction->publish(id,present?std::optional(std::span(before,before_size)):std::nullopt,checkpoint,&host);return result==saveborne::SteamFileStatus::ok?0u:133u;}catch(...){return 133;}
}
std::uint32_t recover(void* opaque,const wchar_t* path,std::size_t length,const std::uint8_t* job,std::size_t job_size,const std::uint8_t* before,std::size_t before_size,std::uint32_t present)noexcept{
    try{auto& host=*static_cast<Host*>(opaque);host.transaction.reset();if(closed(opaque,host.installation.data(),host.installation.size()))return 130;const auto result=saveborne::SteamFileTransaction::recover_missing(std::wstring(path,length),std::string(reinterpret_cast<const char*>(job),job_size),present?std::optional(std::span(before,before_size)):std::nullopt);return result==saveborne::SteamFileStatus::ok?0u:133u;}catch(...){return 133;}
}
}
namespace saveborne {
std::uint32_t inspect_steam_for_setup(std::filesystem::path const& installation)noexcept{try{return steam_clients(installation).status;}catch(...){return 135;}}
SteamClientDiagnostic inspect_steam_diagnostic(std::filesystem::path const& installation)noexcept{SteamClientDiagnostic result;try{const auto clients=steam_clients(installation,&result);result.status=clients.status;result.clients=static_cast<std::uint32_t>(clients.processes.size());}catch(...){result.windows_error=GetLastError();}return result;}
std::uint32_t close_steam_for_setup(const std::filesystem::path& installation)noexcept{
    try{
        PinnedLocalDirectory directory;if(!directory.open(installation))return 135;const auto started=GetTickCount64();unsigned quiet=0;
        while(GetTickCount64()-started<30000){auto clients=steam_clients(installation);if(clients.status==135)return 135;
            if(clients.processes.empty()){if(++quiet==3)return 0;}else{quiet=0;
                for(auto const& process:clients.processes){ClientHandle terminate{OpenProcess(PROCESS_TERMINATE|SYNCHRONIZE,FALSE,process.pid)};
                    // The original query handle stays held. If it exited while
                    // opening termination rights, never act on a recycled PID.
                    if(WaitForSingleObject(process.value,0)==WAIT_OBJECT_0)continue;
                    if(!terminate.value || !TerminateProcess(terminate.value,0)){if(WaitForSingleObject(process.value,0)==WAIT_OBJECT_0)continue;return 135;}
                    const auto waited=WaitForSingleObject(process.value,250);if(waited!=WAIT_OBJECT_0 && waited!=WAIT_TIMEOUT)return 135;
                }
            }Sleep(200);
        }return 136;
    }catch(...){return 135;}
}
ProfileJobResult publish_profile_steam(const std::filesystem::path& profile,const std::string& request)noexcept{
    try{
        struct Apartment{HRESULT status=RoInitialize(RO_INIT_MULTITHREADED);~Apartment(){if(SUCCEEDED(status)){winrt::clear_factory_cache();RoUninitialize();}}}apartment;
        if(FAILED(apartment.status))return {134,{}};
        if(request.size()>65536)return {1,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};const auto jobs=profile/L"Steam-publication-jobs";if(ensure_private_profile_directory(jobs)!=KeyStatus::ok)return {134,{}};PinnedLocalDirectory jobs_guard;if(!jobs_guard.open(jobs))return {134,{}};
        bool icon_conversion_failed=false;
        auto publication_request=request;
        try {
            using namespace winrt::Windows::Data::Json;
            auto model=JsonObject::Parse(winrt::to_hstring(request));
            auto assets=model.GetNamedArray(L"artwork",JsonArray());
            for(std::uint32_t index=0;index<assets.Size() && assets.Size()<=5;++index){
                auto asset=assets.GetObjectAt(index);
                if(asset.GetNamedString(L"kind")!=L"icon")continue;
                const auto icon=prepare_steam_icon(profile/L"SteamIcons",std::wstring(asset.GetNamedString(L"path")));
                if(icon){
                    asset.SetNamedValue(L"path",JsonValue::CreateStringValue(icon->wstring()));
                    assets.SetAt(index,asset);
                    model.SetNamedValue(L"artwork",assets);
                    publication_request=winrt::to_string(model.Stringify());
                }else icon_conversion_failed=true;
                break;
            }
        }catch(...){return {1,{}};}
        Host host;std::vector<wchar_t> text(65536);const auto parent=profile.wstring();const auto code=saveborne_profile_publish_steam(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(publication_request.data()),publication_request.size(),closed,inspect,publish,recover,&host,text.data(),text.size());if(code)return {code,{}};
        using namespace winrt::Windows::Data::Json;auto result=JsonObject::Parse(text.data());SteamArtworkResult artwork;
        try{const auto model=JsonObject::Parse(winrt::to_hstring(request));const auto rows=model.GetNamedArray(L"artwork",JsonArray());std::vector<SteamArtSource> sources;for(const auto& item:rows){const auto row=item.GetObject();sources.push_back({std::wstring(row.GetNamedString(L"kind")),std::wstring(row.GetNamedString(L"path"))});}const auto allowed=[](void* opaque){auto& h=*static_cast<Host*>(opaque);return closed(opaque,h.installation.data(),h.installation.size())==0;};if(!sources.empty())artwork=install_steam_artwork(host.path.parent_path()/L"grid",static_cast<std::uint32_t>(result.GetNamedNumber(L"app_id")),sources,allowed,&host);
        }catch(...){artwork.failed=1;}
        if(icon_conversion_failed)++artwork.failed;
        result.Insert(L"artwork_copied",JsonValue::CreateNumberValue(artwork.copied));result.Insert(L"artwork_preserved",JsonValue::CreateNumberValue(artwork.preserved));result.Insert(L"artwork_failed",JsonValue::CreateNumberValue(artwork.failed));return {0,std::wstring(result.Stringify())};
    }catch(...){return {134,{}};}
}
}
