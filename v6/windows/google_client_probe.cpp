#include "profile_jobs.h"
#include "profile_key.h"
#include "profile_store.h"
#include <iostream>
#include <chrono>
#include <fstream>
#include <set>
#include <map>
#include <algorithm>
#include <cwctype>
#include <stdexcept>
#include <roapi.h>
#include <shlobj.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
int verify_latest(const std::filesystem::path& profile,const std::string& client){
    using namespace winrt::Windows::Data::Json;
    const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;
    struct Apartment{~Apartment(){winrt::clear_factory_cache();RoUninitialize();}} apartment;
    try{
        struct Timing {std::chrono::steady_clock::time_point start;const char* operation;std::uint32_t last=0;};
        Timing timing{std::chrono::steady_clock::now(),"History"};
        const auto progress=+[](void* context,std::uint32_t stage,std::uint64_t,std::uint64_t)noexcept{
            try{auto& timing=*static_cast<Timing*>(context);if(stage==timing.last)return;timing.last=stage;
                const auto elapsed=std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now()-timing.start).count();
                std::cout<<timing.operation<<" stage "<<stage<<" at "<<elapsed<<" ms\n"<<std::flush;
            }catch(...){}
        };
        auto overview=saveborne::profile_cloud_overview(profile);if(overview.code){std::cout<<"Overview status "<<overview.code<<'\n';return 1;}
        JsonObject selected;for(const auto& item:JsonObject::Parse(overview.json).GetNamedArray(L"routes")){const auto row=item.GetObject();if(row.GetNamedBoolean(L"selected") && row.GetNamedBoolean(L"matches_current_key")){selected=row;break;}}
        if(!selected.HasKey(L"id")){std::cout<<"No selected current-key vault\n";return 1;}
        JsonObject refresh;refresh.Insert(L"action",JsonValue::CreateStringValue(L"refresh_history"));refresh.Insert(L"route_id",selected.GetNamedValue(L"id"));const auto history=saveborne::profile_cloud_job(profile,client,winrt::to_string(refresh.Stringify()),nullptr,progress,&timing);if(history.code){std::cout<<"History status "<<history.code<<'\n';return 1;}
        overview=saveborne::profile_cloud_overview(profile);if(overview.code)return 1;for(const auto& item:JsonObject::Parse(overview.json).GetNamedArray(L"routes")){const auto row=item.GetObject();if(row.GetNamedString(L"id")==selected.GetNamedString(L"id")){selected=row;break;}}
        winrt::hstring target;for(const auto& item:selected.GetNamedObject(L"vault").GetNamedArray(L"games")){const auto game=item.GetObject();if(!game.GetNamedBoolean(L"conflicting_versions")){target=game.GetNamedString(L"target_id");break;}}if(target.empty()){std::cout<<"No unambiguous backup candidate\n";return 1;}
        timing.operation="Download";timing.last=0;
        JsonObject download;download.Insert(L"action",JsonValue::CreateStringValue(L"download_game_snapshot"));download.Insert(L"route_id",selected.GetNamedValue(L"id"));download.Insert(L"target_id",JsonValue::CreateStringValue(target));const auto fetched=saveborne::profile_cloud_job(profile,client,winrt::to_string(download.Stringify()),nullptr,progress,&timing);if(fetched.code){std::cout<<"Authenticated download status "<<fetched.code<<'\n';return 1;}
        const auto snapshot=std::filesystem::path(std::wstring(JsonObject::Parse(fetched.json).GetNamedString(L"downloaded_snapshot")));
        const auto folder=[](REFKNOWNFOLDERID id){PWSTR path=nullptr;winrt::check_hresult(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&path));const std::wstring result(path);CoTaskMemFree(path);return result;};
        JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(folder(FOLDERID_Documents)));locations.Insert(L"roaming",JsonValue::CreateStringValue(folder(FOLDERID_RoamingAppData)));locations.Insert(L"local",JsonValue::CreateStringValue(folder(FOLDERID_LocalAppData)));JsonObject scan;scan.Insert(L"locations",locations);
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"preview"));request.Insert(L"snapshot",JsonValue::CreateStringValue(snapshot.wstring()));request.Insert(L"checksum",JsonValue::CreateStringValue((snapshot.parent_path()/L"snapshot.enc.sha256").wstring()));request.Insert(L"scan",scan);
        const auto preview=saveborne::recover_profile_snapshot(profile,winrt::to_string(request.Stringify()));if(preview.code){std::cout<<"Recovery preview status "<<preview.code<<'\n';return 1;}
        const auto rows=JsonObject::Parse(preview.json).GetNamedArray(L"rows");unsigned mapped=0;for(const auto& row:rows)if(row.GetObject().GetNamedBoolean(L"mapped"))++mapped;
        std::cout<<"Selected-vault history, encrypted download and recovery preview verified; "<<mapped<<'/'<<rows.Size()<<" targets mapped. No restore, cloud write, key change or save modification. Encrypted review copy retained privately.\n";return 0;
    }catch(...){std::cout<<"Read-only verification could not complete; no restore was requested.\n";return 1;}
}
static int audit_history(const wchar_t* profile,const std::string& client){
    const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;
    int status=1;
    try{
        using namespace winrt::Windows::Data::Json;const auto overview=saveborne::profile_cloud_overview(profile);
        if(overview.code)std::cout<<"Local history audit status "<<overview.code<<'\n';
        else for(const auto& item:JsonObject::Parse(overview.json).GetNamedArray(L"routes")){const auto row=item.GetObject();if(!row.GetNamedBoolean(L"selected") || !row.GetNamedBoolean(L"matches_current_key"))continue;
            JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"audit_history"));request.Insert(L"route_id",row.GetNamedValue(L"id"));
            const auto result=saveborne::profile_cloud_job(profile,client,winrt::to_string(request.Stringify()));std::cout<<"Read-only history audit status "<<result.code<<'\n';if(!result.code)std::wcout<<result.json<<L'\n';status=result.code?1:0;break;
        }
    }catch(...){std::cout<<"History audit unavailable\n";}
    winrt::clear_factory_cache();RoUninitialize();return status;
}
int audit_steam_bindings(const std::filesystem::path& profile,const std::filesystem::path& manifest,bool discover=false){
    using namespace winrt::Windows::Data::Json;
    const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;
    struct Apartment{~Apartment(){winrt::clear_factory_cache();RoUninitialize();}} apartment;
    try{
        std::ifstream input(manifest,std::ios::binary);std::vector<char> bytes(1024*1024+1);input.read(bytes.data(),static_cast<std::streamsize>(bytes.size()));const auto count=input.gcount();if(input.bad() || count<1 || count>1024*1024)return 2;
        const auto model=JsonObject::Parse(winrt::to_hstring(std::string(bytes.data(),static_cast<std::size_t>(count))));std::set<std::wstring> targets;std::map<std::wstring,std::uint32_t> expected;
        const auto add_target=[&](winrt::hstring const& id){if(id.empty() || id.size()>1024)throw std::runtime_error("Invalid target metadata");targets.emplace(id);};
        for(const auto& item:model.GetNamedArray(L"targets"))add_target(item.GetString());
        const auto bindings=model.GetNamedArray(L"steam_bindings");if(bindings.Size()>128)return 2;
        for(std::uint32_t index=0;index<bindings.Size();++index){const std::wstring id(bindings.GetStringAt(index));if(id.size()!=32 || id.find_first_not_of(L"0123456789abcdef")!=std::wstring::npos || !expected.emplace(id,index+1).second)return 2;}
        const auto settings_result=saveborne::profile_target_settings(profile,R"({"action":"read"})");if(settings_result.code)return static_cast<int>(settings_result.code);
        const auto settings=JsonObject::Parse(settings_result.json);const auto revision=settings.GetNamedObject(L"revision").Stringify();
        for(const auto* field:{L"enabled_targets",L"path_overrides",L"hidden_targets"})for(const auto& row:settings.GetNamedObject(field))add_target(row.Key());
        for(const auto& row:settings.GetNamedArray(L"custom_targets"))add_target(row.GetObject().GetNamedString(L"id"));
        const auto sessions=saveborne::profile_launch_settings(profile,R"({"action":"session_summary"})");
        if(!sessions.code)for(const auto& row:JsonObject::Parse(sessions.json).GetNamedArray(L"sessions"))for(const auto& target:row.GetObject().GetNamedArray(L"targets"))add_target(target.GetString());
        std::uint32_t discovered=0,roms=0;
        if(discover){
            // Use the non-indexed entry point: no catalog/network/presentation writes.
            saveborne::PinnedLocalDirectory pin;if(!pin.open(profile))return 22;
            saveborne::ProfileKey key;if(saveborne::load_profile_key(profile,key)!=saveborne::KeyStatus::ok)return 21;
            const auto folder=[](REFKNOWNFOLDERID id){PWSTR value=nullptr;winrt::check_hresult(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&value));const std::wstring path(value);CoTaskMemFree(value);return path;};
            JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(folder(FOLDERID_Documents)));locations.Insert(L"roaming",JsonValue::CreateStringValue(folder(FOLDERID_RoamingAppData)));locations.Insert(L"local",JsonValue::CreateStringValue(folder(FOLDERID_LocalAppData)));JsonObject scan;scan.Insert(L"locations",locations);
            const auto request=winrt::to_string(scan.Stringify());const auto parent=profile.wstring();std::vector<wchar_t> output(1048576,L'\0');
            const auto status=saveborne_profile_discover(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),output.data(),output.size());if(status)return static_cast<int>(status);
            for(const auto& value:JsonArray::Parse(output.data())){const auto row=value.GetObject();add_target(row.GetNamedString(L"id"));++discovered;if(row.GetNamedString(L"kind",L"")==L"ROM")++roms;}
        }
        if(targets.size()>512)return 2;
        // Metadata checks stay on local drive paths. UNC/device paths are not probed.
        const auto local_status=[](const std::filesystem::path& path,unsigned kind){try{const auto drive=path.root_name().wstring();if(!path.is_absolute() || drive.size()!=2 || drive[1]!=L':')return -1;const auto type=GetDriveTypeW(path.root_path().c_str());if(type==DRIVE_REMOTE || type==DRIVE_UNKNOWN)return -1;if(type==DRIVE_NO_ROOT_DIR)return 0;std::error_code error;const bool found=kind==1?std::filesystem::is_regular_file(path,error):kind==2?std::filesystem::is_directory(path,error):std::filesystem::exists(path,error);if(error && error!=std::errc::no_such_file_or_directory)return -1;return found?1:0;}catch(...){return -1;}};
        JsonArray checks;JsonObject failures;std::set<std::wstring> seen;
        for(const auto& target:targets){
            JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"read"));request.Insert(L"target_id",JsonValue::CreateStringValue(target));
            const auto result=saveborne::profile_launch_settings(profile,winrt::to_string(request.Stringify()));
            if(result.code){const auto field=std::to_wstring(result.code);failures.SetNamedValue(field,JsonValue::CreateNumberValue(failures.GetNamedNumber(field,0)+1));continue;}
            const auto value=JsonObject::Parse(result.json).GetNamedValue(L"binding");if(value.ValueType()!=JsonValueType::Object)continue;
            const auto binding=value.GetObject();const std::wstring id(binding.GetNamedString(L"id"));const auto candidate=expected.find(id);if(candidate==expected.end() || !seen.insert(id).second)continue;
            const std::filesystem::path executable(std::wstring(binding.GetNamedString(L"executable"))),directory(std::wstring(binding.GetNamedString(L"working_directory")));
            unsigned checked=0,missing=0,unchecked=0;const auto arguments=binding.GetNamedArray(L"arguments");
            for(const auto& argument:arguments){const std::wstring text(argument.GetString());if(text.empty() || text[0]==L'-')continue;auto path=std::filesystem::path(text);auto extension=path.extension().wstring();std::transform(extension.begin(),extension.end(),extension.begin(),[](wchar_t ch){return static_cast<wchar_t>(towlower(ch));});
                const bool game_file=extension==L".wua" || extension==L".wud" || extension==L".wux" || extension==L".rpx" || extension==L".iso" || extension==L".rvz" || extension==L".wbfs" || extension==L".gcm" || extension==L".nsp" || extension==L".xci" || extension==L".nro" || extension==L".exe" || extension==L".dol" || extension==L".elf";
                if(!path.is_absolute() && !game_file)continue;if(!path.is_absolute())path=(directory.empty()?executable.parent_path():directory)/path;
                const auto status=local_status(path,0);if(status<0)++unchecked;else{++checked;if(!status)++missing;}
            }
            JsonObject check;check.Insert(L"candidate_index",JsonValue::CreateNumberValue(candidate->second));check.Insert(L"program_status",JsonValue::CreateNumberValue(local_status(executable,1)));check.Insert(L"working_directory_status",JsonValue::CreateNumberValue(directory.empty()?-1:local_status(directory,2)));check.Insert(L"arguments_empty",JsonValue::CreateBooleanValue(arguments.Size()==0));check.Insert(L"file_arguments_checked",JsonValue::CreateNumberValue(checked));check.Insert(L"file_arguments_missing",JsonValue::CreateNumberValue(missing));check.Insert(L"file_arguments_unchecked",JsonValue::CreateNumberValue(unchecked));checks.Append(check);
        }
        const auto latest=saveborne::profile_target_settings(profile,R"({"action":"read"})");JsonObject report;report.Insert(L"candidate_bindings",JsonValue::CreateNumberValue(static_cast<double>(expected.size())));report.Insert(L"target_ids_checked",JsonValue::CreateNumberValue(static_cast<double>(targets.size())));report.Insert(L"matched_bindings",JsonValue::CreateNumberValue(static_cast<double>(seen.size())));report.Insert(L"unmatched_bindings",JsonValue::CreateNumberValue(static_cast<double>(expected.size()-seen.size())));report.Insert(L"discovery_requested",JsonValue::CreateBooleanValue(discover));report.Insert(L"discovered_rows",JsonValue::CreateNumberValue(discovered));report.Insert(L"rom_rows",JsonValue::CreateNumberValue(roms));report.Insert(L"session_read_status",JsonValue::CreateNumberValue(sessions.code));report.Insert(L"target_read_failures",failures);report.Insert(L"configuration_generation_unchanged",JsonValue::CreateBooleanValue(!latest.code && JsonObject::Parse(latest.json).GetNamedObject(L"revision").Stringify()==revision));report.Insert(L"checks",checks);
        std::cout<<winrt::to_string(report.Stringify())<<'\n';return 0;
    }catch(...){std::cout<<"Binding metadata audit unavailable; no private fields logged.\n";return 1;}
}
int audit_launch_proposal(const std::filesystem::path& profile,const std::filesystem::path& manifest,bool check_repair=false,bool review_sessions=false){
    using namespace winrt::Windows::Data::Json;
    const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;
    struct Apartment{~Apartment(){winrt::clear_factory_cache();RoUninitialize();}} apartment;
    try{
        if(check_repair){
            PWSTR local=nullptr;winrt::check_hresult(SHGetKnownFolderPath(FOLDERID_LocalAppData,KF_FLAG_DONT_VERIFY,nullptr,&local));const auto root=std::filesystem::path(local)/L"Saveborne"/L"Diagnostics";CoTaskMemFree(local);
            const auto leaf=profile.filename().wstring();if(_wcsicmp(profile.parent_path().c_str(),root.c_str()) || leaf.size()!=43 || !leaf.starts_with(L"CemuRepair-") || leaf.substr(11).find_first_not_of(L"0123456789abcdef")!=std::wstring::npos)return 2;
            std::ifstream marker(profile/L".saveborne-audit-copy",std::ios::binary);std::string value;std::getline(marker,value);if(!value.empty() && value.back()=='\r')value.pop_back();if(value!="Saveborne private metadata audit")return 2;
        }
        std::ifstream input(manifest,std::ios::binary);std::vector<char> bytes(65537);input.read(bytes.data(),static_cast<std::streamsize>(bytes.size()));const auto count=input.gcount();if(input.bad() || count<1 || count>65536)return 2;
        const auto model=JsonObject::Parse(winrt::to_hstring(std::string(bytes.data(),static_cast<std::size_t>(count))));const auto aliases=model.GetNamedArray(L"aliases");if(aliases.Size()<1 || aliases.Size()>8)return 2;
        JsonObject selected{nullptr},read_failures;
        for(const auto& item:aliases){auto row=item.GetObject();JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",row.GetNamedValue(L"target_id"));const auto current=saveborne::profile_launch_settings(profile,winrt::to_string(read.Stringify()));if(current.code){const auto code=std::to_wstring(current.code);read_failures.Insert(code,JsonValue::CreateNumberValue(read_failures.GetNamedNumber(code,0)+1));continue;}const auto binding=JsonObject::Parse(current.json).GetNamedValue(L"binding");if(binding.ValueType()==JsonValueType::Object && binding.GetObject().GetNamedString(L"id")==model.GetNamedString(L"binding_id")){selected=row;break;}}
        if(!selected){JsonObject report;report.Insert(L"matching_binding",JsonValue::CreateBooleanValue(false));report.Insert(L"read_failures",read_failures);std::cout<<winrt::to_string(report.Stringify())<<'\n';return check_repair?1:0;}
        std::uint32_t reviewed=0;
        if(review_sessions){
            if(!check_repair)return 2;JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",selected.GetNamedValue(L"target_id"));const auto current=saveborne::profile_launch_settings(profile,winrt::to_string(read.Stringify()));if(current.code)return 1;const auto state=JsonObject::Parse(current.json),prior=state.GetNamedObject(L"binding");if(prior.GetNamedString(L"id")!=model.GetNamedString(L"binding_id"))return 2;
            JsonArray ids;for(const auto& item:state.GetNamedArray(L"reviewable_sessions"))ids.Append(item.GetObject().GetNamedValue(L"id"));reviewed=ids.Size();if(!reviewed)return 2;
            // Match Save setup with unchanged fields. Call the settings worker directly
            // so this isolated check cannot notify a running desktop instance.
            JsonObject change;
            change.Insert(L"action",JsonValue::CreateStringValue(L"save"));
            change.Insert(L"target_id",selected.GetNamedValue(L"target_id"));
            change.Insert(L"expected_binding",prior.GetNamedValue(L"id"));
            change.Insert(L"expected_fingerprint",prior.GetNamedValue(L"fingerprint"));
            change.Insert(L"expected_policy",state.GetNamedValue(L"expected_policy"));
            for(const auto* field:{L"name",L"executable",L"arguments",L"working_directory",L"route_id",L"allow_offline",L"receive_before_play"})
                change.Insert(field,prior.GetNamedValue(field));
            change.Insert(L"hold_sessions",ids);
            const auto saved=saveborne::profile_launch_settings(profile,winrt::to_string(change.Stringify()));
            if(saved.code){std::cout<<"{\"save_status\":"<<saved.code<<"}\n";return 1;}
            const auto updated=JsonObject::Parse(saved.json);
            if(updated.GetNamedBoolean(L"session_active") || updated.GetNamedArray(L"reviewable_sessions").Size() ||
               updated.GetNamedObject(L"binding").Stringify()!=prior.Stringify() ||
               updated.GetNamedValue(L"expected_policy").Stringify()!=state.GetNamedValue(L"expected_policy").Stringify()){
                std::cout<<"{\"editor_preserved_setup\":false}\n";return 1;
            }
        }
        const auto folder=[](REFKNOWNFOLDERID id){PWSTR value=nullptr;winrt::check_hresult(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&value));const std::wstring path(value);CoTaskMemFree(value);return path;};
        JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(folder(FOLDERID_Documents)));locations.Insert(L"roaming",JsonValue::CreateStringValue(folder(FOLDERID_RoamingAppData)));locations.Insert(L"local",JsonValue::CreateStringValue(folder(FOLDERID_LocalAppData)));JsonObject scan;scan.Insert(L"locations",locations);
        JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"resolve"));request.Insert(L"scan",scan);for(const auto* field:{L"target_id",L"title_id",L"emulator",L"save_path"})request.Insert(field,selected.GetNamedValue(field));
        const auto result=saveborne::profile_launch_settings(profile,winrt::to_string(request.Stringify()));if(result.code){std::cout<<"{\"proposal_status\":"<<result.code<<"}\n";return 1;}
        const auto view=JsonObject::Parse(result.json),proposal=view.GetNamedObject(L"proposal"),binding=view.GetNamedObject(L"binding");JsonObject report;report.Insert(L"matching_binding",JsonValue::CreateBooleanValue(true));report.Insert(L"state",proposal.GetNamedValue(L"state"));report.Insert(L"candidate_count",JsonValue::CreateNumberValue(proposal.GetNamedArray(L"candidates").Size()));report.Insert(L"program_unchanged",JsonValue::CreateBooleanValue(proposal.GetNamedValue(L"executable").Stringify()==binding.GetNamedValue(L"executable").Stringify()));report.Insert(L"arguments_changed",JsonValue::CreateBooleanValue(proposal.GetNamedArray(L"arguments").Stringify()!=binding.GetNamedArray(L"arguments").Stringify()));
        report.Insert(L"session_active",JsonValue::CreateBooleanValue(view.GetNamedBoolean(L"session_active")));JsonObject phases;for(const auto& item:view.GetNamedArray(L"reviewable_sessions")){const auto phase=item.GetObject().GetNamedString(L"phase");phases.Insert(phase,JsonValue::CreateNumberValue(phases.GetNamedNumber(phase,0)+1));}report.Insert(L"reviewable_session_phases",phases);
        report.Insert(L"reviewed_sessions_in_copy",JsonValue::CreateNumberValue(reviewed));
        if(review_sessions)report.Insert(L"editor_preserved_setup",JsonValue::CreateBooleanValue(true));
        if(check_repair){
            if(proposal.GetNamedString(L"state")!=L"ready" || proposal.GetNamedArray(L"candidates").Size()!=1 || !report.GetNamedBoolean(L"program_unchanged"))return 2;
            auto expected=JsonArray::Parse(binding.GetNamedArray(L"arguments").Stringify());std::uint32_t slot=0,boot_count=0;for(std::uint32_t i=0;i<expected.Size();++i)if(expected.GetStringAt(i)==L"-g"){slot=i+1;++boot_count;}if(boot_count!=1 || slot>=expected.Size())return 2;expected.SetAt(slot,proposal.GetNamedArray(L"candidates").GetAt(0));
            saveborne::PinnedLocalDirectory pin;if(!pin.open(profile))return 22;saveborne::ProfileKey key;if(saveborne::load_profile_key(profile,key)!=saveborne::KeyStatus::ok)return 21;
            struct Calls{unsigned guards=0,starts=0,waits=0;} calls;
            const auto guard=+[](void* p,const wchar_t*,std::size_t,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t)->std::uint32_t{++static_cast<Calls*>(p)->guards;return 1;};
            const auto start=+[](void* p,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t,const wchar_t*,std::size_t)->std::uint32_t{++static_cast<Calls*>(p)->starts;return 1;};
            const auto wait=+[](void* p,std::int32_t*)->std::uint32_t{++static_cast<Calls*>(p)->waits;return 1;};
            const std::shared_ptr<void> cancel(saveborne_cloud_cancel_create(),[](void* p){saveborne_cloud_cancel_destroy(p);});if(!cancel)return 2;
            const auto parent=profile.wstring();const auto id=winrt::to_string(binding.GetNamedString(L"id"));const auto scan_bytes=winrt::to_string(scan.Stringify());std::vector<wchar_t> output(4096,L'\0');
            const auto status=saveborne_profile_launch_local_planned(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(id.data()),id.size(),reinterpret_cast<const std::uint8_t*>(scan_bytes.data()),scan_bytes.size(),cancel.get(),guard,start,wait,&calls,output.data(),output.size());
            JsonObject read;read.Insert(L"action",JsonValue::CreateStringValue(L"read"));read.Insert(L"target_id",selected.GetNamedValue(L"target_id"));const auto after=saveborne::profile_launch_settings(profile,winrt::to_string(read.Stringify()));if(after.code)return 1;const auto latest=JsonObject::Parse(after.json);auto previous=JsonObject::Parse(binding.Stringify()),next=latest.GetNamedObject(L"binding");
            const bool repaired=next.GetNamedArray(L"arguments").Stringify()==expected.Stringify(),policy=latest.GetNamedValue(L"expected_policy").Stringify()==view.GetNamedValue(L"expected_policy").Stringify();for(const auto* field:{L"arguments",L"fingerprint"}){previous.Remove(field);next.Remove(field);}const bool retained=previous.Stringify()==next.Stringify();
            report.Insert(L"planned_entry_status",JsonValue::CreateNumberValue(status));report.Insert(L"guard_callbacks",JsonValue::CreateNumberValue(calls.guards));report.Insert(L"start_callbacks",JsonValue::CreateNumberValue(calls.starts));report.Insert(L"wait_callbacks",JsonValue::CreateNumberValue(calls.waits));report.Insert(L"only_boot_argument_repaired",JsonValue::CreateBooleanValue(repaired));report.Insert(L"other_binding_fields_preserved",JsonValue::CreateBooleanValue(retained));report.Insert(L"source_policy_unchanged",JsonValue::CreateBooleanValue(policy));
            std::cout<<winrt::to_string(report.Stringify())<<'\n';return status==80 && repaired && retained && policy && !calls.guards && !calls.starts && !calls.waits?0:1;
        }
        std::cout<<winrt::to_string(report.Stringify())<<'\n';return 0;
    }catch(...){std::cout<<"Launch proposal audit unavailable; no private fields logged.\n";return 1;}
}
int wmain(int argc,wchar_t** argv){
    if(argc==4 && std::wstring_view(argv[2])==L"--resolve-audit")return audit_launch_proposal(argv[1],argv[3]);
    if(argc==4 && std::wstring_view(argv[2])==L"--repair-clone-audit")return audit_launch_proposal(argv[1],argv[3],true);
    if(argc==4 && std::wstring_view(argv[2])==L"--review-repair-clone-audit")return audit_launch_proposal(argv[1],argv[3],true,true);
    if(argc==4 && std::wstring_view(argv[2])==L"--binding-audit")return audit_steam_bindings(argv[1],argv[3]);
    if(argc==4 && std::wstring_view(argv[2])==L"--binding-discovery-audit")return audit_steam_bindings(argv[1],argv[3],true);
    if(argc==3 && std::wstring_view(argv[2])==L"--launch-status-history"){
        const auto result=saveborne::profile_launch_settings(argv[1],R"({"action":"status_history"})");
        if(result.code){std::cout<<"Retained status inspection "<<result.code<<'\n';return 1;}
        std::wcout<<result.json<<'\n';return 0;
    }
    if(argc==3 && std::wstring_view(argv[2])==L"--launch-status"){
        const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;int status=1;
        try{const auto result=saveborne::profile_cloud_overview(argv[1]);if(result.code)std::cout<<"Overview status "<<result.code<<'\n';else{const auto rows=winrt::Windows::Data::Json::JsonObject::Parse(result.json).GetNamedArray(L"launch_status");unsigned index=0;for(const auto& item:rows){const auto row=item.GetObject();std::cout<<"Launch status "<<++index<<": stage "<<row.GetNamedNumber(L"stage")<<", code "<<row.GetNamedNumber(L"code")<<", sequence "<<row.GetNamedNumber(L"sequence")<<'\n';}status=0;}}catch(...){std::cout<<"Launch status unavailable\n";}winrt::clear_factory_cache();RoUninitialize();return status;
    }
    if(argc==3 && std::wstring_view(argv[2])==L"--discover-summary"){
        const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;int status=1;
        try{using namespace winrt::Windows::Data::Json;const auto folder=[](REFKNOWNFOLDERID id){PWSTR value=nullptr;winrt::check_hresult(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&value));const std::wstring path(value);CoTaskMemFree(value);return path;};JsonObject locations;locations.Insert(L"documents",JsonValue::CreateStringValue(folder(FOLDERID_Documents)));locations.Insert(L"roaming",JsonValue::CreateStringValue(folder(FOLDERID_RoamingAppData)));locations.Insert(L"local",JsonValue::CreateStringValue(folder(FOLDERID_LocalAppData)));JsonObject scan;scan.Insert(L"locations",locations);const auto result=saveborne::discover_profile_saves(argv[1],winrt::to_string(scan.Stringify()));if(result.code)std::cout<<"Discovery status "<<result.code<<'\n';else{unsigned matched=0,system_titles=0,sram=0;for(const auto& item:JsonArray::Parse(result.json)){const auto row=item.GetObject();const auto title=row.GetNamedString(L"title_id",L"");const std::wstring id(row.GetNamedString(L"id")),category=std::wstring(title).substr(0,8);if((id.starts_with(L"dolphin-wii:") || id.starts_with(L"primehack:")) && (category==L"00000001" || category==L"00010002" || category==L"00010008"))++system_titles;if(CompareStringOrdinal(id.c_str(),-1,L"dolphin-gc:SRAM.raw",-1,TRUE)==CSTR_EQUAL)++sram;if(title==L"0100152000022000" || title==L"0400486024DEC000"){++matched;std::cout<<winrt::to_string(title)<<": "<<winrt::to_string(row.GetNamedString(L"name"))<<"; enabled="<<row.GetNamedBoolean(L"enabled")<<'\n';}}std::cout<<"Known requested titles discovered: "<<matched<<". Dolphin system-title entries: "<<system_titles<<"; root SRAM entries: "<<sram<<". No save data, backup or key changed.\n";status=0;}}catch(...){std::cout<<"Discovery summary unavailable\n";}
        winrt::clear_factory_cache();RoUninitialize();return status;
    }
    if(argc==3 && std::wstring_view(argv[2])==L"--session-state"){
        const auto init=RoInitialize(RO_INIT_MULTITHREADED);if(FAILED(init))return 3;
        int status=1;
        try{const auto result=saveborne::profile_launch_settings(argv[1],R"({"action":"session_summary"})");if(result.code)std::cout<<"Session summary status "<<result.code<<'\n';else{const auto rows=winrt::Windows::Data::Json::JsonObject::Parse(result.json).GetNamedArray(L"sessions");unsigned index=0;for(const auto& item:rows){const auto row=item.GetObject();std::wcout<<L"Session "<<++index<<L": "<<row.GetNamedString(L"phase").c_str()<<L'\n';}status=0;}}catch(...){std::cout<<"Session state unavailable\n";}
        winrt::clear_factory_cache();RoUninitialize();return status;
    }
    if(argc!=2 && argc!=3 && !(argc==4 && (std::wstring_view(argv[3])==L"--history-audit" || std::wstring_view(argv[3])==L"--storage" || std::wstring_view(argv[3])==L"--vault-storage" || std::wstring_view(argv[3])==L"--verify-latest")))return 2;
    const auto registration=saveborne::read_google_application_registration(argv[1]);
    if(registration->code){std::cout<<"Desktop-client validation status "<<registration->code<<'\n';return 1;}
    if(argc==4 && std::wstring_view(argv[3])==L"--history-audit")return audit_history(argv[2],registration->json);
    if(argc==4 && std::wstring_view(argv[3])==L"--verify-latest")return verify_latest(argv[2],registration->json);
    if(argc>=3){
        const auto overview=saveborne::profile_cloud_overview(argv[2]);
        if(overview.code){std::cout<<"Local overview status "<<overview.code<<'\n';return 1;}
        const auto selected=overview.json.find(L"\"selected\":true");if(selected==std::wstring::npos){std::cout<<"No selected Saveborne route\n";return 1;}
        const auto at=overview.json.rfind(L"\"id\":\"",selected);if(at==std::wstring::npos)return 2;
        const auto id=overview.json.substr(at+6,32);std::string route;for(auto c:id){if(!((c>=L'0'&&c<=L'9')||(c>=L'a'&&c<=L'f')))return 2;route+=static_cast<char>(c);}
        if(id.size()!=32 || overview.json[at+38]!=L'\"')return 2;
        std::string request="{\"action\":\"refresh_history\",\"route_id\":\""+route+"\"}";
        if(argc==4 && std::wstring_view(argv[3])==L"--storage"){const std::wstring marker=L"\"account_identity\":\"";const auto begin=overview.json.rfind(marker,selected);if(begin==std::wstring::npos)return 2;const auto value_at=begin+marker.size();const auto end=overview.json.find(L'\"',value_at);if(end==std::wstring::npos)return 2;std::string account;for(auto c:overview.json.substr(value_at,end-value_at)){if(!((c>=L'0'&&c<=L'9')||(c>=L'a'&&c<=L'z')||(c>=L'A'&&c<=L'Z')||c==L'_'||c==L'-'))return 2;account+=static_cast<char>(c);}request="{\"action\":\"google_setup\",\"account_identity\":\""+account+"\",\"operation\":{\"action\":\"read_storage\"}}";}
        if(argc==4 && std::wstring_view(argv[3])==L"--vault-storage")request="{\"action\":\"read_vault_storage\",\"route_id\":\""+route+"\"}";
        const auto result=saveborne::profile_cloud_job(argv[2],registration->json,request);
        std::cout<<"Read-only cloud diagnostic status "<<result.code<<". No secrets printed; no cloud writes or save changes.\n";return result.code?1:0;
    }
    std::cout<<"Desktop-client configuration is valid. No values printed, network request, browser or account sign-in.\n";
    return 0;
}
