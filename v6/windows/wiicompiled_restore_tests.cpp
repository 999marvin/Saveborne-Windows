#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <bcrypt.h>
#include "profile_jobs.h"
#include "profile_key.h"
#include "profile_store.h"
#include "windows_fs_safety.h"
#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>
#include <source_location>
#include <stdexcept>
#include <vector>
namespace fs=std::filesystem;
void require(bool ok,std::source_location at=std::source_location::current()){if(!ok){std::cerr<<"Whole-store fixture assertion "<<at.line()<<'\n';throw std::runtime_error("fixture failed");}}
std::string quote(fs::path const& path){std::string out="\"";for(auto c:path.u8string()){if(c=='\\'||c=='\"')out+='\\';out+=static_cast<char>(c);}return out+'\"';}
void write(fs::path const& path,std::string const& bytes){fs::create_directories(path.parent_path());std::ofstream file(path,std::ios::binary);file<<bytes;file.close();require(file.good());}
std::string read(fs::path const& path){std::ifstream file(path,std::ios::binary);require(file.good());return {std::istreambuf_iterator<char>(file),{}};}
std::string ascii(std::wstring const& value){std::string out;for(auto c:value){require(c<=127);out+=static_cast<char>(c);}return out;}
std::string field(std::wstring const& json,std::wstring const& key){const auto at=json.find(L"\""+key+L"\":\"");require(at!=std::wstring::npos);const auto begin=at+key.size()+4;return ascii(json.substr(begin,json.find(L'"',begin)-begin));}
std::string revision(std::wstring const& json){const auto at=json.find(L"\"revision\":{");require(at!=std::wstring::npos);const auto begin=at+11;return ascii(json.substr(begin,json.find(L'}',begin)-begin+1));}
struct Pins {
    std::vector<std::unique_ptr<saveborne::PinnedLocalDirectory>> parents,destinations;
    std::vector<HANDLE> files,mutation_parents;unsigned calls=0,fail_on=0,process_calls=0,start_after=0;bool running=false;
    ~Pins(){for(auto h:files)CloseHandle(h);for(auto h:mutation_parents)CloseHandle(h);}
};
std::uint32_t processes(void* context,const wchar_t*,std::size_t,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t){auto& state=*static_cast<Pins*>(context);++state.process_calls;return state.running || (state.start_after && state.process_calls>=state.start_after)?1u:0u;}
std::uint32_t pin(void* context,const wchar_t* text,std::size_t length,std::uint32_t mode){
    try{
        auto& state=*static_cast<Pins*>(context);const fs::path path(std::wstring(text,length));
        if(mode==2){auto parent=std::make_unique<saveborne::PinnedLocalDirectory>();if(!parent->open(path))return 1;state.parents.push_back(std::move(parent));return 0;}
        if(mode==1){auto parent=std::make_unique<saveborne::PinnedLocalDirectory>();if(!parent->open(path.parent_path()))return 1;HANDLE file=INVALID_HANDLE_VALUE;if(!saveborne::open_relative_file(parent->leaf_handle(),path.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,file))return 1;state.files.push_back(file);state.parents.push_back(std::move(parent));return 0;}
        if(mode!=0)return 1;auto existing=path;std::vector<fs::path> missing;
        while(GetFileAttributesW(existing.c_str())==INVALID_FILE_ATTRIBUTES){const auto code=GetLastError();if(code!=ERROR_FILE_NOT_FOUND && code!=ERROR_PATH_NOT_FOUND)return 1;if(existing==existing.root_path() || !saveborne::local_file_component_valid(existing.filename()))return 1;missing.push_back(existing.filename());existing=existing.parent_path();}
        auto root=std::make_unique<saveborne::PinnedLocalDirectory>();if(!root->open(existing))return 1;state.destinations.push_back(std::move(root));
        for(auto leaf=missing.rbegin();leaf!=missing.rend();++leaf){existing/=*leaf;if(!CreateDirectoryW(existing.c_str(),nullptr) && GetLastError()!=ERROR_ALREADY_EXISTS)return 1;auto parent=std::make_unique<saveborne::PinnedLocalDirectory>();if(!parent->open(existing))return 1;state.destinations.push_back(std::move(parent));}return 0;
    }catch(...){return 1;}
}
std::uint32_t rename_entry(void* context,const wchar_t* from,std::size_t from_length,const wchar_t* to,std::size_t to_length){
    auto& state=*static_cast<Pins*>(context);if(++state.calls==state.fail_on)return 1;state.destinations.clear();
    return saveborne::anchored_recovery_rename(fs::path(std::wstring(from,from_length)),fs::path(std::wstring(to,to_length)),state.mutation_parents)?0u:1u;
}
struct Fixture {
    fs::path root,profile,source_save,source_nand,dest_save,dest_nand,encrypted,checksum;std::string scan,key_before,cipher_before;
    saveborne::ProfileKey key;
    Fixture(){
        unsigned char bytes[16]{};require(BCryptGenRandom(nullptr,bytes,16,BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);std::wstring name=L"saveborne-whole-store-test-";for(auto b:bytes){name+=L"0123456789abcdef"[b>>4];name+=L"0123456789abcdef"[b&15];}root=fs::temp_directory_path()/name;require(fs::create_directory(root));
        profile=root/L"Profile";source_save=root/L"Source/save";source_nand=root/L"Source/NAND";
        const auto roaming=root/L"Windows/Roaming",wizard=roaming/L"CT-MKWII";dest_save=wizard/L"RetroRewind/riivolution/save";dest_nand=wizard/L"Recomp/UserData/NAND";
        write(source_save/L"RetroWFC/RMCP/rksys.dat","backed-up profiles");write(source_save/L"AnotherMod/nested.bin","another mod");write(source_nand/L"shared2/Pulsar/RetroRewind6/RRRating.pul","backed-up VR");write(source_nand/L"title/other/.hidden","other NAND data");fs::create_directory(source_nand/L"empty");
        write(dest_save/L"old.bin","original local save");write(dest_nand/L"old.bin","original local NAND");write(wizard/L"config.json","{\"EnableRecomp\":true}");
        const auto config=root/L"fixture.json";write(config,"{\"config_version\":4,\"cloud\":{\"recovery_key\":\""+std::string(64,'0')+"\"},\"path_overrides\":{\"dolphin:retrorewind\":"+quote(source_save)+",\"saveborne-companion:dolphin:retrorewind:nand\":"+quote(source_nand)+"}}");require(saveborne::import_profile(config,profile).code==0);require(saveborne::load_profile_key(profile,key)==saveborne::KeyStatus::ok);key_before=read(profile/L"profile-key.dpapi");
        const auto request="{\"source\":{\"id\":\"dolphin:retrorewind\",\"name\":\"Retro Rewind\",\"emulator\":\"WiiCompiled\",\"kind\":\"DIR\",\"enabled\":true,\"path\":"+quote(source_save)+"},\"created_at\":\"2026-12-04T00:00:00Z\",\"device\":\"Synthetic fixture\"}";
        std::vector<wchar_t> output(65536);const auto wide=profile.wstring();Pins state;require(saveborne_profile_backup(wide.data(),wide.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),processes,&state,output.data(),output.size())==0);
        encrypted=profile/L"Backups/snapshots"/field(output.data(),L"id")/L"snapshot.enc";checksum=encrypted;checksum+=L".sha256";cipher_before=read(encrypted);
        const auto view=saveborne::profile_target_settings(profile,"{\"action\":\"read\"}");require(view.code==0);
        const auto change="{\"action\":\"edit\",\"expected_revision\":"+revision(view.json)+",\"change\":{\"operation\":\"batch\",\"changes\":[{\"operation\":\"path_override\",\"id\":\"dolphin:retrorewind\",\"kind\":\"DIR\",\"path\":"+quote(dest_save)+"},{\"operation\":\"path_override\",\"id\":\"saveborne-companion:dolphin:retrorewind:nand\",\"kind\":\"DIR\",\"path\":"+quote(dest_nand)+"}]}}";require(saveborne::profile_target_settings(profile,change).code==0);
        scan="{\"locations\":{\"documents\":"+quote(root/L"EmptyDocuments")+",\"roaming\":"+quote(roaming)+",\"local\":"+quote(root/L"EmptyLocal")+"}}";
    }
    ~Fixture(){const auto resolved=fs::canonical(root),expected=fs::canonical(fs::temp_directory_path())/root.filename();if(resolved!=expected || !root.filename().wstring().starts_with(L"saveborne-whole-store-test-"))std::terminate();fs::remove_all(root);}
    saveborne::ProfileJobResult call(std::string const& request,bool running=false,unsigned fail_on=0,unsigned start_after=0){saveborne::PinnedLocalDirectory guard;require(guard.open(profile));Pins state;state.running=running;state.fail_on=fail_on;state.start_after=start_after;const auto wide=profile.wstring(),home=root.wstring();std::vector<wchar_t> output(1048576);const auto code=saveborne_profile_recovery(wide.data(),wide.size(),key.data(),key.size(),home.data(),home.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),processes,pin,rename_entry,&state,output.data(),output.size());if(code)std::cerr<<"Whole-store status "<<code<<'\n';return {code,code==0?std::wstring(output.data()):std::wstring{}};}
    std::string request(std::string const& action,std::string const& extra=""){return "{\"action\":\""+action+"\",\"snapshot\":"+quote(encrypted)+",\"checksum\":"+quote(checksum)+",\"scan\":"+scan+extra+"}";}
    std::string restore(std::wstring const& preview,bool partial=false){return request("restore",",\"confirmed\":true,\"ids\":[\"dolphin:retrorewind\""+std::string(partial?"":",\"saveborne-companion:dolphin:retrorewind:nand\"")+"],\"expected\":\""+field(preview,L"expected")+"\"");}
    void originals(){require(read(dest_save/L"old.bin")=="original local save");require(read(dest_nand/L"old.bin")=="original local NAND");}
    void unchanged(){require(read(profile/L"profile-key.dpapi")==key_before);require(read(encrypted)==cipher_before);require(read(source_save/L"RetroWFC/RMCP/rksys.dat")=="backed-up profiles");require(read(source_nand/L"shared2/Pulsar/RetroRewind6/RRRating.pul")=="backed-up VR");}
};
int main(int argc,char** argv){try{
    require(argc==2);const std::string scenario=argv[1];Fixture f;
    if(scenario=="locations"){
        f.profile=f.root/L"SecondDevice";const auto settings=f.root/L"second-device.json";write(settings,"{\"config_version\":4,\"cloud\":{\"recovery_key\":\""+std::string(64,'0')+"\"}}");require(saveborne::import_profile(settings,f.profile).code==0);require(saveborne::load_profile_key(f.profile,f.key)==saveborne::KeyStatus::ok);f.key_before=read(f.profile/L"profile-key.dpapi");
        f.dest_save=f.root/L"NewLocation/save";f.dest_nand=f.root/L"NewLocation/NAND";fs::create_directories(f.dest_save.parent_path());
        f.scan="{\"locations\":{\"documents\":"+quote(f.root/L"EmptyDocuments")+",\"roaming\":"+quote(f.root/L"EmptyRoaming")+",\"local\":"+quote(f.root/L"EmptyLocal")+"}}";
        auto preview=f.call(f.request("preview"));require(preview.code==0 && preview.json.find(L"\"mapped\":true")==std::wstring::npos);
        const auto mapping=",\"confirmed\":true,\"expected\":\""+field(preview.json,L"expected")+"\",\"destinations\":{\"dolphin:retrorewind\":"+quote(f.dest_save)+",\"saveborne-companion:dolphin:retrorewind:nand\":"+quote(f.dest_nand)+"}";
        const auto partial=",\"confirmed\":true,\"expected\":\""+field(preview.json,L"expected")+"\",\"destinations\":{\"dolphin:retrorewind\":"+quote(f.dest_save)+"}";
        require(f.call(f.request("register_locations",partial)).code==95);require(!fs::exists(f.dest_save) && !fs::exists(f.dest_nand));
        require(f.call(f.request("register_locations",mapping)).code==0);require(!fs::exists(f.dest_save) && !fs::exists(f.dest_nand));
        require(f.call(f.restore(preview.json)).code==84);
        preview=f.call(f.request("preview"));require(preview.code==0 && preview.json.find(L"\"mapped\":false")==std::wstring::npos);
        const auto restored=f.call(f.restore(preview.json));require(restored.code==0);
        require(read(f.dest_save/L"RetroWFC/RMCP/rksys.dat")=="backed-up profiles");require(read(f.dest_save/L"AnotherMod/nested.bin")=="another mod");require(read(f.dest_nand/L"shared2/Pulsar/RetroRewind6/RRRating.pul")=="backed-up VR");require(read(f.dest_nand/L"title/other/.hidden")=="other NAND data");require(fs::is_directory(f.dest_nand/L"empty"));
        require(f.call("{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+field(restored.json,L"job")+"\"}").code==0);require(!fs::exists(f.dest_save) && !fs::exists(f.dest_nand));f.unchanged();std::cout<<"Paired destination setup passed.\n";return 0;
    }
    auto preview=f.call(f.request("preview"));require(preview.code==0);require(preview.json.find(L"\"mapped\":false")==std::wstring::npos);f.originals();
    if(scenario=="refusal"){
        require(f.call(f.restore(preview.json,true)).code==82);f.originals();require(f.call(f.restore(preview.json),true).code==86);f.originals();
        const auto view=saveborne::profile_target_settings(f.profile,"{\"action\":\"read\"}");require(view.code==0);require(saveborne::profile_target_settings(f.profile,"{\"action\":\"edit\",\"expected_revision\":"+revision(view.json)+",\"change\":{\"operation\":\"path_override\",\"id\":\"saveborne-companion:dolphin:retrorewind:nand\",\"kind\":\"DIR\",\"path\":null}}").code==0);
        preview=f.call(f.request("preview"));require(preview.code==0 && preview.json.find(L"\"mapped\":true")==std::wstring::npos);f.originals();
    }else if(scenario=="writer-start"){
        require(f.call(f.restore(preview.json),false,0,7).code==91);
        require(read(f.dest_nand/L"old.bin")=="original local NAND");require(!fs::exists(f.dest_save));
        std::string job;for(const auto& item:fs::directory_iterator(f.profile/L"RecoveryJobs"))if(item.path().extension()==L".json")job=item.path().stem().string();require(!job.empty());
        require(f.call("{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+job+"\"}").code==0);f.originals();
    }else if(scenario=="interrupted"){
        const auto result=f.call(f.restore(preview.json),false,3);require(result.code!=0);f.originals();
    }else if(scenario=="complete" || scenario=="edited"){
        const auto result=f.call(f.restore(preview.json));if(result.code)std::cerr<<"Whole-store restore status "<<result.code<<'\n';require(result.code==0);
        require(read(f.dest_save/L"RetroWFC/RMCP/rksys.dat")=="backed-up profiles");require(read(f.dest_save/L"AnotherMod/nested.bin")=="another mod");require(read(f.dest_nand/L"title/other/.hidden")=="other NAND data");require(fs::is_directory(f.dest_nand/L"empty"));require(!fs::exists(f.dest_save/L"old.bin") && !fs::exists(f.dest_nand/L"old.bin"));
        if(scenario=="edited")write(f.dest_nand/L"title/other/.hidden","new local progress");
        const auto rollback=f.call("{\"action\":\"rollback\",\"confirmed\":true,\"job\":\""+field(result.json,L"job")+"\"}");
        if(scenario=="edited"){require(rollback.code==87);require(read(f.dest_nand/L"title/other/.hidden")=="new local progress");require(read(f.dest_save/L"RetroWFC/RMCP/rksys.dat")=="backed-up profiles");}
        else{require(rollback.code==0);f.originals();}
    }else require(false);
    f.unchanged();std::cout<<"Whole-store "<<scenario<<" fixture passed\n";return 0;
}catch(...){return 1;}}
