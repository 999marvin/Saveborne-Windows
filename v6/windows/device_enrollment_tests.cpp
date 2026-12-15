#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include "profile_jobs.h"
#include "profile_store.h"
#include <condition_variable>
#include <fstream>
#include <iostream>
#include <mutex>
#include <source_location>
#include <stdexcept>
#include <thread>
#include <vector>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
namespace fs=std::filesystem;
void require(bool ok,std::source_location at=std::source_location::current()){if(!ok){std::cerr<<"Enrollment assertion "<<at.line()<<'\n';throw std::runtime_error("fixture failed");}}
std::vector<char> read(fs::path const& path){std::ifstream input(path,std::ios::binary);require(input.good());return {std::istreambuf_iterator<char>(input),{}};}
struct Fixture{fs::path root;Fixture(){root=fs::temp_directory_path()/(L"saveborne-code-native-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(fs::create_directory(root));}~Fixture(){const auto resolved=fs::canonical(root);if(resolved.parent_path()!=fs::canonical(fs::temp_directory_path()) || !root.filename().wstring().starts_with(L"saveborne-code-native-"))std::terminate();fs::remove_all(root);}};
struct Ready {std::mutex mutex;std::condition_variable changed;std::wstring code;~Ready(){if(!code.empty())SecureZeroMemory(code.data(),code.size()*sizeof(wchar_t));}};
std::uint32_t ready(void* context,const wchar_t* code,std::size_t length)noexcept{try{auto& value=*static_cast<Ready*>(context);std::lock_guard lock(value.mutex);value.code.assign(code,length);value.changed.notify_one();return 0;}catch(...){return 1;}}
std::string join_request(const std::wstring& code,bool consent=true){using namespace winrt::Windows::Data::Json;JsonObject value;value.Insert(L"code",JsonValue::CreateStringValue(code));value.Insert(L"device",JsonValue::CreateStringValue(L"Synthetic handheld"));value.Insert(L"consent",JsonValue::CreateBooleanValue(consent));JsonArray interfaces;interfaces.Append(JsonValue::CreateStringValue(L"127.0.0.1"));value.Insert(L"interfaces",interfaces);return winrt::to_string(value.Stringify());}
int main(int argc,char** argv){try{
    require(argc==2);winrt::init_apartment(winrt::apartment_type::multi_threaded);Fixture fixture;const auto first=fixture.root/L"First",second=fixture.root/L"Second";require(saveborne::create_profile(first).code==0);
    const auto source_key=read(first/L"profile-key.dpapi");
    const bool artwork_copy=std::string(argv[1])=="artwork";const bool short_code=std::string(argv[1])=="short" || artwork_copy;const std::string share=short_code?R"({"ip":"127.0.0.1","device":"Synthetic desktop","consent":true,"short_code":true})":R"({"ip":"127.0.0.1","device":"Synthetic desktop","consent":true})";
    if(std::string(argv[1])=="enroll" || short_code){
        const auto run=[&](bool copy=false,bool verify=false){Ready context;std::shared_ptr<void> cancel(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);require(static_cast<bool>(cancel));saveborne::ProfileJobResult hosted{7,{}};
            auto source_request=winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(share));if(copy)source_request.Insert(L"include_artwork",winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));const auto source_bytes=winrt::to_string(source_request.Stringify());
            std::jthread worker([&]{hosted=saveborne::share_profile_device_code(first,source_bytes,cancel.get(),ready,&context);context.changed.notify_one();});
            std::wstring code;{std::unique_lock lock(context.mutex);const bool announced=context.changed.wait_for(lock,std::chrono::seconds(5),[&]{return !context.code.empty();});if(!announced){saveborne_cloud_cancel_request(cancel.get());worker.join();require(false);}code=context.code;}
            auto destination_request=winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(join_request(code)));if(copy)destination_request.Insert(L"artwork_only",winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));if(verify)destination_request.Insert(L"verify_only",winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));const auto destination_bytes=winrt::to_string(destination_request.Stringify());const auto joined=verify?saveborne::verify_profile_device_code(second,destination_bytes,cancel.get()):copy?saveborne::copy_artwork_from_device_code(second,destination_bytes,cancel.get()):saveborne::create_profile_from_device_code(second,destination_bytes,cancel.get());SecureZeroMemory(code.data(),code.size()*sizeof(wchar_t));worker.join();return std::make_pair(hosted,joined);
        };
        const auto [hosted,joined]=run();require(hosted.code==0 && joined.code==0);require(source_key==read(first/L"profile-key.dpapi"));require(source_key!=read(second/L"profile-key.dpapi"));
        require(saveborne::export_profile_recovery_key(first,fixture.root/L"first.key",true).code==0);require(saveborne::export_profile_recovery_key(second,fixture.root/L"second.key",true).code==0);require(read(fixture.root/L"first.key")==read(fixture.root/L"second.key"));
        const auto second_key=read(second/L"profile-key.dpapi");const auto [rejected_host,rejected_join]=run();require(rejected_join.code==5 && rejected_host.code==168);require(second_key==read(second/L"profile-key.dpapi"));
        if(short_code){
            // The handheld generated a code by mistake. Cancel the live listener
            // and immediately verify a fresh desktop code on the same profile.
            Ready listener;
            std::shared_ptr<void> stop(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);
            require(static_cast<bool>(stop));
            saveborne::ProfileJobResult cancelled{7,{}};
            std::jthread waiting([&]{cancelled=saveborne::share_profile_device_code(second,share,stop.get(),ready,&listener);});
            bool started=false;
            {
                std::unique_lock lock(listener.mutex);
                started=listener.changed.wait_for(lock,std::chrono::seconds(5),[&]{return listener.code.size()==7;});
            }
            saveborne_cloud_cancel_request(stop.get());
            waiting.join();
            require(started && cancelled.code==166 && second_key==read(second/L"profile-key.dpapi"));
            const auto [host,peer]=run(false,true);
            for(const auto* result:{&host,&peer}){
                require(result->code==0);
                const auto data=winrt::Windows::Data::Json::JsonObject::Parse(result->json);
                require(data.GetNamedString(L"drive_check")==L"both_missing");
                require(data.GetNamedBoolean(L"verified_existing") && !data.GetNamedBoolean(L"profile_created") && !data.GetNamedBoolean(L"artwork_copied"));
            }
            std::cout<<"Cancelled an active code and verified in the opposite direction on both profiles.\n";
            for(const auto& path:{first,second}){
                const auto overview=saveborne::profile_cloud_overview(path);
                require(overview.code==0 && !winrt::Windows::Data::Json::JsonObject::Parse(overview.json).GetNamedString(L"last_paired_device").empty());
            }
            require(source_key==read(first/L"profile-key.dpapi") && second_key==read(second/L"profile-key.dpapi"));
        }
        if(artwork_copy){
            require(saveborne::profile_media(first,R"({"action":"set_key","api_key":"0123456789abcdef0123456789abcdef"})").code==0);
            require(winrt::Windows::Data::Json::JsonObject::Parse(saveborne::profile_media(second,R"({"action":"settings"})").json).GetNamedBoolean(L"configured")==false);
            const auto [copied_host,copied_join]=run(true);require(copied_host.code==0 && copied_join.code==0);const auto metadata=winrt::Windows::Data::Json::JsonObject::Parse(copied_join.json);require(metadata.GetNamedBoolean(L"artwork_copied") && !metadata.GetNamedBoolean(L"profile_created"));require(copied_join.json.find(L"0123456789abcdef")==std::wstring::npos);
            require(source_key==read(first/L"profile-key.dpapi"));require(second_key==read(second/L"profile-key.dpapi"));require(winrt::Windows::Data::Json::JsonObject::Parse(saveborne::profile_media(second,R"({"action":"settings"})").json).GetNamedBoolean(L"configured"));
            std::cout<<"Native six-digit artwork copy preserves both existing DPAPI keys and returns metadata only.\n";
        }
        std::cout<<"Native loopback enrollment creates independent DPAPI protection with matching recovery identity; existing profile refused.\n";
    }else{
        require(std::string(argv[1])=="refuse");require(saveborne::create_profile_from_device_code(second,join_request(L"12345"),nullptr).code==161);require(!fs::exists(second));
        require(saveborne::create_profile_from_device_code(second,join_request(L"123456",false),nullptr).code==160);require(!fs::exists(second));
        require(saveborne::share_profile_device_code(first,R"({"ip":"0.0.0.0","device":"Fixture","consent":true})",nullptr,ready,nullptr).code==162);
        require(saveborne::share_profile_device_code(first,R"({"ip":"127.0.0.1","device":"Fixture","consent":false})",nullptr,ready,nullptr).code==160);
        Ready context;const auto cancel_ready=[](void*,const wchar_t*,std::size_t)noexcept->std::uint32_t{return 1;};require(saveborne::share_profile_device_code(first,share,nullptr,cancel_ready,&context).code==166);require(source_key==read(first/L"profile-key.dpapi"));
        std::cout<<"Bad/unauthorized code creates no directory or storage key; invalid listener and cancelled presentation preserve source.\n";
    }
    return 0;
}catch(...){return 1;}}
