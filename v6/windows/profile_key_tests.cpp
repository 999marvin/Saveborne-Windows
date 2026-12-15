#include "profile_key.h"
#include "profile_store.h"
#include "windows_fs_safety.h"
#include <Windows.h>
#include <bcrypt.h>
#include <algorithm>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <source_location>
#include <vector>

namespace fs = std::filesystem;
using saveborne::KeyStatus;
void require(bool condition, std::source_location where = std::source_location::current()) {
    if (!condition) { std::cerr << "Regression assertion line " << where.line() << ", Windows status " << GetLastError() << ".\n";
        throw std::runtime_error("Profile-key regression failed"); }
}
struct Fixture {
    fs::path root;
    Fixture() {
        std::array<unsigned char,16> nonce{};
        require(BCryptGenRandom(nullptr,nonce.data(),static_cast<ULONG>(nonce.size()),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);
        std::wstring name=L"saveborne-key-test-";
        for (auto byte:nonce) { name += L"0123456789abcdef"[byte>>4];name += L"0123456789abcdef"[byte&15]; }
        root=fs::temp_directory_path()/name;require(fs::create_directory(root));
    }
    ~Fixture() {
        // Recursive cleanup is limited to this verified, owned synthetic tree.
        const auto expected=fs::canonical(fs::temp_directory_path())/root.filename();
        if (fs::canonical(root)!=expected || !root.filename().wstring().starts_with(L"saveborne-key-test-")) std::terminate();
        fs::remove_all(root);
    }
};
std::vector<unsigned char> read_file(const fs::path& path) {
    std::ifstream input(path,std::ios::binary);
    require(input.good());return {std::istreambuf_iterator<char>(input),std::istreambuf_iterator<char>()};
}
void corrupt_file(const fs::path& path) {
    auto file=CreateFileW(path.c_str(),GENERIC_WRITE,0,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
    require(file!=INVALID_HANDLE_VALUE);const unsigned char corrupt=0;DWORD written=0;
    const auto ok=WriteFile(file,&corrupt,1,&written,nullptr) && written==1 && FlushFileBuffers(file);
    CloseHandle(file);require(ok);
}
void round_trip_and_native_rust_migration() {
    Fixture fixture;saveborne::ProfileKey first,second,existing;
    require(saveborne::load_profile_key(fixture.root,second)==KeyStatus::missing);
    require(!fs::exists(fixture.root/L"profile-key.dpapi"));
    require(saveborne::create_profile_key(fixture.root,first)==KeyStatus::ok);
    const auto bytes=read_file(fixture.root/L"profile-key.dpapi");
    require(std::search(bytes.begin(),bytes.end(),first.data(),first.data()+first.size())==bytes.end());
    require(saveborne::load_profile_key(fixture.root,second)==KeyStatus::ok);
    require(std::equal(first.data(),first.data()+first.size(),second.data()));
    require(saveborne::create_profile_key(fixture.root,existing)==KeyStatus::already_exists);
    require(read_file(fixture.root/L"profile-key.dpapi")==bytes);

    const auto legacy=fixture.root/L"legacy-config.json";
    {std::ofstream file(legacy);file << R"({"config_version":4,"server":{"token":"synthetic-only-server-credential"},"cloud":{"recovery_key":"synthetic-only-backup-recovery-key"},"enabled_targets":{"xemu:hdd":false}})";}
    const auto source_before=read_file(legacy);
    const auto parent=fixture.root.wstring();const auto source=legacy.wstring();std::uint64_t sequence=0;
    require(saveborne_profile_verify(parent.data(),parent.size(),second.data(),second.size(),&sequence)==3);
    require(!fs::exists(fixture.root/L"saveborne-config-v1"));
    require(saveborne_profile_import(source.data(),source.size(),parent.data(),parent.size(),first.data(),first.size(),&sequence)==0 && sequence==1);
    require(saveborne_profile_verify(parent.data(),parent.size(),second.data(),second.size(),&sequence)==0 && sequence==1);
    require(saveborne_profile_import(source.data(),source.size(),parent.data(),parent.size(),first.data(),first.size(),&sequence)==5);
    require(saveborne::create_profile_key(fixture.root,existing)==KeyStatus::profile_exists);
    require(read_file(legacy)==source_before);require(read_file(fixture.root/L"profile-key.dpapi")==bytes);
    Fixture other;saveborne::ProfileKey unrelated;
    require(saveborne::create_profile_key(other.root,unrelated)==KeyStatus::ok);
    require(saveborne_profile_verify(parent.data(),parent.size(),unrelated.data(),unrelated.size(),&sequence)==4);
    corrupt_file(fixture.root/L"profile-key.dpapi");const auto corrupted=read_file(fixture.root/L"profile-key.dpapi");
    require(saveborne::load_profile_key(fixture.root,existing)==KeyStatus::invalid_key_file);
    require(saveborne::create_profile_key(fixture.root,existing)==KeyStatus::profile_exists);
    require(read_file(fixture.root/L"profile-key.dpapi")==corrupted);
}
void unsafe_locations_and_parent_replacement() {
    Fixture fixture;saveborne::ProfileKey key;
    const auto export_parent=fixture.root/L"export";fs::create_directory(export_parent);
    const auto export_path=export_parent/L"recovery.key";
    {
        saveborne::RecoveryKeyFile output;require(output.create(export_path)==KeyStatus::ok);
        require(saveborne::ordinary_file(output.get()));
        // Exclusive destination and pinned parent survive for the entire write.
        const auto other=CreateFileW(export_path.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,0,nullptr);
        require(other==INVALID_HANDLE_VALUE);
        require(!MoveFileExW(export_parent.c_str(),(fixture.root/L"moved-export").c_str(),0));
        require(!CreateHardLinkW((export_parent/L"alias.key").c_str(),export_path.c_str(),nullptr));
    }
    {saveborne::RecoveryKeyFile output;require(output.create(export_path)==KeyStatus::already_exists);}
    require(saveborne::create_profile_key(fixture.root/L".."/fixture.root.filename(),key)==KeyStatus::unsafe_path);
    require(saveborne::create_profile_key(fs::path(L"relative-directory"),key)==KeyStatus::unsafe_path);
    const auto folder=fixture.root/L"pinned";fs::create_directory(folder);
    {saveborne::PinnedLocalDirectory guard;require(guard.open(folder));
     require(!MoveFileExW(folder.c_str(),(fixture.root/L"moved").c_str(),0));}
    require(MoveFileExW(folder.c_str(),(fixture.root/L"moved").c_str(),0)!=FALSE);
    const auto profile=fixture.root/L"saveborne-config-v1";fs::create_directory(profile);
    require(saveborne::create_profile_key(fixture.root,key)==KeyStatus::profile_exists);
    require(!fs::exists(fixture.root/L"profile-key.dpapi"));
}
void redirects_and_hardlinks_are_not_key_locations() {
    Fixture fixture;saveborne::ProfileKey first,second;
    const auto target=fixture.root/L"target";fs::create_directory(target);
    const auto junction=fixture.root/L"junction";
    wchar_t system[MAX_PATH]{};require(GetSystemDirectoryW(system,MAX_PATH)!=0);
    const auto executable=fs::path(system)/L"cmd.exe";
    auto command=std::wstring(L"cmd.exe /c mklink /J \"")+junction.wstring()+L"\" \""+target.wstring()+L"\"";
    STARTUPINFOW startup{};startup.cb=sizeof(startup);PROCESS_INFORMATION process{};
    require(CreateProcessW(executable.c_str(),command.data(),nullptr,nullptr,FALSE,CREATE_NO_WINDOW,nullptr,nullptr,&startup,&process)!=FALSE);
    const auto waited=WaitForSingleObject(process.hProcess,10000);DWORD code=1;GetExitCodeProcess(process.hProcess,&code);
    if (waited!=WAIT_OBJECT_0) {
        TerminateProcess(process.hProcess,1);
        if (WaitForSingleObject(process.hProcess,5000)!=WAIT_OBJECT_0) std::terminate();
    }
    CloseHandle(process.hThread);CloseHandle(process.hProcess);
    const bool created=waited==WAIT_OBJECT_0 && code==0;
    const auto status=created?saveborne::create_profile_key(junction,first):KeyStatus::access_failed;
    // Remove only the owned junction before any recursive fixture cleanup.
    const bool unlinked=RemoveDirectoryW(junction.c_str())!=FALSE;
    require(created && unlinked && status==KeyStatus::unsafe_path);
    require(!fs::exists(target/L"profile-key.dpapi"));
    require(saveborne::create_profile_key(target,first)==KeyStatus::ok);
    require(CreateHardLinkW((target/L"alias.dpapi").c_str(),(target/L"profile-key.dpapi").c_str(),nullptr)!=FALSE);
    require(saveborne::load_profile_key(target,second)==KeyStatus::unsafe_path);
    require(DeleteFileW((target/L"alias.dpapi").c_str())!=FALSE);
    require(saveborne::load_profile_key(target,second)==KeyStatus::ok);
}
int main() {
    try {round_trip_and_native_rust_migration();unsafe_locations_and_parent_replacement();redirects_and_hardlinks_are_not_key_locations();
        std::cout << "3 native profile regression batches passed (isolated fixtures only).\n";return 0;
    } catch (...) {std::cerr << "Native profile regression failed; no secret values were printed.\n";return 1;}
}
