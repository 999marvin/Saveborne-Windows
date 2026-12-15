#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "background_agent.h"
#include "background_queue.h"
#include "first_cloud_save.h"
#include "profile_jobs.h"
#include "native_notifications.h"
#include "cloud_cancellation.h"
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <fstream>
#include <iostream>
#include <thread>
#include <atomic>
#include <source_location>
namespace fs=std::filesystem;using namespace winrt::Windows::Data::Json;
static void require(bool value,std::source_location where=std::source_location::current()){if(!value){std::cerr<<"Agent fixture line "<<where.line()<<", Windows status "<<GetLastError()<<".\n";throw std::runtime_error("Agent fixture");}}
int work(){winrt::init_apartment(winrt::apartment_type::multi_threaded);struct Apartment{~Apartment(){winrt::clear_factory_cache();winrt::uninit_apartment();}} apartment;
    {
        auto review=JsonObject::Parse(LR"({"target_id":"game","offset":0,"expected_heads":{"game":["a"],"nand":["a"]},"versions":[{"revision_id":"a","current_branch":true},{"revision_id":"b","current_branch":false}]})");
        const auto highlight=[&]{return saveborne::highlight_first_cloud_save(review,false,false);};
        require(highlight());
        require(!saveborne::highlight_first_cloud_save(review,true,false));
        require(!saveborne::highlight_first_cloud_save(review,false,true));
        review.SetNamedValue(L"offset",JsonValue::CreateNumberValue(32));require(!highlight());
        review.SetNamedValue(L"offset",JsonValue::CreateNumberValue(0));
        auto rows=review.GetNamedArray(L"versions");
        rows.GetObjectAt(1).SetNamedValue(L"current_branch",JsonValue::CreateBooleanValue(true));require(!highlight());
        rows.GetObjectAt(1).SetNamedValue(L"current_branch",JsonValue::CreateBooleanValue(false));
        for(auto json:{LR"({"game":["a","b"]})",LR"({"game":["a"],"nand":["b"]})",LR"({"other":["a"]})",LR"({"game":[]})",LR"({})"}){
            review.SetNamedValue(L"expected_heads",JsonObject::Parse(json));require(!highlight());
        }
        review.Remove(L"expected_heads");require(!highlight());
        std::cout<<"First-save selection and linked-store conflicts passed.\n";
    }
    const auto read_page=[](unsigned offset)->saveborne::ProfileJobResult{
        if(!offset)return {0,LR"({"queue_revision":"81","queued_count":2,"queued_targets":["a"],"queued_status":[{"code":109}]})"};
        require(offset==1);
        return {0,LR"({"queue_revision":"81","queued_count":2,"queued_targets":["b"],"queued_status":[{"code":44}]})"};
    };
    const auto combined=saveborne::collect_upload_queue(read_page);
    require(!combined.code);
    const auto merged=JsonObject::Parse(combined.json);
    require(merged.GetNamedArray(L"queued_targets").GetStringAt(1)==L"b");
    require(merged.GetNamedArray(L"queued_status").GetObjectAt(1).GetNamedNumber(L"code")==44);
    const auto changed=saveborne::collect_upload_queue([&](unsigned offset){
        auto part=read_page(offset);
        if(offset)part.json.replace(part.json.find(L"81"),2,L"82");
        return part;
    });
    require(changed.code==6 && changed.json.empty());
    const auto stalled=saveborne::collect_upload_queue([&](unsigned offset){
        return offset?saveborne::ProfileJobResult{0,LR"({"queue_revision":"81","queued_count":2,"queued_targets":[],"queued_status":[]})"}:read_page(0);
    });
    require(stalled.code==7 && stalled.json.empty());
    std::cout<<"Upload queue pagination, revision change and empty page checks passed.\n";
    const auto suffix=std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64());const auto root=fs::temp_directory_path()/(L"saveborne-agent-fixture-"+suffix);require(!fs::exists(root));require(saveborne::create_profile(root).code==0);const auto scope=L"BackgroundFixture."+suffix;saveborne::NativeNotifications disabled;require(saveborne::run_background_agent(root,"{}","",disabled,scope.c_str())==0);require(!saveborne::background_agent_running(scope.c_str()) && !fs::exists(root/L"Diagnostics"));std::cout<<"Disabled worker performs no work and creates no diagnostics.\n";
    const auto read=saveborne::profile_launch_settings(root,"{\"action\":\"background_read\"}");require(read.code==0);JsonObject change;change.Insert(L"action",JsonValue::CreateStringValue(L"background_save"));change.Insert(L"expected_sequence",JsonObject::Parse(read.json).GetNamedValue(L"expected_sequence"));change.Insert(L"policy",JsonObject::Parse(L"{\"enabled\":true,\"notifications\":false,\"allow_metered\":false}"));const auto saved=saveborne::profile_launch_settings(root,winrt::to_string(change.Stringify()));require(saved.code==0);const auto sequence=JsonObject::Parse(saved.json).GetNamedNumber(L"expected_sequence");
    std::atomic<unsigned> code=7;std::jthread worker([&]{winrt::init_apartment(winrt::apartment_type::multi_threaded);{saveborne::NativeNotifications notices;code=saveborne::run_background_agent(root,"{}","",notices,scope.c_str());}winrt::clear_factory_cache();winrt::uninit_apartment();});struct StopFixture{const std::wstring& scope;~StopFixture(){saveborne::signal_background_agent(true,scope.c_str());}} stop_fixture{scope};for(unsigned i=0;i<200 && !saveborne::background_agent_running(scope.c_str());++i)Sleep(10);if(!saveborne::background_agent_running(scope.c_str())){saveborne::signal_background_agent(true,scope.c_str());throw std::runtime_error("Agent did not start");}Sleep(100);require(saveborne::run_background_agent(root,"{}","",disabled,scope.c_str())==0);require(saveborne::signal_google_reconnected(scope.c_str()));Sleep(30);saveborne::signal_background_agent(false,scope.c_str());Sleep(30);saveborne::signal_background_agent(true,scope.c_str());worker.join();require(code==0 && !saveborne::background_agent_running(scope.c_str()));const auto after=saveborne::profile_launch_settings(root,"{\"action\":\"background_read\"}");require(after.code==0 && JsonObject::Parse(after.json).GetNamedNumber(L"expected_sequence")==sequence);std::cout<<"Idle agent, duplicate owner, wake and cooperative stop preserve the profile generation.\n";
    {std::ofstream(root/L"Saveborne.exe")<<"synthetic app";std::ofstream(root/L"Saveborne.Launcher.exe")<<"synthetic helper; never executed";}
    const auto key=L"Software\\SaveborneAgentFixture-"+suffix,run=key+L"\\Run",owner=key+L"\\Owner";const auto helper=root/L"Saveborne.Launcher.exe";require(saveborne::configure_agent_startup(true,helper,run.c_str(),owner.c_str()));const auto command=saveborne::agent_run_value(run.c_str(),L"SaveborneSync");require(command==L"\""+fs::canonical(root/L"Saveborne.exe").wstring()+L"\" --start-in-tray");HKEY registry=nullptr;require(RegOpenKeyExW(HKEY_CURRENT_USER,run.c_str(),0,KEY_SET_VALUE,&registry)==ERROR_SUCCESS);const std::wstring foreign=L"foreign fixture command";require(RegSetValueExW(registry,L"SaveborneSync",0,REG_SZ,reinterpret_cast<const BYTE*>(foreign.c_str()),static_cast<DWORD>((foreign.size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS);RegCloseKey(registry);require(!saveborne::configure_agent_startup(false,helper,run.c_str(),owner.c_str()) && saveborne::agent_run_value(run.c_str(),L"SaveborneSync")==foreign);require(RegOpenKeyExW(HKEY_CURRENT_USER,run.c_str(),0,KEY_SET_VALUE,&registry)==ERROR_SUCCESS);require(RegSetValueExW(registry,L"SaveborneSync",0,REG_SZ,reinterpret_cast<const BYTE*>(command.c_str()),static_cast<DWORD>((command.size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS);RegCloseKey(registry);require(saveborne::configure_agent_startup(false,helper,run.c_str(),owner.c_str()) && saveborne::agent_run_value(run.c_str(),L"SaveborneSync").empty());require(key.starts_with(L"Software\\SaveborneAgentFixture-"));require(RegDeleteTreeW(HKEY_CURRENT_USER,key.c_str())==ERROR_SUCCESS);std::cout<<"Fixture startup ownership preserves foreign commands and removes only its owned entry.\n";
    require(fs::canonical(root).parent_path()==fs::canonical(fs::temp_directory_path()) && root.filename().wstring().starts_with(L"saveborne-agent-fixture-"));fs::remove_all(root);return 0;
}
int cancellation(){try{
    const auto root=fs::temp_directory_path()/(L"saveborne-agent-cancel-fixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(!fs::exists(root));require(saveborne::create_profile(root).code==0);
    const auto before=saveborne::profile_launch_settings(root,"{\"action\":\"background_read\"}");require(before.code==0);
    saveborne::CloudCancellation token;require(!token.requested() && saveborne_cloud_cancel_requested(nullptr)==0);std::thread stop([&]{token.request();});stop.join();require(token.requested());
    const auto result=saveborne::profile_cloud_job(root,R"({"client_id":"123456789-test.apps.googleusercontent.com","client_secret":null})",R"({"action":"refresh_history","route_id":"00000000000000000000000000000000"})",token.token());require(result.code==48 && result.json.empty());
    const auto after=saveborne::profile_launch_settings(root,"{\"action\":\"background_read\"}");require(after.code==0 && before.json==after.json && !fs::exists(root/L"Backups"));require(fs::canonical(root).parent_path()==fs::canonical(fs::temp_directory_path()) && root.filename().wstring().starts_with(L"saveborne-agent-cancel-fixture-"));fs::remove_all(root);std::cout<<"Native stop token crossed Rust cloud ABI safely; cancellation made no profile/backup changes or network request.\n";return 0;
}catch(...){std::cerr<<"Background cancellation fixture failed.\n";return 1;}}
int device_ui(){try{
    winrt::init_apartment(winrt::apartment_type::multi_threaded);struct Apartment{~Apartment(){winrt::clear_factory_cache();winrt::uninit_apartment();}} apartment;
    wchar_t directory[32768]{};const auto length=GetEnvironmentVariableW(L"SAVEBORNE_DEVICE_UI_FIXTURE",directory,32768);require(length && length<32768);const auto root=fs::canonical(directory);require(root.parent_path()==fs::canonical(fs::temp_directory_path()) && root.filename().wstring().starts_with(L"saveborne-device-ui-fixture-"));
    const auto source=root/L"synthetic-profile.json",profile=root/L"Profile";const auto read=[](fs::path const& path){std::ifstream file(path,std::ios::binary);require(file.good());return std::vector<char>{std::istreambuf_iterator<char>(file),{}};};const auto original=read(source);require(!fs::exists(profile));require(saveborne::import_profile(source,profile).code==0);const auto key=read(profile/L"profile-key.dpapi");
    const auto event_name=L"Local\\Saveborne.DeviceUiFixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64());const auto event=CreateEventW(nullptr,TRUE,FALSE,event_name.c_str());require(event!=nullptr);JsonObject ready;ready.Insert(L"profile",JsonValue::CreateStringValue(profile.wstring()));ready.Insert(L"event",JsonValue::CreateStringValue(event_name));ready.Insert(L"root",JsonValue::CreateStringValue(root.wstring()));std::cout<<winrt::to_string(ready.Stringify())<<std::endl;
    const auto waited=WaitForSingleObject(event,600000);CloseHandle(event);require(waited==WAIT_OBJECT_0 && read(source)==original && read(profile/L"profile-key.dpapi")==key && !fs::exists(profile/L"Backups"));require(fs::canonical(root).parent_path()==fs::canonical(fs::temp_directory_path()));fs::remove_all(root);std::cout<<"Device UI fixture preserved its source, protected key and absence of backups; no network account was configured.\n";return 0;
}catch(...){std::cerr<<"Device UI fixture not verified; synthetic state retained.\n";return 1;}}
int main(int argc,char** argv){try{if(argc==2 && std::string_view(argv[1])=="--cancel-only")return cancellation();if(argc==2 && std::string_view(argv[1])=="--devices-ui")return device_ui();return work();}catch(...){std::cerr<<"Background-agent fixture failed.\n";return 1;}}
