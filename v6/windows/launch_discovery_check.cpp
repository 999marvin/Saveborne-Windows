// Development-only read-only proposal check. Never prints private commands/paths.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "profile_jobs.h"
#include <shlobj.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <iostream>
using namespace winrt::Windows::Data::Json;
static winrt::hstring folder(REFKNOWNFOLDERID id){PWSTR value{};winrt::check_hresult(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&value));winrt::hstring result(value);CoTaskMemFree(value);return result;}
int wmain(int argc,wchar_t** argv){
    if(argc!=5 && argc!=6 && !(argc==3 && std::wstring_view(argv[1])==L"--diagnose"))return 2;
    try{
        winrt::init_apartment(winrt::apartment_type::multi_threaded);
        JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(folder(FOLDERID_Documents)));locations.Insert(L"roaming",JsonValue::CreateStringValue(folder(FOLDERID_RoamingAppData)));locations.Insert(L"local",JsonValue::CreateStringValue(folder(FOLDERID_LocalAppData)));JsonObject scan;scan.Insert(L"locations",locations);
        if(argc==3){JsonObject diagnostic;diagnostic.Insert(L"action",JsonValue::CreateStringValue(L"diagnose"));diagnostic.Insert(L"scan",scan);const auto result=saveborne::profile_launch_settings(argv[2],winrt::to_string(diagnostic.Stringify()));std::cout<<"Read-only diagnostic status "<<result.code<<".\n";if(!result.code)std::wcout<<result.json<<L"\n";return static_cast<int>(result.code);}
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"resolve"));request.Insert(L"target_id",JsonValue::CreateStringValue(argv[2]));request.Insert(L"title_id",JsonValue::CreateStringValue(argv[3]));request.Insert(L"emulator",JsonValue::CreateStringValue(argv[4]));request.Insert(L"save_path",JsonValue::CreateStringValue(L""));request.Insert(L"scan",scan);
        if(argc==6)request.Insert(L"program",JsonValue::CreateStringValue(argv[5]));
        const auto result=saveborne::profile_launch_settings(argv[1],winrt::to_string(request.Stringify()));if(result.code){std::cout<<"Read-only launch proposal status "<<result.code<<".\n";return static_cast<int>(result.code);}
        const auto proposal=JsonObject::Parse(result.json).GetNamedObject(L"proposal");std::wcout<<L"Read-only proposal: "<<proposal.GetNamedString(L"state").c_str()<<L", candidates "<<proposal.GetNamedArray(L"candidates").Size()<<L", arguments "<<proposal.GetNamedArray(L"arguments").Size()<<L". No configuration, Steam, saves, backups or key writes.\n";
        return proposal.GetNamedString(L"state")==L"ready"?0:1;
    }catch(...){std::cerr<<"Read-only proposal check failed.\n";return 7;}
}
