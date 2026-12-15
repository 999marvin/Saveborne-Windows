#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include "profile_jobs.h"
#include "profile_key.h"
#include <fstream>
#include <iostream>
#include <iterator>
#include <source_location>
#include <stdexcept>
#include <vector>
namespace fs=std::filesystem;
void require(bool ok,std::source_location at=std::source_location::current()){if(!ok){std::cerr<<"Onboarding assertion "<<at.line()<<'\n';throw std::runtime_error("fixture failed");}}
std::vector<char> read(fs::path const& path){std::ifstream input(path,std::ios::binary);require(input.good());return {std::istreambuf_iterator<char>(input),{}};}
void write(fs::path const& path,std::string const& text){std::ofstream output(path,std::ios::binary);output<<text;output.close();require(output.good());}
struct Fixture {
    fs::path root;
    Fixture(){root=fs::temp_directory_path()/(L"saveborne-onboard-native-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(fs::create_directory(root));}
    ~Fixture(){const auto resolved=fs::canonical(root);if(resolved.parent_path()!=fs::canonical(fs::temp_directory_path()) || !root.filename().wstring().starts_with(L"saveborne-onboard-native-"))std::terminate();fs::remove_all(root);}
};
int main(int argc,char** argv){try{
    require(argc==2);Fixture f;const auto first=f.root/L"First",second=f.root/L"Second",copy=f.root/L"copy.key";
    if(std::string(argv[1])=="enroll"){
        require(saveborne::create_profile(first).code==0);
        require(saveborne::export_profile_recovery_key(first,copy,true).code==0);
        const auto original=read(copy),first_storage=read(first/L"profile-key.dpapi");
        require(saveborne::create_profile_from_recovery_file(second,copy,true).code==0);
        require(saveborne::confirm_profile_recovery_key_file(second,copy,true).code==0);
        const auto second_storage=read(second/L"profile-key.dpapi");require(second_storage!=first_storage);
        const auto other_copy=f.root/L"second-copy.key";
        require(saveborne::export_profile_recovery_key(second,other_copy,true).code==0);
        require(read(other_copy)==original && read(copy)==original && read(first/L"profile-key.dpapi")==first_storage);
        require(saveborne::create_profile_from_recovery_file(second,copy,true).code==5);
        require(read(second/L"profile-key.dpapi")==second_storage);
        std::cout<<"Two native profiles reuse the exported backup identity with independent DPAPI storage.\n";
    }else{
        require(std::string(argv[1])=="refuse");write(copy,std::string(64,'a'));
        require(saveborne::create_profile_from_recovery_file(second,copy,false).code==60 && !fs::exists(second));
        write(copy,"not a recovery key");require(saveborne::create_profile_from_recovery_file(second,copy,true).code==71);
        require(!fs::exists(second));
        write(copy,std::string(64,'a'));fs::create_hard_link(copy,f.root/L"linked.key");
        require(saveborne::create_profile_from_recovery_file(first,copy,true).code==72 && !fs::exists(first));
        fs::remove(f.root/L"linked.key");
        require(saveborne::create_profile_from_recovery_file(second,copy,true).code==0);
        require(saveborne::confirm_profile_recovery_key_file(second,copy,true).code==0);
        std::cout<<"Missing consent, malformed and linked sources leave no partial profile; valid retry succeeds.\n";
    }
    return 0;
}catch(...){return 1;}}
