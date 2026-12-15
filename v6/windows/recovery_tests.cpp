#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <bcrypt.h>
#include "profile_jobs.h"
#include "windows_fs_safety.h"
#include "recovery_pins.h"
#include "profile_store.h"
#include "profile_key.h"
#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <source_location>
namespace fs=std::filesystem;
void check(bool value,std::source_location at=std::source_location::current()) {
    if(!value){std::cerr<<"Recovery fixture assertion at line "<<at.line()<<"\n";throw std::runtime_error("Recovery fixture failed");}
}
void status(saveborne::ProfileJobResult const& result){if(result.code)std::cerr<<"Recovery fixture status "<<result.code<<"\n";check(result.code==0);}
std::string quote(fs::path const& path){const auto bytes=path.u8string();std::string out="\"";for(const auto c:bytes){if(c=='\\'||c=='\"')out+='\\';out+=static_cast<char>(c);}return out+'\"';}
std::string ascii(std::wstring const& value){std::string result;for(const auto c:value){check(c<=127);result+=static_cast<char>(c);}return result;}
std::string field(std::wstring const& json,std::wstring const& name){const auto start=json.find(L"\""+name+L"\":\"");check(start!=std::wstring::npos);const auto begin=start+name.size()+4;const auto end=json.find(L'"',begin);check(end!=std::wstring::npos);return ascii(json.substr(begin,end-begin));}
std::string revision(std::wstring const& json){const auto start=json.find(L"\"revision\":{");check(start!=std::wstring::npos);const auto begin=start+11;const auto end=json.find(L'}',begin);check(end!=std::wstring::npos);return ascii(json.substr(begin,end-begin+1));}
void write(fs::path const& path,std::string const& bytes){fs::create_directories(saveborne::native_local_path(path.parent_path()));std::ofstream file(saveborne::native_local_path(path),std::ios::binary);file<<bytes;file.close();check(file.good());}
std::string read(fs::path const& path){std::ifstream file(saveborne::native_local_path(path),std::ios::binary);check(file.good());return {std::istreambuf_iterator<char>(file),{}};}
struct Fixture {
    bool keep=false;
    fs::path root,profile,source,encrypted,checksum;std::string id,kind,scan,key_before,cipher_before,original,backup_request;
    explicit Fixture(bool cemu,bool with_status=false){unsigned char nonce[16]{};check(BCryptGenRandom(nullptr,nonce,sizeof(nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);std::wstring name=L"saveborne-recovery-test-";for(auto b:nonce){name+=L"0123456789abcdef"[b>>4];name+=L"0123456789abcdef"[b&15];}root=fs::temp_directory_path()/name;check(fs::create_directory(root));profile=root/L"Profile";
        source=cemu?root/L"mlc01/usr/save/00050000/12345678/user":root/L"CachyOS/slot.sav";id=cemu?"cemu:0005000012345678":"custom:fixture";kind=cemu?"DIR":"FILE";original="Synthetic backup progress";
        write(cemu?source/L"slot.bin":source,original);
        auto config=std::string("{\"config_version\":4,\"cloud\":{\"recovery_key\":\"")+std::string(64,'0')+"\"},\"cemu\":{\"mlc_path\":"+quote(root/L"mlc01")+"},\"custom_targets\":"+(cemu?"[]":"[{\"id\":\"custom:fixture\",\"name\":\"Fixture\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"enabled\":true,\"path\":"+quote(source)+"}]")+",\"saveborne_process_bindings\":{\""+id+"\":[\"SaveborneSyntheticFixtureNoGame.exe\"]}}";
        if(with_status){
            const auto binding=[&](char digit,const std::string& target){
                const auto key=std::string(32,digit);
                return "\""+key+"\":{\"schema\":1,\"id\":\""+key+"\",\"name\":\"Synthetic game\",\"executable\":"+quote(root/L"SaveborneSyntheticFixtureNoGame.exe")+
                    ",\"arguments\":[],\"working_directory\":"+quote(root)+",\"targets\":[\""+target+"\"],\"destination\":null,\"offline_policy\":\"allow_play_and_queue\",\"tracking\":\"owned_process_tree\",\"enabled\":true}";
            };
            config.pop_back();
            config+=",\"saveborne_launch_bindings\":{"+binding('1',id)+","+binding('2',"custom:other")+"}}";
        }
        const auto settings=root/L"original.json";write(settings,config);check(saveborne::import_profile(settings,profile).code==0);key_before=read(profile/L"profile-key.dpapi");
        backup_request=std::string("{\"source\":{\"id\":\"")+id+"\",\"name\":\"Fixture\",\"emulator\":\""+(cemu?"Cemu":"Fixture engine")+"\",\"kind\":\""+kind+"\",\"enabled\":true,\"path\":"+quote(source)+"},\"created_at\":\"2026-09-29T18:18:37Z\",\"device\":\"Synthetic CachyOS\"}";
        const auto backup=saveborne::backup_profile_save(profile,backup_request);check(backup.code==0);encrypted=profile/L"Backups/snapshots"/field(backup.json,L"id")/L"snapshot.enc";checksum=encrypted;checksum+=L".sha256";cipher_before=read(encrypted);
        scan="{\"locations\":{\"documents\":"+quote(root/L"Empty/Documents")+",\"roaming\":"+quote(root/L"Empty/Roaming")+",\"local\":"+quote(root/L"Empty/Local")+"}}";
    }
    ~Fixture(){if(keep){std::wcerr<<L"Retained synthetic recovery fixture: "<<root.wstring()<<L'\n';return;}const auto resolved=fs::canonical(root),expected=fs::canonical(fs::temp_directory_path())/root.filename();if(resolved!=expected || !root.filename().wstring().starts_with(L"saveborne-recovery-test-"))std::terminate();fs::remove_all(saveborne::native_local_path(root));}
    std::string request(std::string const& action,std::string const& extra="")const{return "{\"action\":\""+action+"\",\"snapshot\":"+quote(encrypted)+",\"checksum\":"+quote(checksum)+",\"scan\":"+scan+extra+"}";}
    void unchanged(){check(read(profile/L"profile-key.dpapi")==key_before);check(read(encrypted)==cipher_before);}
};
int main(int argc,char** argv){try{check(argc==2);const std::string scenario=argv[1];
    if(scenario=="restore-status"){
        Fixture f(false,true);
        const auto record=[&](char digit,unsigned stage,unsigned code){
            status(saveborne::profile_launch_settings(f.profile,"{\"action\":\"record_status\",\"binding_id\":\""+std::string(32,digit)+
                "\",\"stage\":"+std::to_string(stage)+",\"code\":"+std::to_string(code)+"}"));
        };
        const auto visible=[&](wchar_t digit){
            const auto overview=saveborne::profile_cloud_overview(f.profile);status(overview);
            return overview.json.find(L"\"binding_id\":\""+std::wstring(32,digit)+L"\"")!=std::wstring::npos;
        };
        const auto setup=[&]{
            const auto view=saveborne::profile_launch_settings(f.profile,R"({"action":"read","target_id":"custom:fixture"})");
            status(view);check(field(view.json,L"id")==std::string(32,'1'));
            return field(view.json,L"fingerprint");
        };
        const auto fingerprint=setup();
        record('2',5,0);
        for(const auto stage:{5u,6u,7u,8u,10u}){
            record('1',stage,stage==6?128u:0u);
            write(f.source,"Handheld progress");
            const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview"));status(preview);
            const auto confirmation=R"(,"confirmed":true,"ids":["custom:fixture"],"expected":")"+field(preview.json,L"expected")+"\"";
            check(visible(L'1') && visible(L'2'));
            const auto restored=saveborne::commit_profile_recovery(f.profile,f.request("restore",confirmation));status(restored);
            check(restored.json.find(L"\"sequence\":")!=std::wstring::npos);
            check(visible(L'1')==(stage==7) && visible(L'2'));
            check(setup()==fingerprint);
            check(read(f.source)==f.original);f.unchanged();
        }
    }else if(scenario=="download-pin"){
        Fixture f(false);
        const auto listed=saveborne::profile_game_history(f.profile,L"custom:fixture",0);status(listed);
        const auto pin=",\"archive_digest\":\""+field(listed.json,L"archive_digest")+"\"";
        const auto original=f.encrypted;
        const auto original_checksum=f.checksum;
        write(f.source,"Different valid progress");
        const auto second=saveborne::backup_profile_save(f.profile,f.backup_request);status(second);
        const auto other=f.profile/L"Backups/snapshots"/field(second.json,L"id");
        write(f.source,"Handheld progress");
        f.encrypted=f.profile/L"Downloads-v1/fixture/snapshot.enc";
        f.checksum=f.encrypted;f.checksum+=L".sha256";
        write(f.encrypted,read(original));write(f.checksum,read(original_checksum));
        const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview",pin));status(preview);
        const auto confirm=",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\""+field(preview.json,L"expected")+"\"";
        // Same game, key and timestamp. Both replacements authenticate together.
        write(f.encrypted,read(other/L"snapshot.enc"));write(f.checksum,read(other/L"snapshot.enc.sha256"));
        status(saveborne::recover_profile_snapshot(f.profile,f.request("preview")));
        check(saveborne::recover_profile_snapshot(f.profile,f.request("preview",pin)).code==84);
        check(saveborne::commit_profile_recovery(f.profile,f.request("restore",pin+confirm)).code==84);
        check(read(f.source)=="Handheld progress" && read(original)==f.cipher_before);
    }else if(scenario=="locations-ui") {
        Fixture f(false);const auto profile=f.root/L"SecondDevice",destination=f.root/L"SecondDeviceSaves/NewEmulator/user/saves/new-slot.sav";
        const auto settings=f.root/L"second-device.json";write(settings,"{\"config_version\":4,\"cloud\":{\"recovery_key\":\""+std::string(64,'0')+"\"},\"saveborne_process_bindings\":{\"custom:fixture\":[\"SaveborneSyntheticFixtureNoGame.exe\"]}}");status(saveborne::import_profile(settings,profile));
        f.keep=true;std::cout<<"{\"root\":"<<quote(f.root)<<",\"profile\":"<<quote(profile)<<",\"snapshot\":"<<quote(f.encrypted)<<",\"destination\":"<<quote(destination)<<",\"source\":"<<quote(f.source)<<"}"<<std::endl;return 0;
    }else if(scenario=="locations" || scenario=="location-writer" || scenario=="locations-future") {
        Fixture f(false);const bool future=scenario=="locations-future";const auto profile=f.root/L"SecondDevice",destination=f.root/(future?L"SecondDeviceSaves/NewEmulator/user/saves/new-slot.sav":L"SecondDeviceSaves/new-slot.sav");if(!future)fs::create_directories(destination.parent_path());
        const auto settings=f.root/L"second-device.json";write(settings,"{\"config_version\":4,\"cloud\":{\"recovery_key\":\""+std::string(64,'0')+"\"}"+std::string(scenario!="location-writer"?",\"saveborne_process_bindings\":{\"custom:fixture\":[\"SaveborneSyntheticFixtureNoGame.exe\"]}":"")+"}");status(saveborne::import_profile(settings,profile));
        const auto storage_key=read(profile/L"profile-key.dpapi");check(storage_key!=f.key_before);
        auto preview=saveborne::recover_profile_snapshot(profile,f.request("preview"));status(preview);check(preview.json.find(L"\"mapped\":false")!=std::wstring::npos && preview.json.find(L"\"can_setup\":true")!=std::wstring::npos);
        const auto before=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");status(before);
        const auto mapping=",\"confirmed\":true,\"destinations\":{\"custom:fixture\":"+quote(destination)+"},\"expected\":\""+field(preview.json,L"expected")+"\"";
        check(saveborne::recover_profile_snapshot(profile,f.request("register_locations",mapping+",\"recovery_key\":\""+std::string(64,'1')+"\"")).code==80);
        check(saveborne::recover_profile_snapshot(profile,f.request("restore",mapping)).code==1);
        check(saveborne::profile_target_settings(profile,"{\"action\":\"read\"}").json==before.json);check(!fs::exists(destination));
        auto registration=mapping;
        if(scenario=="location-writer") {
            const auto invalid=f.root/L"NotProgram.txt",program=f.root/L"SaveborneSyntheticWriterNeverRun.exe";write(invalid,"Not executable");write(program,"Synthetic program metadata, never executed");
            check(saveborne::recover_profile_snapshot(profile,f.request("register_locations",mapping+",\"writers\":{\"custom:fixture\":"+quote(invalid)+"}")).code==95);
            check(saveborne::profile_target_settings(profile,"{\"action\":\"read\"}").json==before.json);check(!fs::exists(destination));
            registration+=",\"writers\":{\"custom:fixture\":"+quote(program)+"}";
        }
        status(saveborne::recover_profile_snapshot(profile,f.request("register_locations",registration)));check(!fs::exists(destination));if(future)check(!fs::exists(destination.parent_path()));
        const auto registered=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");status(registered);check(registered.json.find(L"\"id\":\"custom:fixture\"")!=std::wstring::npos);
        const auto restore=[&](auto const& review){return f.request("restore",",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\""+field(review.json,L"expected")+"\"");};
        check(saveborne::recover_profile_snapshot(profile,restore(preview)).code==84);check(!fs::exists(destination));
        preview=saveborne::recover_profile_snapshot(profile,f.request("preview"));status(preview);check(preview.json.find(L"\"mapped\":true")!=std::wstring::npos);if(future)check(!fs::exists(destination.parent_path()));
        const auto restored=saveborne::recover_profile_snapshot(profile,restore(preview));status(restored);check(read(destination)==f.original);check(read(f.source)==f.original);
        status(saveborne::recover_profile_snapshot(profile,"{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+field(restored.json,L"job")+"\"}"));check(!fs::exists(destination));
        check(read(profile/L"profile-key.dpapi")==storage_key);f.unchanged();
    }else if(scenario=="capacity"){
        Fixture f(false);
        std::vector<fs::path> retained;
        for(int i=0;i<65;++i){
            write(f.source,"Local progress "+std::to_string(i));
            const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview"));
            status(preview);
            check(preview.json.find(L"\"pending\":[]")!=std::wstring::npos);
            const auto restored=saveborne::recover_profile_snapshot(f.profile,
                f.request("restore",",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\""+field(preview.json,L"expected")+"\""));
            status(restored);
            check(read(f.source)==f.original);
            retained.push_back(f.source.parent_path()/(".saveborne-restore-"+field(restored.json,L"job")+"-0")/"original");
        }
        for(size_t i=0;i<retained.size();++i)
            check(read(retained[i])=="Local progress "+std::to_string(i));
        f.unchanged();
    }else if(scenario=="interrupted"){
        Fixture f(false,true);
        status(saveborne::profile_launch_settings(f.profile,R"({"action":"record_status","binding_id":"11111111111111111111111111111111","stage":6,"code":128})"));
        const auto still_pending=[&]{
            const auto view=saveborne::profile_cloud_overview(f.profile);status(view);
            check(view.json.find(L"\"code\":128")!=std::wstring::npos);
        };
        write(f.source,"Local progress");
        const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview"));status(preview);
        const auto held=CreateFileW(f.source.c_str(),GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);
        check(held!=INVALID_HANDLE_VALUE);
        const auto attempt=saveborne::commit_profile_recovery(f.profile,f.request("restore",
            R"(,"confirmed":true,"ids":["custom:fixture"],"expected":")"+field(preview.json,L"expected")+"\""));
        CloseHandle(held);
        check(attempt.code==87 || attempt.code==90 || attempt.code==91);
        still_pending();
        // A missing archive must not prevent recovery of retained originals.
        fs::rename(saveborne::native_local_path(f.encrypted),saveborne::native_local_path(f.root/L"archive-away.enc"));
        const auto list=saveborne::recover_profile_snapshot(f.profile,R"({"action":"interrupted"})");
        status(list);check(list.json.find(L"Fixture")!=std::wstring::npos && list.json.find(L"journal")==std::wstring::npos);
        const auto id=field(list.json,L"job");
        const auto action=std::string(R"({"action":"rollback_pending","job":")")+id+R"(")";
        check(saveborne::commit_profile_recovery(f.profile,action+"}").code==81);
        const auto confirmed=action+R"(,"confirmed":true})";
        status(saveborne::commit_profile_recovery(f.profile,confirmed));
        check(saveborne::commit_profile_recovery(f.profile,confirmed).code==84);
        still_pending();
        check(read(f.source)=="Local progress" && read(f.root/L"archive-away.enc")==f.cipher_before);
        check(saveborne::recover_profile_snapshot(f.profile,R"({"action":"interrupted"})").json==LR"({"jobs":[]})");
    }else if(scenario=="file" || scenario=="edited") {
        Fixture f(false);const auto destination=f.root/L"Windows/slot.sav";write(destination,"Existing Windows progress");
        const auto settings=saveborne::profile_target_settings(f.profile,"{\"action\":\"read\"}");check(settings.code==0);
        check(saveborne::profile_target_settings(f.profile,"{\"action\":\"edit\",\"expected_revision\":"+revision(settings.json)+",\"change\":{\"operation\":\"path_override\",\"id\":\"custom:fixture\",\"kind\":\"FILE\",\"path\":"+quote(destination)+"}}").code==0);
        const auto listed=saveborne::profile_game_history(f.profile,L"custom:fixture",0);status(listed);
        auto digest=field(listed.json,L"archive_digest");check(digest.size()==64);
        const auto pin=",\"archive_digest\":\""+digest+"\"";
        const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview",pin));status(preview);
        check(preview.json.find(L"\"mapped\":true")!=std::wstring::npos);
        check(field(preview.json,L"device")=="Synthetic CachyOS" && field(preview.json,L"created_at")=="2026-09-29T18:18:37Z");
        check(preview.json.find(L"\"file_count\":1,")!=std::wstring::npos && preview.json.find(L"\"file_bytes\":"+std::to_wstring(f.original.size())+L",")!=std::wstring::npos);
        check(preview.json.find(L"\"source_modified_unix\":")!=std::wstring::npos && preview.json.find(L"\"source_modified_unix\":null")==std::wstring::npos);
        const auto confirmation=",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\""+field(preview.json,L"expected")+"\"";
        digest.front()=digest.front()=='a'?'b':'a';
        const auto wrong=",\"archive_digest\":\""+digest+"\"";
        check(saveborne::recover_profile_snapshot(f.profile,f.request("preview",wrong)).code==84);
        check(saveborne::recover_profile_snapshot(f.profile,f.request("restore",wrong+confirmation)).code==84);
        check(read(destination)=="Existing Windows progress");f.unchanged();
        const auto restored=saveborne::recover_profile_snapshot(f.profile,f.request("restore",pin+confirmation));status(restored);check(read(destination)==f.original);check(read(f.source)==f.original);f.unchanged();
        // A stale pending-only UI confirmation must not undo a finished restore.
        const auto interrupted=saveborne::recover_profile_snapshot(f.profile,R"({"action":"interrupted"})");
        status(interrupted);check(interrupted.json==LR"({"jobs":[]})");
        const auto pending=std::string(R"({"action":"rollback_pending","confirmed":true,"job":")")+field(restored.json,L"job")+R"("})";
        check(saveborne::commit_profile_recovery(f.profile,pending).code==84);
        check(read(destination)==f.original);
        const auto lease=CreateFileW((f.profile/L"launch-host.lock").c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_EXISTING,0,nullptr);
        check(lease!=INVALID_HANDLE_VALUE);
        const auto busy=saveborne::commit_profile_recovery(f.profile,pending);
        CloseHandle(lease);check(busy.code==6 && read(destination)==f.original);
        if(scenario=="edited")write(destination,"New progress after restore");
        const auto undone=saveborne::commit_profile_recovery(f.profile,"{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+field(restored.json,L"job")+"\"}");
        check(undone.code==(scenario=="edited"?87u:0u));check(read(destination)==(scenario=="edited"?"New progress after restore":"Existing Windows progress"));f.unchanged();
        if(scenario=="edited"){bool kept=false;for(const auto& item:fs::directory_iterator(destination.parent_path()))if(item.path().filename().wstring().starts_with(L".saveborne-restore-") && fs::is_regular_file(item.path()/L"original"))kept=read(item.path()/L"original")=="Existing Windows progress";check(kept);}
    }else if(scenario=="cemu"){
        Fixture f(true);const auto retained=f.root/L"RetainedSource";fs::rename(f.source,retained);
        const auto preview=saveborne::recover_profile_snapshot(f.profile,f.request("preview"));check(preview.code==0 && preview.json.find(L"\"mapped\":true")!=std::wstring::npos);check(!fs::exists(f.source));
        const auto restored=saveborne::recover_profile_snapshot(f.profile,f.request("restore",",\"confirmed\":true,\"ids\":[\""+f.id+"\"],\"expected\":\""+field(preview.json,L"expected")+"\""));status(restored);check(read(f.source/L"slot.bin")==f.original);check(read(retained/L"slot.bin")==f.original);f.unchanged();
    }else if(scenario=="lichii-title" || scenario=="lichii-edited" || scenario=="lichii-ui"){
        Fixture f(false);f.keep=true;const auto profile=f.root/L"LichiiProfile",save_root=f.root/L"nand/user/save";
        const auto source=scenario!="lichii-edited"?save_root/L"account/00112233445566778899aabbccddeeff/0400486024DEC000/0":save_root/L"0000000000000000/00112233445566778899AABBCCDDEEFF/0100152000022000";
        const std::string id=scenario=="lichii-ui"?"custom:lichii-ui-fixture":scenario=="lichii-title"?"lichii:0400486024DEC000":"lichii:0100152000022000";
        const auto slot=source/L"nested/progress.dat",sibling=save_root/L"device/0100AABBCCDD0000/0/other.dat";write(slot,"Synthetic remote A");write(source/L".hidden","Hidden save bytes");write(sibling,"Other game unchanged");
        const auto settings=f.root/L"lichii-settings.json";const auto custom=scenario=="lichii-ui"?",\"custom_targets\":[{\"id\":\""+id+"\",\"name\":\"Lichii recovery fixture\",\"emulator\":\"Lichii\",\"kind\":\"DIR\",\"enabled\":true,\"title_id\":\"0400486024DEC000\",\"path\":"+quote(source)+"}]":"";write(settings,"{\"config_version\":4,\"cloud\":{\"recovery_key\":\""+std::string(64,'0')+"\"}"+custom+",\"saveborne_process_bindings\":{\""+id+"\":[\"SaveborneSyntheticFixtureNoGame.exe\"]}}");status(saveborne::import_profile(settings,profile));const auto key=read(profile/L"profile-key.dpapi");
        const auto backup=saveborne::backup_profile_save(profile,"{\"source\":{\"id\":\""+id+"\",\"name\":\"Synthetic Lichii\",\"emulator\":\"Lichii\",\"kind\":\"DIR\",\"enabled\":true,\"path\":"+quote(source)+"},\"created_at\":\"2026-12-06T00:00:00Z\",\"device\":\"Fixture\"}");status(backup);
        const auto encrypted=profile/L"Backups/snapshots"/field(backup.json,L"id")/L"snapshot.enc";auto checksum=encrypted;checksum+=L".sha256";const auto cipher=read(encrypted);write(slot,"Existing local B");
        if(scenario=="lichii-ui"){
            const auto event_name=L"Local\\Saveborne.RecoveryUiFixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64());const auto event=CreateEventW(nullptr,TRUE,FALSE,event_name.c_str());check(event!=nullptr);
            std::cout<<"{\"profile\":"<<quote(profile)<<",\"event\":"<<quote(fs::path(event_name))<<",\"root\":"<<quote(f.root)<<"}"<<std::endl;
            const auto waited=WaitForSingleObject(event,600000);CloseHandle(event);check(waited==WAIT_OBJECT_0);check(read(slot)=="Synthetic remote A" && read(source/L".hidden")=="Hidden save bytes" && read(sibling)=="Other game unchanged");check(read(profile/L"profile-key.dpapi")==key && read(encrypted)==cipher);f.unchanged();f.keep=false;std::cout<<"UI recovery verified: restored nested/hidden files, preserved sibling/key/backup.\n";return 0;
        }
        auto scan=f.scan;scan.pop_back();scan.pop_back();scan+=",\"selected\":{\"lichii\":["+quote(save_root)+"]}}}";
        const auto request=[&](std::string const& action,std::string const& extra=""){return "{\"action\":\""+action+"\",\"snapshot\":"+quote(encrypted)+",\"checksum\":"+quote(checksum)+",\"scan\":"+scan+extra+"}";};
        const auto preview=saveborne::recover_profile_snapshot(profile,request("preview"));status(preview);check(preview.json.find(L"\"mapped\":true")!=std::wstring::npos);
        const auto restored=saveborne::recover_profile_snapshot(profile,request("restore",",\"confirmed\":true,\"ids\":[\""+id+"\"],\"expected\":\""+field(preview.json,L"expected")+"\""));if(restored.code)std::cerr<<"Lichii restore stage status "<<restored.code<<"; Windows "<<GetLastError()<<'\n';status(restored);check(read(slot)=="Synthetic remote A");check(read(source/L".hidden")=="Hidden save bytes" && read(sibling)=="Other game unchanged");
        if(scenario=="lichii-edited")write(slot,"New local C");
        const auto undone=saveborne::recover_profile_snapshot(profile,"{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+field(restored.json,L"job")+"\"}");check(undone.code==(scenario=="lichii-edited"?87u:0u));check(read(slot)==(scenario=="lichii-edited"?"New local C":"Existing local B"));
        if(scenario=="lichii-edited"){const auto kept=source.parent_path()/(".saveborne-restore-"+field(restored.json,L"job")+"-0")/L"original/nested/progress.dat";check(read(kept)=="Existing local B");}
        check(read(profile/L"profile-key.dpapi")==key && read(encrypted)==cipher && read(sibling)=="Other game unchanged");f.unchanged();f.keep=false;
    }else if(scenario=="authentication"){
        Fixture f(false);write(f.source,"Current local save");
        const auto result=saveborne::recover_profile_snapshot(f.profile,f.request("restore",",\"recovery_key\":\""+std::string(64,'1')+"\",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\"wrong\""));check(result.code==80);check(read(f.source)=="Current local save");check(!fs::exists(f.profile/L"RecoveryJobs"));f.unchanged();
    }else if(scenario=="original-key" || scenario=="original-settings"){
        Fixture f(false);const auto windows=f.root/L"WindowsProfile",destination=f.root/L"NewWindows/slot.sav";write(destination,"Existing Windows save");
        auto config=read(f.root/L"original.json");const auto key_at=config.find(std::string(64,'0'));check(key_at!=std::string::npos);config.replace(key_at,64,std::string(64,'1'));
        const auto path_at=config.find(quote(f.source));check(path_at!=std::string::npos);config.replace(path_at,quote(f.source).size(),quote(destination));const auto settings=f.root/L"windows.json";write(settings,config);check(saveborne::import_profile(settings,windows).code==0);
        const auto exported=f.root/L"current-key.txt";check(saveborne::export_profile_recovery_key(windows,exported,true).code==0);const auto export_before=read(exported),windows_key=read(windows/L"profile-key.dpapi");
        check(saveborne::recover_profile_snapshot(windows,f.request("preview")).code==80);
        const auto key_file=f.root/L"creating-device-key.txt";write(key_file,std::string(64,'0'));
        const auto original=std::string(scenario=="original-key"?",\"original_key\":":",\"original_settings\":")+quote(scenario=="original-key"?key_file:f.root/L"original.json");
        const auto preview=saveborne::recover_profile_snapshot(windows,f.request("preview",original));status(preview);check(preview.json.find(L"\"mapped\":true")!=std::wstring::npos);
        const auto result=saveborne::recover_profile_snapshot(windows,f.request("restore",original+",\"confirmed\":true,\"ids\":[\"custom:fixture\"],\"expected\":\""+field(preview.json,L"expected")+"\""));status(result);check(read(destination)==f.original);check(read(f.source)==f.original);
        check(read(windows/L"profile-key.dpapi")==windows_key && read(exported)==export_before);check(saveborne::confirm_profile_recovery_key_file(windows,exported,true).code==0);f.unchanged();
    }else if(scenario=="long-path"){
        Fixture f(false);const auto base=f.root/L"long-path-owned-fixture";auto deep=base;
        while(deep.wstring().size()<310)deep/=L"portable-install-with-a-long-directory-name";
        check(deep.is_absolute() && deep.wstring().starts_with(f.root.wstring()+L"\\"));
        fs::create_directories(saveborne::native_local_path(deep));
        const auto source=deep/L"source.sav",occupied=deep/L"occupied.sav",destination=deep/L"0";
        write(saveborne::native_local_path(source),"Long-path save bytes");write(saveborne::native_local_path(occupied),"Keep existing bytes");
        {saveborne::PinnedLocalDirectory pins;check(pins.open(deep));}
        {saveborne::PinnedLocalDirectory pins;check(pins.open(fs::path(deep.generic_wstring())));}
        {saveborne::detail::RestorePins pins;const auto missing=(deep/L"private-journals/nested").wstring();
            check(saveborne::detail::pin_recovery_path(&pins,missing.data(),missing.size(),0)==0);}
        std::vector<HANDLE> leases;
        check(!saveborne::anchored_recovery_rename(source,occupied,leases));
        check(read(saveborne::native_local_path(occupied))=="Keep existing bytes");
        check(saveborne::anchored_recovery_rename(source,destination,leases));
        check(read(saveborne::native_local_path(destination))=="Long-path save bytes");
        check(!fs::exists(saveborne::native_local_path(source)));
        check(saveborne::anchored_recovery_rename(destination,source,leases));
        for(const auto handle:leases)CloseHandle(handle);
        check(read(saveborne::native_local_path(source))=="Long-path save bytes");
        for(const auto* unsafe_path:{L"relative\\path",L"C:\\unsafe\\..\\name",L"\\\\server\\share\\file",L"\\\\?\\C:\\device-path",L"C:\\unsafe\\CON"}){
            bool refused=false;try{(void)saveborne::native_local_path(unsafe_path);}catch(...){refused=true;}check(refused);
        }
        f.unchanged();
        // Only this fixture's explicitly checked, generated child is removed.
        check(base.is_absolute() && base.parent_path()==f.root);fs::remove_all(saveborne::native_local_path(base));
    }else if(scenario=="safety"){
        Fixture f(false);const auto occupied=f.root/L"occupied.sav";write(occupied,"Existing destination");std::vector<HANDLE> leases;
        // The shared no-replace helper must accept one-character destinations
        // too, while still refusing to replace an occupied name.
        const auto short_source=f.root/L"short-source.dat";write(short_source,"Short-name bytes");write(f.root/L"b","Keep occupied short name");
        {saveborne::PinnedLocalDirectory parent;check(parent.open(f.root,true));HANDLE file=INVALID_HANDLE_VALUE;check(saveborne::open_relative_file(parent.leaf_handle(),short_source.filename(),DELETE|FILE_READ_ATTRIBUTES,FILE_SHARE_READ,1,nullptr,file));
            const bool renamed=saveborne::rename_relative_no_replace(file,parent.leaf_handle(),L"a");const bool replaced=saveborne::rename_relative_no_replace(file,parent.leaf_handle(),L"b");CloseHandle(file);check(renamed && !replaced);}
        check(read(f.root/L"a")=="Short-name bytes" && read(f.root/L"b")=="Keep occupied short name");
        check(!saveborne::anchored_recovery_rename(f.source,occupied,leases));check(read(occupied)=="Existing destination" && read(f.source)==f.original);
        const auto alias=f.root/L"linked.sav";check(CreateHardLinkW(alias.c_str(),f.source.c_str(),nullptr)!=FALSE);
        check(!saveborne::anchored_recovery_rename(f.source,f.root/L"new.sav",leases));check(!fs::exists(f.root/L"new.sav"));check(read(alias)==f.original);for(const auto handle:leases)CloseHandle(handle);f.unchanged();
    }else check(false);
    std::cout<<"Recovery "<<scenario<<" fixture passed.\n";return 0;
}catch(...){return 1;}}
