#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <bcrypt.h>
#include "profile_jobs.h"
#include "profile_store.h"
#include "snapshot_core.h"
#include "location_inventory.h"
#include "launcher_job.h"
#include <memory>
#include <iterator>
#include <string_view>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <vector>
#include <source_location>
#include <array>
#include <thread>
namespace fs=std::filesystem;
void require(bool condition,std::source_location where=std::source_location::current()) {
    if(!condition) {std::cerr << "Job assertion line " << where.line() << ".\n";throw std::runtime_error("Native job regression failed");}
}
struct Fixture {
    fs::path root;
    bool keep=false;
    Fixture() {
        unsigned char nonce[16]{};require(BCryptGenRandom(nullptr,nonce,sizeof(nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);
        std::wstring name=L"saveborne-job-test-";for(auto b:nonce){name+=L"0123456789abcdef"[b>>4];name+=L"0123456789abcdef"[b&15];}
        root=fs::temp_directory_path()/name;require(fs::create_directory(root));require(fs::create_directory(root/L"Saves"));
    }
    ~Fixture() {
        if(keep) return;
        const auto expected=fs::canonical(fs::temp_directory_path())/root.filename();
        if(fs::canonical(root)!=expected || !root.filename().wstring().starts_with(L"saveborne-job-test-")) std::terminate();
        fs::remove_all(root);
    }
};
std::vector<char> read(const fs::path& path) {std::ifstream file(path,std::ios::binary);require(file.good());return {std::istreambuf_iterator<char>(file),std::istreambuf_iterator<char>()};}
std::string quote(const fs::path& path) {
    const auto text=path.wstring();const auto size=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,text.data(),static_cast<int>(text.size()),nullptr,0,nullptr,nullptr);
    require(size>0);std::string utf8(static_cast<std::size_t>(size),0);require(WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,text.data(),static_cast<int>(text.size()),utf8.data(),size,nullptr,nullptr)==size);
    std::string result="\"";for(auto c:utf8) {if(c=='\\' || c=='\"') result+='\\';result+=c;}return result+'\"';
}
std::wstring snapshot_id(const std::wstring& json) {
    const auto start=json.find(L"\"id\":\"");require(start!=std::wstring::npos);const auto begin=start+6;
    const auto end=json.find(L'"',begin);require(end!=std::wstring::npos);return json.substr(begin,end-begin);
}
std::wstring field(const std::wstring& json,const std::wstring& name) {
    const auto key=L"\""+name+L"\":\"";const auto start=json.find(key);require(start!=std::wstring::npos);
    const auto begin=start+key.size();const auto end=json.find(L'"',begin);require(end!=std::wstring::npos);return json.substr(begin,end-begin);
}
int main(int argc,char** argv) {
    try {
        if(argc==2 && std::string(argv[1])=="--presentation-only") {
            Fixture fixture;const auto profile=fixture.root/L"Profile";
            require(saveborne::create_profile(profile).code==0);
            const auto key=read(profile/L"profile-key.dpapi");
            const auto lock=CreateFileW((profile/L"saveborne-config-v1"/L"profile.lock").c_str(),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
            require(lock!=INVALID_HANDLE_VALUE);OVERLAPPED overlap{};
            require(LockFileEx(lock,LOCKFILE_EXCLUSIVE_LOCK,0,MAXDWORD,MAXDWORD,&overlap)!=FALSE);
            std::thread release([lock]{Sleep(60);OVERLAPPED state{};UnlockFileEx(lock,0,MAXDWORD,MAXDWORD,&state);CloseHandle(lock);});
            const auto edited=saveborne::profile_presentation_edit(profile,R"({"operation":"rename","id":"mgba:other-game","name":"My other game"})");
            release.join();require(edited.code==0);
            const auto retry_lock=CreateFileW((profile/L"saveborne-config-v1"/L"profile.lock").c_str(),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
            require(retry_lock!=INVALID_HANDLE_VALUE);OVERLAPPED again{};require(LockFileEx(retry_lock,LOCKFILE_EXCLUSIVE_LOCK,0,MAXDWORD,MAXDWORD,&again)!=FALSE);
            std::thread release_read([retry_lock]{Sleep(60);OVERLAPPED state{};UnlockFileEx(retry_lock,0,MAXDWORD,MAXDWORD,&state);CloseHandle(retry_lock);});
            const auto launch_view=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"mgba:other-game"})");release_read.join();require(launch_view.code==0);
            const auto labels=saveborne::profile_media(profile,R"({"action":"labels","ids":["mgba:other-game"]})");
            require(labels.code==0 && labels.json.find(L"My other game")!=std::wstring::npos);
            const auto before=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");require(before.code==0);
            require(saveborne::profile_presentation_edit(profile,R"({"operation":"enabled","id":"mgba:other-game","enabled":false})").code==1);
            const auto after=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");require(after.code==0 && after.json==before.json);
            require(read(profile/L"profile-key.dpapi")==key);
            std::cout<<"Presentation edit survived transient profile contention, persisted its name and refused source-policy edits. No windows or games opened.\n";return 0;
        }
        if(argc>1 && std::string(argv[1])=="--executor-fixture") {
            require(argc==3 && std::string(argv[2])=="private fixture & no shell");std::ofstream marker("executed.marker",std::ios::binary);marker<<"synthetic child executed";return 7;
        }
        if(argc>1 && std::string(argv[1])=="--capture-fixture") {
            require(argc==3 && std::string(argv[2])=="synthetic-private-launch-argument");
            std::ofstream save("game-progress.sav",std::ios::binary);save<<"synthetic progress after playing";save.close();require(save.good());return 0;
        }
        Fixture fixture;const auto source=fixture.root/L"Saves"/L"slot.sav";const auto legacy=fixture.root/L"legacy.json";const auto profile=fixture.root/L"Profile";
        {
        const auto opaque=std::wstring(32,L'a');const std::array<std::wstring,2> valid={L"--launch-id",opaque};
        require(saveborne::parse_launch_arguments(valid)==std::optional<std::string>(std::string(32,'a')));
        for(const auto& args:std::vector<std::vector<std::wstring>> {{},{L"--launch-id"},{L"--game-id",opaque},{L"--launch-id",L"../Game.exe"},{L"--launch-id",std::wstring(31,L'a')},{L"--launch-id",std::wstring(32,L'g')},{L"--launch-id",opaque,L"--profile",L"elsewhere"},{L"--launch-id",opaque,L"--allow-offline"}}) require(!saveborne::parse_launch_arguments(args));
        const auto missing=fixture.root/L"MissingHelperProfile";const auto held=saveborne::run_local_launcher_job(missing,std::string(32,'a'),"{}",L"Synthetic PC");require(held.code!=0 && !held.game_observed && !fs::exists(missing));
        }
        {std::ofstream file(source,std::ios::binary);file << "synthetic original save";}
        const auto recovery=std::string(64,'0');
        const auto config=std::string("{\"config_version\":4,\"cloud\":{\"recovery_key\":\"")+recovery+"\"},\"custom_targets\":[{\"id\":\"custom:fixture\",\"name\":\"Synthetic save\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"path\":"+quote(source)+"}],\"saveborne_process_bindings\":{\"custom:fixture\":[\"SaveborneSyntheticFixtureNoGame.exe\"]}}";
        {std::ofstream file(legacy,std::ios::binary);file << config;}
        const auto before=read(source),legacy_before=read(legacy);
        require(saveborne::import_profile(legacy,profile).code==0);
        const auto key_before=read(profile/L"profile-key.dpapi");
        const auto request=std::string("{\"source\":{\"id\":\"custom:fixture\",\"name\":\"Synthetic save\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"enabled\":true,\"path\":")+quote(source)+"},\"created_at\":\"2026-12-02T18:00:00Z\",\"device\":\"Synthetic test PC\"}";
        const auto first=saveborne::backup_profile_save(profile,request);require(first.code==0);
        const auto first_id=snapshot_id(first.json);const auto encrypted=profile/L"Backups"/L"snapshots"/first_id/L"snapshot.enc";
        const auto encrypted_before=read(encrypted);require(!encrypted_before.empty());
        const auto second=saveborne::backup_profile_save(profile,request);require(second.code==0);require(snapshot_id(second.json)!=first_id);
        require(read(encrypted)==encrypted_before);require(read(source)==before);require(read(legacy)==legacy_before);require(read(profile/L"profile-key.dpapi")==key_before);
        require(saveborne::import_profile(legacy,profile).code==5);
        const auto peer=saveborne::profile_peer_job(profile,"{\"action\":\"summary\"}");
        require(peer.code==0 && peer.json.find(L"\"paired\":false")!=std::wstring::npos);
        require(peer.json.find(L"token")==std::wstring::npos && peer.json.find(L"recovery_key")==std::wstring::npos);
        require(saveborne::profile_peer_job(profile,"{\"action\":\"check\",\"allow_legacy_lan\":false}").code==32);
        const auto history=saveborne::profile_backup_history(profile);require(history.code==0);
        require(history.json.find(first_id)!=std::wstring::npos && history.json.find(snapshot_id(second.json))!=std::wstring::npos);
        require(history.json.find(std::wstring(64,L'0'))==std::wstring::npos);
        if(argc==2 && std::string(argv[1])=="--game-history"){
            const auto page=saveborne::profile_game_history(profile,L"custom:fixture",0);
            require(page.code==0 && page.json.find(first_id)!=std::wstring::npos && page.json.find(snapshot_id(second.json))!=std::wstring::npos);
            require(page.json.find(L"\"total\":2")!=std::wstring::npos && page.json.find(L"\"locations\":1")!=std::wstring::npos);
            require(page.json.find(L"content_signature")==std::wstring::npos && page.json.find(L"Synthetic test PC")!=std::wstring::npos);
            for(const auto& empty:{saveborne::profile_game_history(profile,L"custom:other",0),saveborne::profile_game_history(profile,L"custom:fixture",50)})
                require(empty.code==0 && empty.json.find(L"\"snapshots\":[]")!=std::wstring::npos);
            require(saveborne::profile_game_history(profile,L"",0).code==1);
            require(read(encrypted)==encrypted_before && read(source)==before);
            const auto compare=[&](const std::wstring& id){
                return saveborne::backup_profile_save(profile,request.substr(0,request.size()-1)+",\"reuse_snapshot\":\""+fs::path(id).string()+"\"}");
            };
            const auto unchanged=compare(first_id);
            require(unchanged.code==0 && snapshot_id(unchanged.json)==first_id);
            require(saveborne::profile_game_history(profile,L"custom:fixture",0).json.find(L"\"total\":2")!=std::wstring::npos);
            const auto second_id=snapshot_id(second.json);
            const auto damaged=profile/L"Backups"/L"snapshots"/second_id/L"snapshot.enc";
            {std::fstream file(damaged,std::ios::in|std::ios::out|std::ios::binary);char c{};file.get(c);file.seekp(0);file.put(static_cast<char>(c^1));require(file.good());}
            const auto fresh=compare(second_id);
            require(fresh.code==0 && snapshot_id(fresh.json)!=second_id && snapshot_id(fresh.json)!=first_id);
            require(read(encrypted)==encrypted_before && read(source)==before);
            std::cout<<"SmartSync reused only authenticated unchanged backup.\n";
            std::cout<<"Game history kept distinct same-time snapshots, excluded unrelated games and preserved save bytes.\n";return 0;
        }
        const auto bad_source=fixture.root/L"Saves"/L"different.sav";{std::ofstream file(bad_source);file << "other";}
        auto wrong=request;const auto position=wrong.find(quote(source));require(position!=std::string::npos);wrong.replace(position,quote(source).size(),quote(bad_source));
        require(saveborne::backup_profile_save(profile,wrong).code==10);
        for(const auto* held:{"xemu:hdd","xenia:content","quiver:game"}) {
            auto opt_in=request;const auto id=opt_in.find("custom:fixture");require(id!=std::string::npos);
            opt_in.replace(id,std::string("custom:fixture").size(),held);
            require(saveborne::backup_profile_save(profile,opt_in).code==10);
        }
        const auto scan=std::string("{\"locations\":{\"documents\":")+quote(fixture.root/L"Empty"/L"Documents")+
            ",\"roaming\":"+quote(fixture.root/L"Empty"/L"Roaming")+",\"local\":"+quote(fixture.root/L"Empty"/L"Local")+"},\"config\":"+quote(legacy)+"}";
        const auto moved=fixture.root/L"legacy-moved.json";fs::rename(legacy,moved);
        require(saveborne::compare_profile_saves(profile,std::string("{\"scan\":")+scan+",\"allow_legacy_lan\":false}").code==32);
        const auto reopened=saveborne::discover_profile_saves(profile,scan);
        fs::rename(moved,legacy);
        require(reopened.code==0 && reopened.json.find(L"custom:fixture")!=std::wstring::npos);
        require(reopened.catalog_code==0 && reopened.json.find(L"instance-v1:")!=std::wstring::npos);
        require(fs::exists(profile/L"Catalog-v1"/L"games.db"));
        const auto indexed_again=saveborne::discover_profile_saves(profile,scan);
        require(indexed_again.code==0 && indexed_again.catalog_code==0 && indexed_again.json==reopened.json);
        require(read(source)==before && read(profile/L"profile-key.dpapi")==key_before);
        {
            const auto mlc=fixture.root/L"TitleCatalog"/L"mlc01";
            const auto title_save=mlc/L"usr"/L"save"/L"00050000"/L"12345678"/L"user";
            fs::create_directories(title_save);
            {std::ofstream file(title_save/L"synthetic.bin");file << "Synthetic title save; retain";}
            const auto contents=read(title_save/L"synthetic.bin");
            const auto title_scan=std::string("{\"locations\":{\"documents\":")+quote(fixture.root/L"Empty"/L"Documents")+
                ",\"roaming\":"+quote(fixture.root/L"Empty"/L"Roaming")+",\"local\":"+quote(fixture.root/L"Empty"/L"Local")+
                ",\"selected\":{\"cemu\":["+quote(mlc)+"]}}}";
            const auto titles=saveborne::discover_profile_saves(profile,title_scan);
            require(titles.code==0 && titles.catalog_code==0 && titles.json.find(L"cemu:0005000012345678")!=std::wstring::npos);
            require(titles.json.find(L"game-v1:")!=std::wstring::npos && titles.json.find(L"nintendo-title")!=std::wstring::npos);
            require(saveborne::discover_profile_saves(profile,title_scan).json==titles.json);
            require(read(title_save/L"synthetic.bin")==contents && read(profile/L"profile-key.dpapi")==key_before);
        }
        {
            const auto fallback=fixture.root/L"CatalogFallbackProfile";
            require(saveborne::import_profile(legacy,fallback).code==0);
            require(saveborne::discover_profile_saves(fallback,scan).catalog_code==0);
            const auto catalog=fallback/L"Catalog-v1"/L"games.db";
            {std::ofstream file(catalog,std::ios::binary|std::ios::trunc);file << "Synthetic damaged catalog; retain";}
            const auto damaged=read(catalog),protected_key=read(fallback/L"profile-key.dpapi");
            const auto held=saveborne::discover_profile_saves(fallback,scan);
            require(held.code==0 && held.catalog_code!=0 && held.json.find(L"custom:fixture")!=std::wstring::npos);
            require(held.json.find(L"catalog_instance_id")==std::wstring::npos);
            require(read(catalog)==damaged && read(source)==before && read(fallback/L"profile-key.dpapi")==protected_key);
        }
        {
        const auto edited_profile=fixture.root/L"TargetSettingsProfile";require(saveborne::import_profile(legacy,edited_profile).code==0);
        const auto profile_key=read(edited_profile/L"profile-key.dpapi");
        const auto settings=saveborne::profile_target_settings(edited_profile,"{\"action\":\"read\"}");require(settings.code==0);
        require(settings.json.find(L"recovery_key")==std::wstring::npos && settings.json.find(std::wstring(64,L'0'))==std::wstring::npos);
        const auto revision_of=[](const std::wstring& json) {
            const auto marker=json.find(L"\"revision\":");require(marker!=std::wstring::npos);
            const auto begin=json.find(L'{',marker),end=json.find(L'}',begin);require(begin!=std::wstring::npos && end!=std::wstring::npos);
            const auto wide=json.substr(begin,end-begin+1);std::string ascii;for(const auto ch:wide) {require(ch<=127);ascii.push_back(static_cast<char>(ch));}return ascii;
        };
        const auto original_revision=revision_of(settings.json);
        const auto disabled=std::string("{\"action\":\"edit\",\"expected_revision\":")+original_revision+",\"change\":{\"operation\":\"enabled\",\"id\":\"custom:fixture\",\"enabled\":false}}";
        require(saveborne::profile_target_settings(edited_profile,disabled).code==0);
        require(saveborne::backup_profile_save(edited_profile,request).code==10);
        require(saveborne::profile_target_settings(edited_profile,disabled).code==5);
        const auto now=saveborne::profile_target_settings(edited_profile,"{\"action\":\"read\"}");require(now.code==0);
        const auto changed_revision=revision_of(now.json);require(changed_revision!=original_revision);
        const auto override_edit=std::string("{\"action\":\"edit\",\"expected_revision\":")+changed_revision+",\"change\":{\"operation\":\"path_override\",\"id\":\"custom:fixture\",\"kind\":\"FILE\",\"path\":"+quote(bad_source)+"}}";
        require(saveborne::profile_target_settings(edited_profile,override_edit).code==0);
        const auto after_override=saveborne::profile_target_settings(edited_profile,"{\"action\":\"read\"}");require(after_override.code==0);
        const auto override_revision=revision_of(after_override.json);
        const auto forbidden=std::string("{\"action\":\"edit\",\"expected_revision\":")+override_revision+",\"change\":{\"operation\":\"path_override\",\"id\":\"custom:fixture\",\"kind\":\"FILE\",\"path\":"+quote(edited_profile/L"future.sav")+"}}";
        require(saveborne::profile_target_settings(edited_profile,forbidden).code==91);
        require(saveborne::profile_target_settings(edited_profile,R"({"action":"read","home":"C:\\untrusted"})").code==90);
        const auto restore_edit=std::string("{\"action\":\"edit\",\"expected_revision\":")+override_revision+",\"change\":{\"operation\":\"batch\",\"changes\":[{\"operation\":\"enabled\",\"id\":\"custom:fixture\",\"enabled\":true},{\"operation\":\"path_override\",\"id\":\"custom:fixture\",\"kind\":\"FILE\",\"path\":null},{\"operation\":\"cemu_system_titles\",\"visible\":true}]}}";
        require(saveborne::profile_target_settings(edited_profile,restore_edit).code==0);
        const auto apply_change=[&](const std::string& change) {
            const auto view=saveborne::profile_target_settings(edited_profile,"{\"action\":\"read\"}");require(view.code==0);
            return saveborne::profile_target_settings(edited_profile,std::string("{\"action\":\"edit\",\"expected_revision\":")+revision_of(view.json)+",\"change\":"+change+"}");
        };
        const auto add_custom=std::string(R"({"operation":"save_custom","id":null,"name":"Second Save","emulator":"Fixture Engine","kind":"FILE","path":)")+quote(bad_source)+R"(,"title_id":""})";
        require(apply_change(add_custom).code==0);require(apply_change(add_custom).code==92);
        const auto rename_custom=std::string(R"({"operation":"save_custom","id":"custom:fixture-engine:second-save","name":"Renamed Save","emulator":"Synthetic Recomp","kind":"FILE","path":)")+quote(bad_source)+R"(,"title_id":"TITLE"})";
        require(apply_change(rename_custom).code==0);
        const auto renamed=saveborne::discover_profile_saves(edited_profile,scan);require(renamed.code==0 && renamed.json.find(L"custom:fixture-engine:second-save")!=std::wstring::npos && renamed.json.find(L"Renamed Save")!=std::wstring::npos);
        require(apply_change(R"({"operation":"remove_custom","id":"custom:fixture-engine:second-save"})").code==0);
        require(fs::exists(bad_source));
        const auto discovered=saveborne::discover_profile_saves(edited_profile,scan);require(discovered.code==0 && discovered.json.find(L"custom:fixture")!=std::wstring::npos);
        require(saveborne::backup_profile_save(edited_profile,request).code==0);
        require(read(source)==before && read(legacy)==legacy_before && read(encrypted)==encrypted_before && read(edited_profile/L"profile-key.dpapi")==profile_key);
        {
        const auto quiver=fixture.root/L"UnusualDrive"/L"QuiverData";const auto quiver_save=quiver/L"apps"/L"Port"/L"saves";
        struct EnvironmentRestore {
            const wchar_t* name;std::wstring old;bool existed=false;
            explicit EnvironmentRestore(const wchar_t* setting):name(setting) {old.resize(32768);const auto length=GetEnvironmentVariableW(name,old.data(),static_cast<DWORD>(old.size()));require(length<old.size());existed=length>0;old.resize(length);}
            ~EnvironmentRestore(){SetEnvironmentVariableW(name,existed?old.c_str():nullptr);}
        } restore_quiver(L"QUIVER_DATA"),restore_legacy(L"QUIVER_V3_DATA");
        require(SetEnvironmentVariableW(L"QUIVER_DATA",quiver.c_str()) && SetEnvironmentVariableW(L"QUIVER_V3_DATA",quiver.c_str()));
        const auto environment_roots=saveborne::quiver_data_roots();require(environment_roots.size()==1 && environment_roots[0]==quiver.wstring());
        require(fs::create_directories(quiver_save));const auto slot=quiver_save/L"slot.sav";
        {std::ofstream file(slot);file<<"synthetic Quiver progress";}
        {std::ofstream file(quiver/L"library.json");file<<"[]";}
        {std::ofstream file(quiver/L"installs.json");file<<R"({"catalog:port":{"folder":"Port"}})";}
        const auto slot_before=read(slot);const auto installs_before=read(quiver/L"installs.json");
        const auto roots=std::string("[")+quote(quiver)+"]";void* raw_search=nullptr;
        require(saveborne_location_search_create(reinterpret_cast<const std::uint8_t*>(roots.data()),roots.size(),&raw_search)==0 && raw_search);
        const std::unique_ptr<void,decltype(&saveborne_location_search_destroy)> search(raw_search,saveborne_location_search_destroy);
        std::vector<wchar_t> hint(65536);require(saveborne_location_search_step(search.get(),1,hint.data(),hint.size())==0);
        require(std::wstring(hint.data()).find(L"quiver-library")!=std::wstring::npos);
        const auto quiver_profile=fixture.root/L"QuiverProfile";require(saveborne::create_profile(quiver_profile).code==0);const auto key_bytes=read(quiver_profile/L"profile-key.dpapi");
        const auto quiver_scan=std::string("{\"locations\":{\"documents\":")+quote(fixture.root/L"EmptyDocs")+",\"roaming\":"+quote(fixture.root/L"EmptyRoaming")+",\"local\":"+quote(fixture.root/L"EmptyLocal")+",\"selected\":{\"discovered-quiver\":["+quote(quiver)+"]}}}";
        HANDLE blocked=CreateFileW(slot.c_str(),GENERIC_READ,0,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);require(blocked!=INVALID_HANDLE_VALUE);
        const auto detected=saveborne::discover_profile_saves(quiver_profile,quiver_scan);CloseHandle(blocked);
        require(detected.code==0 && detected.json.find(L"quiver:port")!=std::wstring::npos && detected.json.find(L"\"enabled\":false")!=std::wstring::npos);
        const auto quiver_request=std::string(R"({"source":{"id":"quiver:port","name":"Port","emulator":"Quiver","kind":"DIR","enabled":true,"path":)")+quote(quiver_save)+R"(},"created_at":"2026-12-03T19:00:00Z","device":"Synthetic PC"})";
        require(saveborne::backup_profile_save(quiver_profile,quiver_request).code==10);
        const auto view=saveborne::profile_target_settings(quiver_profile,R"({"action":"read"})");require(view.code==0);
        const auto enable=std::string(R"({"action":"edit","expected_revision":)")+revision_of(view.json)+R"(,"change":{"operation":"enabled","id":"quiver:port","enabled":true}})";
        require(saveborne::profile_target_settings(quiver_profile,enable).code==0);
        require(saveborne::backup_profile_save(quiver_profile,quiver_request).code==12);
        const auto closed_game=fixture.root/L"SaveborneSyntheticQuiverNoGame.exe";{std::ofstream file(closed_game);file<<"fixture only, never executed";}
        const auto binding=std::string(R"({"id":"quiver:port","executable":)")+quote(closed_game)+"}";require(saveborne::bind_profile_game(quiver_profile,binding).code==0);
        require(saveborne::backup_profile_save(quiver_profile,quiver_request).code==0);
        require(read(slot)==slot_before && read(quiver/L"installs.json")==installs_before && read(quiver_profile/L"profile-key.dpapi")==key_bytes);
        }
        }
        require(reopened.json.find(L"\"last_backup\":\"2026-12-02T18:00:00Z\"")!=std::wstring::npos);
        require(reopened.json.find(L"recovery_key")==std::wstring::npos);
        std::wstring executable(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,executable.data(),static_cast<DWORD>(executable.size()));
        require(size>0 && size<executable.size());executable.resize(size);
        const auto binding=std::string("{\"id\":\"custom:fixture\",\"executable\":")+quote(fs::path(executable))+"}";
        require(saveborne::bind_profile_game(profile,binding).code==0);
        require(saveborne::backup_profile_save(profile,request).code==11); // Bound fixture executable is running now.
        require(read(profile/L"profile-key.dpapi")==key_before && read(legacy)==legacy_before && read(source)==before);
        if(argc==2 && std::string(argv[1])=="--keep-ui-fixture") {
            // Independent setup is tested in a separate synthetic profile.
            fixture.keep=true;std::wcout << L"UI_FIXTURE=" << fixture.root.wstring() << L"\n";
        }
        std::cout << "Native import -> backup -> history -> profile reopen -> custom process binding passed; original inputs/keys/backups unchanged.\n";
        const auto fresh=fixture.root/L"FreshSaveborne";require(saveborne::create_profile(fresh).code==0);
        const auto fresh_key=read(fresh/L"profile-key.dpapi");require(saveborne::create_profile(fresh).code==5);
        {
        const auto offline=saveborne::profile_cloud_overview(fresh);require(offline.code==0);
        require(offline.json.find(L"\"accounts\":[]")!=std::wstring::npos && offline.json.find(L"\"recovery_copy_confirmed\":false")!=std::wstring::npos);
        require(offline.json.find(L"recovery_key\"")==std::wstring::npos && offline.json.find(L"refresh\"")==std::wstring::npos);
        const auto app_dir=fixture.root/L"SyntheticApp";require(fs::create_directory(app_dir));const auto app_file=app_dir/L"Saveborne.Google.json";
        require(saveborne::read_google_application_registration(app_file)->code==96);
        const auto app_json=std::string(R"({"client_id":"123-fixture.apps.googleusercontent.com","client_secret":"synthetic-private-app-client-secret"})");
        {std::ofstream file(app_file,std::ios::binary);file<<app_json;}
        const auto app_bytes=read(app_file);const auto loaded=saveborne::read_google_application_registration(app_file);
        require(loaded->code==0 && loaded->json==app_json && loaded->metadata.find(L"123-fixture.apps.googleusercontent.com")!=std::wstring::npos);
        require(loaded->metadata.find(L"synthetic-private-app-client-secret")==std::wstring::npos);
        const auto alias=app_dir/L"Hardlink.json";fs::create_hard_link(app_file,alias);require(saveborne::read_google_application_registration(alias)->code==98);fs::remove(alias);
        const auto bad=app_dir/L"Malformed.json";{std::ofstream file(bad);file<<R"({"client_id":"invalid"})";}
        require(saveborne::read_google_application_registration(bad)->code==97);
        {std::ofstream file(bad,std::ios::binary|std::ios::trunc);file<<std::string(16385,'x');}
        require(saveborne::read_google_application_registration(bad)->code==97);
        require(read(app_file)==app_bytes && read(fresh/L"profile-key.dpapi")==fresh_key);
        const auto again=saveborne::profile_cloud_overview(fresh);require(again.code==0 && again.json==offline.json);
        const auto absent=fixture.root/L"AbsentCloudOverview";require(saveborne::profile_cloud_overview(absent).code==23 && !fs::exists(absent));
        }
        {
        const auto first_steam=fixture.root/L"Steam A",second_steam=fixture.root/L"Portable Steam B";
        require(fs::create_directories(first_steam/L"userdata"/L"12345"/L"config"));require(fs::create_directories(second_steam/L"userdata"/L"12345"/L"config"));
        const auto roots=std::string("{\"roots\":[")+quote(first_steam)+","+quote(second_steam)+","+quote(first_steam)+"]}";
        const auto accounts=saveborne::discover_profile_steam_accounts(fresh,roots);require(accounts.code==0);
        const auto first_instance_id=field(accounts.json,L"instance_id");require(first_instance_id.starts_with(L"steam-instance-v1:") && accounts.json.find(L"steam-instance-v1:",accounts.json.find(L"steam-instance-v1:")+1)!=std::wstring::npos);
        const auto count=std::distance(fs::directory_iterator(fresh/L"saveborne-config-v1"),fs::directory_iterator{});
        require(saveborne::discover_profile_steam_accounts(fresh,roots).json==accounts.json && std::distance(fs::directory_iterator(fresh/L"saveborne-config-v1"),fs::directory_iterator{})==count);
        require(saveborne::discover_profile_steam_accounts(fresh,R"({"roots":["relative"]})").code!=0);
        require(!fs::exists(first_steam/L"userdata"/L"12345"/L"config"/L"shortcuts.vdf") && !fs::exists(second_steam/L"userdata"/L"12345"/L"config"/L"shortcuts.vdf") && read(fresh/L"profile-key.dpapi")==fresh_key);
        }
        require(read(fresh/L"profile-key.dpapi")==fresh_key);
        const auto fresh_peer=saveborne::profile_peer_job(fresh,"{\"action\":\"summary\"}");
        require(fresh_peer.code==0 && fresh_peer.json.find(L"\"paired\":false")!=std::wstring::npos);
        require(fresh_peer.json.find(L"token")==std::wstring::npos && fresh_peer.json.find(L"recovery_key")==std::wstring::npos);
        const auto client=std::string(R"({"client_id":"123-native.apps.googleusercontent.com"})");
        const auto cloud_request=std::string(R"({"action":"refresh_history","route_id":"00000000000000000000000000000000"})");
        const auto generations=[&] {return std::distance(fs::directory_iterator(fresh/L"saveborne-config-v1"),fs::directory_iterator{});};
        const auto cloud_before=generations();std::size_t progress_events=0;
        const auto progress=+[](void* context,std::uint32_t stage,std::uint64_t,std::uint64_t) noexcept {if(stage==1) ++*static_cast<std::size_t*>(context);};
        const auto unconfigured=saveborne::profile_cloud_job(fresh,client,cloud_request,nullptr,progress,&progress_events);
        require(unconfigured.code==49 && unconfigured.json.empty() && progress_events==1);
        const auto upload_unconfigured=std::string(R"({"action":"upload_snapshot","route_id":"00000000000000000000000000000000","snapshot_id":"1-00000000000000000000000000000000"})");
        require(saveborne::profile_cloud_job(fresh,client,upload_unconfigured).code==52);
        const auto setup_request=std::string(R"({"action":"google_setup","account_identity":"account_1","operation":{"action":"list_vaults"}})");
        require(saveborne::profile_cloud_job(fresh,client,setup_request).code==52);
        require(saveborne::profile_cloud_job(fresh,client,R"({"action":"google_setup","account_identity":"account_1","operation":{"action":"select_vault","folder_id":"root"}})").code==49);
        require(saveborne::profile_cloud_job(fresh,client,R"({"action":"publish_snapshot_revision","route_id":"00000000000000000000000000000000","snapshot_id":"1-00000000000000000000000000000000","device_identity":"7777777777777777777777777777777777777777777777777777777777777777","expected_heads":{"custom:fixture":[]}})").code==52);
        require(saveborne::profile_cloud_job(fresh,client,R"({"action":"upload_snapshot","route_id":"00000000000000000000000000000000","snapshot_id":"../unsafe"})").code==49);
        require(saveborne::profile_cloud_job(fresh,R"({"client_id":"invalid"})",cloud_request).code==41);
        std::unique_ptr<void,decltype(&saveborne_cloud_cancel_destroy)> cancel(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);
        require(cancel!=nullptr);saveborne_cloud_cancel_request(cancel.get());
        const auto cancelled=saveborne::profile_cloud_job(fresh,client,cloud_request,cancel.get());require(cancelled.code==48 && cancelled.json.empty());
        require(generations()==cloud_before && read(fresh/L"profile-key.dpapi")==fresh_key);
        const auto exported=fixture.root/L"Recovery.key";
        require(saveborne::export_profile_recovery_key(profile,exported,false).code==60 && !fs::exists(exported));
        const auto export_result=saveborne::export_profile_recovery_key(profile,exported,true);
        require(export_result.code==0 && export_result.json.find(L"\"bytes\":65")!=std::wstring::npos);
        require(export_result.json.find(std::wstring(64,L'0'))==std::wstring::npos);
        const auto export_bytes=read(exported);require(export_bytes.size()==65 && std::string(export_bytes.begin(),export_bytes.end())==recovery+"\n");
        {
        const auto confirmation_profile=fixture.root/L"KeyConfirmationProfile";require(saveborne::import_profile(legacy,confirmation_profile).code==0);const auto protected_before=read(confirmation_profile/L"profile-key.dpapi");
        const auto generations_before=std::distance(fs::directory_iterator(confirmation_profile/L"saveborne-config-v1"),fs::directory_iterator{});
        require(saveborne::confirm_profile_recovery_key_file(confirmation_profile,fixture.root/L"missing.key",false).code==60);
        require(saveborne::profile_cloud_job(confirmation_profile,client,setup_request).code==52);
        const auto mismatch=fixture.root/L"mismatch.key";{std::ofstream file(mismatch,std::ios::binary);file<<std::string(64,'1');}
        require(saveborne::confirm_profile_recovery_key_file(confirmation_profile,mismatch,true).code==74);
        require(std::distance(fs::directory_iterator(confirmation_profile/L"saveborne-config-v1"),fs::directory_iterator{})==generations_before);
        const auto confirmed=saveborne::confirm_profile_recovery_key_file(confirmation_profile,exported,true);require(confirmed.code==0 && confirmed.json.find(L"\"matched\":true")!=std::wstring::npos && confirmed.json.find(std::wstring(64,L'0'))==std::wstring::npos);
        const auto saved_count=std::distance(fs::directory_iterator(confirmation_profile/L"saveborne-config-v1"),fs::directory_iterator{});require(saved_count==generations_before+1);
        require(saveborne::confirm_profile_recovery_key_file(confirmation_profile,exported,true).code==0 && std::distance(fs::directory_iterator(confirmation_profile/L"saveborne-config-v1"),fs::directory_iterator{})==saved_count);
        require(saveborne::profile_cloud_job(confirmation_profile,client,setup_request).code==40);
        const auto linked=fixture.root/L"linked-key.key";require(CreateHardLinkW(linked.c_str(),exported.c_str(),nullptr));require(saveborne::confirm_profile_recovery_key_file(confirmation_profile,linked,true).code==72);require(fs::remove(linked));
        require(read(confirmation_profile/L"profile-key.dpapi")==protected_before && read(exported)==export_bytes && read(source)==before);
        }
        require(saveborne::profile_cloud_job(profile,client,setup_request).code==40);
        require(saveborne::profile_cloud_job(profile,client,R"({"action":"google_setup","account_identity":"account_1","operation":{"action":"create_vault","folder_id":"not_prepared"}})").code==49);
        require(saveborne::export_profile_recovery_key(profile,exported,true).code==61 && read(exported)==export_bytes);
        for(const auto* name:{L"Recovery.key:stream",L"CON.key",L"NUL",L"ambiguous. ",L"LPT1.txt"}) {
            require(saveborne::export_profile_recovery_key(profile,fixture.root/name,true).code==62);
        }
        require(saveborne::export_profile_recovery_key(profile,fs::path(L"relative.key"),true).code==62);
        require(read(source)==before && read(encrypted)==encrypted_before && read(profile/L"profile-key.dpapi")==key_before);
        const auto missing_cloud=fixture.root/L"MissingCloudProfile";require(!fs::exists(missing_cloud));
        require(saveborne::profile_cloud_job(missing_cloud,client,cloud_request).code==22 && !fs::exists(missing_cloud));
        struct BrowserState {std::size_t count=0;bool valid=false;};BrowserState browser_state;
        const auto decline_browser=+[](void* context,const wchar_t* text,std::size_t length) noexcept -> std::uint32_t {
            auto& state=*static_cast<BrowserState*>(context);++state.count;const std::wstring_view url(text,length);
            state.valid=url.starts_with(L"https://accounts.google.com/o/oauth2/v2/auth?") && url.find(L"code_challenge_method=S256")!=std::wstring_view::npos && url.find(L"code_verifier=")==std::wstring_view::npos;
            return 1;
        };
        const auto google_declined=saveborne::connect_profile_google(fresh,client,"{}",nullptr,decline_browser,&browser_state);
        require(google_declined.code==50 && google_declined.json.empty() && browser_state.count==1 && browser_state.valid);
        require(saveborne::connect_profile_google(fresh,client,"{}",cancel.get(),decline_browser,&browser_state).code==48 && browser_state.count==1);
        require(generations()==cloud_before && read(fresh/L"profile-key.dpapi")==fresh_key);
        {
        const auto launch_source=fixture.root/L"launch-fixture.json",launch_profile=fixture.root/L"LaunchProfile";
        std::wstring launch_image(32768,L'\0');const auto executable_length=GetModuleFileNameW(nullptr,launch_image.data(),static_cast<DWORD>(launch_image.size()));require(executable_length>0 && executable_length<launch_image.size());launch_image.resize(executable_length);
        const auto launch_binding_id=std::string(32,'1');
        const auto launch_config=std::string("{\"config_version\":4,\"cloud\":{\"recovery_key\":\"")+recovery+"\"},\"saveborne_launch_bindings\":{\""+launch_binding_id+"\":{\"schema\":1,\"id\":\""+launch_binding_id+"\",\"name\":\"Synthetic fixture\",\"executable\":"+quote(fs::path(launch_image))+",\"arguments\":[\"--executor-fixture\",\"private fixture & no shell\"],\"working_directory\":"+quote(fixture.root)+",\"targets\":[\"dolphin:fixture\"],\"destination\":null,\"offline_policy\":\"allow_play_and_queue\",\"tracking\":\"owned_process_tree\",\"enabled\":true}}}";
        {std::ofstream file(launch_source,std::ios::binary);file<<launch_config;}
        require(saveborne::import_profile(launch_source,launch_profile).code==0);const auto launch_key=read(launch_profile/L"profile-key.dpapi");
        const auto launched=saveborne::launch_local_profile_game(launch_profile,launch_binding_id,true);
        require(launched.code==0 && launched.json.find(L"waiting_for_stable_saves")!=std::wstring::npos && launched.json.find(L"\"exit_code\":7")!=std::wstring::npos);
        require(launched.json.find(L"private fixture")==std::wstring::npos && fs::exists(fixture.root/L"executed.marker"));
        require(saveborne::launch_local_profile_game(launch_profile,launch_binding_id,true).code==6);
        require(read(launch_profile/L"profile-key.dpapi")==launch_key && !fs::exists(launch_profile/L"Backups") && read(source)==before);
        }
        {
        const auto game_root=fixture.root/L"PlannedGame";require(fs::create_directory(game_root));
        const auto game_save=game_root/L"game-progress.sav",game_exe=game_root/L"SaveborneSyntheticCaptureGame.exe";
        require(fs::copy_file(fs::path(executable),game_exe));{std::ofstream file(game_save,std::ios::binary);file<<"synthetic pre-game progress";}
        const auto planned_source=fixture.root/L"planned-config.json",planned_profile=fixture.root/L"PlannedProfile";const auto planned_id=std::string(32,'2');
        const auto planned_config=std::string("{\"config_version\":4,\"cloud\":{\"recovery_key\":\"")+recovery+"\"},\"custom_targets\":[{\"id\":\"custom:fixture\",\"name\":\"Synthetic game\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"path\":"+quote(game_save)+"}],\"saveborne_process_bindings\":{\"custom:fixture\":["+quote(game_exe)+"]},\"saveborne_launch_bindings\":{\""+planned_id+"\":{\"schema\":1,\"id\":\""+planned_id+"\",\"name\":\"Synthetic game\",\"executable\":"+quote(game_exe)+",\"arguments\":[\"--capture-fixture\",\"synthetic-private-launch-argument\"],\"working_directory\":"+quote(game_root)+",\"targets\":[\"custom:fixture\"],\"destination\":null,\"offline_policy\":\"allow_play_and_queue\",\"tracking\":\"owned_process_tree\",\"enabled\":true}}}";
        {std::ofstream file(planned_source,std::ios::binary);file<<planned_config;}
        require(saveborne::import_profile(planned_source,planned_profile).code==0);const auto protected_key=read(planned_profile/L"profile-key.dpapi");
        const auto initial_plan_generations=std::distance(fs::directory_iterator(planned_profile/L"saveborne-config-v1"),fs::directory_iterator{});
        require(saveborne::launch_local_profile_game_with_sources(planned_profile,planned_id,scan,true,cancel.get()).code==48);
        require(std::distance(fs::directory_iterator(planned_profile/L"saveborne-config-v1"),fs::directory_iterator{})==initial_plan_generations);
        const auto not_played=read(game_save);require(std::string(not_played.begin(),not_played.end())=="synthetic pre-game progress");
        require(saveborne::launch_local_profile_game_with_sources(planned_profile,planned_id,"{}",true).code==1);
        const auto ran=saveborne::launch_local_profile_game_with_sources(planned_profile,planned_id,scan,true);
        require(ran.code==0 && ran.json.find(L"waiting_for_stable_saves")!=std::wstring::npos && ran.json.find(L"\"exit_code\":0")!=std::wstring::npos);
        require(ran.json.find(L"synthetic-private-launch-argument")==std::wstring::npos && !fs::exists(planned_profile/L"Backups"));
        const auto session=field(ran.json,L"session_id");std::string session_utf8;for(const auto c:session) {require((c>=L'0' && c<=L'9') || (c>=L'a' && c<=L'f'));session_utf8+=static_cast<char>(c);}
        const auto capture_request=std::string("{\"session_id\":\"")+session_utf8+"\",\"scan\":"+scan+",\"created_at\":\"2026-12-03T00:00:00Z\",\"device\":\"Synthetic fixture PC\"}";
        const auto capture_cancelled=saveborne::capture_profile_game_session(planned_profile,capture_request,cancel.get());
        require(capture_cancelled.code==86 && capture_cancelled.json.find(L"\"reason\":\"cancelled\"")!=std::wstring::npos && !fs::exists(planned_profile/L"Backups"));
        auto forged=capture_request;forged.replace(forged.find(session_utf8),session_utf8.size(),std::string(32,'f'));
        const auto held=saveborne::capture_profile_game_session(planned_profile,forged);require(held.code==86 && held.json.find(L"\"state\":\"held\"")!=std::wstring::npos && held.json.find(L"\"reason\":\"invalid_session\"")!=std::wstring::npos && !fs::exists(planned_profile/L"Backups"));
        const auto captured=saveborne::capture_profile_game_session(planned_profile,capture_request);require(captured.code==0 && captured.json.find(L"\"state\":\"captured\"")!=std::wstring::npos);
        const auto captured_id=field(captured.json,L"snapshot_id");const auto payload=planned_profile/L"Backups"/L"snapshots"/captured_id/L"snapshot.enc";const auto retained=read(payload);require(!retained.empty());
        require(saveborne::capture_profile_game_session(planned_profile,capture_request).code==86 && read(payload)==retained);
        require(saveborne::launch_local_profile_game_with_sources(planned_profile,planned_id,scan,true).code==0); // PendingSync does not block a new explicit local game.
        require(read(payload)==retained && read(planned_profile/L"profile-key.dpapi")==protected_key && read(source)==before);
        const auto played=read(game_save);require(std::string(played.begin(),played.end())=="synthetic progress after playing");
        require(captured.json.find(L"recovery_key")==std::wstring::npos && captured.json.find(L"game-progress.sav")==std::wstring::npos);
        const auto helper_profile=fixture.root/L"HelperProfile";require(saveborne::import_profile(planned_source,helper_profile).code==0);const auto helper_key=read(helper_profile/L"profile-key.dpapi");
        const auto cancelled_job=saveborne::run_local_launcher_job(helper_profile,planned_id,scan,L"Synthetic PC",cancel.get(),true);require(cancelled_job.code==48 && !cancelled_job.game_observed && !fs::exists(helper_profile/L"Backups"));
        require(saveborne::run_local_launcher_job(helper_profile,planned_id,scan,L"",nullptr,true).code==1);
        require(saveborne::run_local_launcher_job(helper_profile,planned_id,scan,std::wstring(100,L'\x754c'),nullptr,true).code==1);
        const auto helper_run=saveborne::run_local_launcher_job(helper_profile,planned_id,scan,L"Synthetic PC",nullptr,true);
        require(helper_run.code==0 && helper_run.game_observed && helper_run.game_exit_code==0 && helper_run.capture_status.find(L"\"state\":\"captured\"")!=std::wstring::npos);
        const auto helper_capture_id=field(helper_run.capture_status,L"snapshot_id");const auto helper_payload=helper_profile/L"Backups"/L"snapshots"/helper_capture_id/L"snapshot.enc";const auto helper_bytes=read(helper_payload);require(!helper_bytes.empty());
        require(helper_run.capture_status.find(L"private")==std::wstring::npos && helper_run.capture_status.find(L"game-progress.sav")==std::wstring::npos);
        const auto again=saveborne::run_local_launcher_job(helper_profile,planned_id,scan,L"Synthetic PC",nullptr,true);require(again.code==0 && again.game_observed && read(helper_payload)==helper_bytes && read(helper_profile/L"profile-key.dpapi")==helper_key);
        require(read(source)==before && read(payload)==retained);
        const auto portable_context=std::string("{\"locations\":{\"documents\":")+quote(fixture.root/L"Empty"/L"Documents")+",\"roaming\":"+quote(fixture.root/L"Empty"/L"Roaming")+",\"local\":"+quote(fixture.root/L"Empty"/L"Local")+",\"selected\":{\"mgba\":["+quote(game_root)+"]}},\"config\":"+quote(fixture.root/L"must-not-import.json")+"}";
        require(saveborne::remember_profile_discovery(helper_profile,portable_context).code==0);
        const auto discovery_generations=std::distance(fs::directory_iterator(helper_profile/L"saveborne-config-v1"),fs::directory_iterator{});
        require(saveborne::remember_profile_discovery(helper_profile,portable_context).code==0);
        require(std::distance(fs::directory_iterator(helper_profile/L"saveborne-config-v1"),fs::directory_iterator{})==discovery_generations);
        const auto portable_discovered=saveborne::discover_profile_saves(helper_profile,scan);require(portable_discovered.code==0 && portable_discovered.json.find(L"mgba:game-progress.sav")!=std::wstring::npos);
        const auto with_context=saveborne::run_local_launcher_job(helper_profile,planned_id,scan,L"Synthetic PC",nullptr,true);require(with_context.code==0 && with_context.game_observed && read(helper_payload)==helper_bytes && read(helper_profile/L"profile-key.dpapi")==helper_key);
        const auto hold_source=fixture.root/L"helper-held-config.json",hold_profile=fixture.root/L"HelperHeldProfile";auto hold_config=planned_config;
        const auto policy_at=hold_config.find("allow_play_and_queue");require(policy_at!=std::string::npos);hold_config.replace(policy_at,std::string("allow_play_and_queue").size(),"hold");
        {std::ofstream file(hold_source,std::ios::binary);file<<hold_config;}require(saveborne::import_profile(hold_source,hold_profile).code==0);
        const auto held_helper=saveborne::run_local_launcher_job(hold_profile,planned_id,scan,L"Synthetic PC",nullptr,true);require(held_helper.code==80 && !held_helper.game_observed && !fs::exists(hold_profile/L"Backups"));
        }
        return 0;
    } catch(...) {std::cerr << "Native profile/backup workflow regression failed; no secrets printed.\n";return 1;}
}
