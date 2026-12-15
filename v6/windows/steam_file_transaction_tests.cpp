#include "steam_file_transaction.h"
#include "profile_key.h"
#include <winternl.h>
#include <bcrypt.h>
#include <fstream>
#include <iostream>
#include <source_location>
#include <stdexcept>
#include <winioctl.h>
#include <cstring>
extern "C" NTSTATUS NTAPI NtSetInformationFile(HANDLE,PIO_STATUS_BLOCK,PVOID,ULONG,FILE_INFORMATION_CLASS);
namespace fs=std::filesystem;
using saveborne::SteamFileStatus;
using Bytes=std::vector<std::uint8_t>;
void require(bool condition,std::source_location where=std::source_location::current()) {
    if(!condition) {std::cerr<<"Steam transaction assertion line "<<where.line()<<", Windows status "<<GetLastError()<<".\n";throw std::runtime_error("Synthetic Steam transaction regression");}
}
struct Fixture {
    fs::path root,target;
    Fixture() {unsigned char random[16]{};require(BCryptGenRandom(nullptr,random,sizeof(random),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);std::wstring name=L"saveborne-steam-transaction-test-";for(const auto b:random) {name+=L"0123456789abcdef"[b>>4];name+=L"0123456789abcdef"[b&15];}root=fs::temp_directory_path()/name;require(fs::create_directory(root));require(fs::create_directory(root/L"config"));target=root/L"config"/L"shortcuts.vdf";}
    ~Fixture() {if(fs::canonical(root)!=fs::canonical(fs::temp_directory_path())/root.filename() || !root.filename().wstring().starts_with(L"saveborne-steam-transaction-test-")) std::terminate();fs::remove_all(root);}
};
const Bytes original={'o','r','i','g','i','n','a','l'},replacement={'n','e','w'},foreign={'f','o','r','e','i','g','n'};
void write(const fs::path& path,const Bytes& bytes) {std::ofstream file(path,std::ios::binary);require(file.good());file.write(reinterpret_cast<const char*>(bytes.data()),static_cast<std::streamsize>(bytes.size()));file.close();require(file.good());}
Bytes read(const fs::path& path) {std::ifstream file(path,std::ios::binary);require(file.good());return {std::istreambuf_iterator<char>(file),std::istreambuf_iterator<char>()};}
void successful_publication_retains_original_without_in_place_writes() {
    Fixture f;write(f.target,original);fs::path backup;
    {saveborne::SteamFileTransaction transaction;
        require(transaction.open(f.target)==SteamFileStatus::ok);
        require(transaction.stage(std::string(32,'1'),replacement)==SteamFileStatus::ok);
        backup=transaction.retained_original();
        require(transaction.publish(transaction.identity(),transaction.original())==SteamFileStatus::ok);
    }
    require(read(f.target)==replacement && read(backup)==original);
}
void rollback_restores_original_and_retains_replacement() {
    Fixture f;write(f.target,original);fs::path returned;
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok);require(transaction.stage(std::string(32,'2'),replacement)==SteamFileStatus::ok);returned=transaction.returned_replacement();require(transaction.publish(transaction.identity(),transaction.original())==SteamFileStatus::ok);require(transaction.rollback()==SteamFileStatus::rolled_back);}
    require(read(f.target)==original && read(returned)==replacement);
}
void missing_original_and_wrong_expected_state_are_preserved() {
    Fixture f;fs::path returned;
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok && !transaction.original());require(transaction.stage(std::string(32,'3'),replacement)==SteamFileStatus::ok);auto wrong=transaction.identity();wrong[0]^=1;require(transaction.publish(wrong,std::nullopt)==SteamFileStatus::changed);require(!fs::exists(f.target));require(transaction.publish(transaction.identity(),std::nullopt)==SteamFileStatus::ok);returned=transaction.returned_replacement();require(transaction.rollback()==SteamFileStatus::rolled_back);}
    require(!fs::exists(f.target) && read(returned)==replacement);
}
bool cancel_after_old_move(void*,saveborne::SteamFileStep step) noexcept {return step!=saveborne::SteamFileStep::original_retained;}
void cancellation_after_first_move_restores_original() {
    Fixture f;write(f.target,original);fs::path pending;
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok);require(transaction.stage(std::string(32,'4'),replacement)==SteamFileStatus::ok);pending=transaction.staged_path();require(transaction.publish(transaction.identity(),transaction.original(),cancel_after_old_move)==SteamFileStatus::cancelled);}
    require(read(f.target)==original && read(pending)==replacement);
}
struct Race {fs::path target;bool created=false;};
bool create_foreign_target(void* context,saveborne::SteamFileStep step) noexcept {
    if(step!=saveborne::SteamFileStep::original_retained) return true;
    auto& race=*static_cast<Race*>(context);const auto file=CreateFileW(race.target.c_str(),GENERIC_WRITE,0,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr);
    if(file==INVALID_HANDLE_VALUE) return false;DWORD written=0;race.created=WriteFile(file,foreign.data(),static_cast<DWORD>(foreign.size()),&written,nullptr) && written==foreign.size() && FlushFileBuffers(file);CloseHandle(file);return race.created;
}
void concurrent_target_is_not_overwritten_during_failed_rollback() {
    Fixture f;write(f.target,original);Race race{f.target};fs::path backup,pending;
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok);require(transaction.stage(std::string(32,'5'),replacement)==SteamFileStatus::ok);backup=transaction.retained_original();pending=transaction.staged_path();require(transaction.publish(transaction.identity(),transaction.original(),create_foreign_target,&race)==SteamFileStatus::recovery_required);require(race.created);}
    require(read(f.target)==foreign && read(backup)==original && read(pending)==replacement);
}
void exclusive_leases_and_hard_link_rejection() {
    Fixture f;write(f.target,original);
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok);
        const auto writer=CreateFileW(f.target.c_str(),GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,nullptr,OPEN_EXISTING,0,nullptr);require(writer==INVALID_HANDLE_VALUE);
        require(!MoveFileExW((f.root/L"config").c_str(),(f.root/L"renamed").c_str(),0));}
    const auto alias=f.root/L"hard-link.vdf";require(CreateHardLinkW(alias.c_str(),f.target.c_str(),nullptr));
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::unsafe);}
    require(read(f.target)==original && read(alias)==original);
}
struct ReparseRace {HANDLE directory=INVALID_HANDLE_VALUE;fs::path destination;bool mutated=false;~ReparseRace(){if(directory!=INVALID_HANDLE_VALUE) CloseHandle(directory);}};
bool mutate_directory(void* context,saveborne::SteamFileStep step) noexcept {
    if(step!=saveborne::SteamFileStep::original_retained) return true;
    auto& race=*static_cast<ReparseRace*>(context);
    try {
        const auto printed=race.destination.wstring();const auto substitute=L"\\??\\"+printed;
        const auto text_bytes=(substitute.size()+printed.size()+2)*sizeof(wchar_t);
        std::vector<std::uint8_t> buffer(16+text_bytes);
        const DWORD tag=IO_REPARSE_TAG_MOUNT_POINT;const USHORT length=static_cast<USHORT>(8+text_bytes);
        std::memcpy(buffer.data(),&tag,sizeof(tag));std::memcpy(buffer.data()+4,&length,sizeof(length));
        const USHORT offsets[4]={0,static_cast<USHORT>(substitute.size()*sizeof(wchar_t)),static_cast<USHORT>((substitute.size()+1)*sizeof(wchar_t)),static_cast<USHORT>(printed.size()*sizeof(wchar_t))};
        std::memcpy(buffer.data()+8,offsets,sizeof(offsets));std::memcpy(buffer.data()+16,substitute.c_str(),(substitute.size()+1)*sizeof(wchar_t));std::memcpy(buffer.data()+16+(substitute.size()+1)*sizeof(wchar_t),printed.c_str(),(printed.size()+1)*sizeof(wchar_t));
        DWORD returned=0;race.mutated=DeviceIoControl(race.directory,FSCTL_SET_REPARSE_POINT,buffer.data(),static_cast<DWORD>(buffer.size()),nullptr,0,&returned,nullptr)!=FALSE;
        return race.mutated; // If refused by NTFS, exercise safe cancellation.
    } catch(...) {return false;}
}
void directory_reparse_attempt_cannot_publish_into_a_foreign_directory() {
    Fixture f;write(f.target,original);const auto outside=f.root/L"Outside";require(fs::create_directory(outside));write(outside/L"shortcuts.vdf",foreign);
    ReparseRace race;race.destination=outside;
    {saveborne::SteamFileTransaction transaction;require(transaction.open(f.target)==SteamFileStatus::ok);require(transaction.stage(std::string(32,'6'),replacement)==SteamFileStatus::ok);
        race.directory=CreateFileW((f.root/L"config").c_str(),GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,nullptr,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT,nullptr);require(race.directory!=INVALID_HANDLE_VALUE);
        const auto status=transaction.publish(transaction.identity(),transaction.original(),mutate_directory,&race);
        if(race.mutated) {
            require(status==SteamFileStatus::recovery_required);std::array<std::uint8_t,8> clear{};const DWORD tag=IO_REPARSE_TAG_MOUNT_POINT;std::memcpy(clear.data(),&tag,sizeof(tag));DWORD returned=0;
            require(DeviceIoControl(race.directory,FSCTL_DELETE_REPARSE_POINT,clear.data(),static_cast<DWORD>(clear.size()),nullptr,0,&returned,nullptr));
            require(transaction.rollback()==SteamFileStatus::rolled_back);
        } else {require(status==SteamFileStatus::cancelled);}
        CloseHandle(race.directory);race.directory=INVALID_HANDLE_VALUE;
    }
    require(read(f.target)==original && read(outside/L"shortcuts.vdf")==foreign);
    std::cout<<(race.mutated?"In-place directory reparse mutation held and rolled back.\n":"Filesystem refused in-place directory reparse mutation; cancellation restored original.\n");
}
NTSTATUS native_name_operation(HANDLE file,HANDLE parent,const wchar_t* leaf,ULONG kind,DWORD flags) {
    const std::wstring name=leaf;std::vector<std::uint8_t> buffer(offsetof(FILE_RENAME_INFO,FileName)+name.size()*sizeof(wchar_t));auto* info=reinterpret_cast<FILE_RENAME_INFO*>(buffer.data());
    info->Flags=flags;info->RootDirectory=parent;info->FileNameLength=static_cast<DWORD>(name.size()*sizeof(wchar_t));std::memcpy(info->FileName,name.data(),info->FileNameLength);IO_STATUS_BLOCK result{};
    auto status=NtSetInformationFile(file,&result,info,static_cast<ULONG>(buffer.size()),static_cast<FILE_INFORMATION_CLASS>(kind));if(status==0x103 && WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0) status=result.Status;return status;
}
void atomic_retention_and_exclusive_destination_capability_probe() {
    // Test-only capability experiment. No production fallback or relaxed sharing.
    Fixture f;write(f.target,original);const auto backup=f.target.parent_path()/L"atomic.original",pending=f.target.parent_path()/L"atomic.pending";NTSTATUS status=0;
    {
        saveborne::PinnedLocalDirectory pins;require(pins.open(f.target.parent_path(),true));
        struct Handle {HANDLE value=INVALID_HANDLE_VALUE;~Handle(){if(value!=INVALID_HANDLE_VALUE) CloseHandle(value);}} source,staged;
        require(saveborne::open_relative_file(pins.leaf_handle(),f.target.filename(),GENERIC_READ|DELETE|FILE_WRITE_ATTRIBUTES,0,FILE_OPEN,nullptr,source.value));
        require(saveborne::create_private_staging_file(pins.leaf_handle(),pending.filename(),staged.value)==saveborne::KeyStatus::ok);
        DWORD written=0;require(WriteFile(staged.value,replacement.data(),static_cast<DWORD>(replacement.size()),&written,nullptr) && written==replacement.size() && FlushFileBuffers(staged.value));
        require(native_name_operation(source.value,pins.leaf_handle(),L"atomic.original",11,0)==0);
        BY_HANDLE_FILE_INFORMATION info{};require(GetFileInformationByHandle(source.value,&info) && info.nNumberOfLinks==2);
        status=native_name_operation(staged.value,pins.leaf_handle(),L"shortcuts.vdf",65,3); // REPLACE_IF_EXISTS | POSIX_SEMANTICS
    }
    require(read(backup)==original);
    if(status==0) {require(read(f.target)==replacement && !fs::exists(pending));std::cout<<"Atomic replacement with exclusive destination: supported on this fixture filesystem.\n";}
    else {require(read(f.target)==original && read(pending)==replacement);std::cout<<"Atomic replacement with exclusive destination: held, Windows status "<<RtlNtStatusToDosError(status)<<".\n";}
}
int main(int argc,char** argv) {
    if(argc==2 && std::string_view(argv[1])=="--atomic-only"){try{atomic_retention_and_exclusive_destination_capability_probe();return 0;}catch(...){std::cerr<<"Atomic Steam fixture failed\n";return 1;}}
    try {successful_publication_retains_original_without_in_place_writes();rollback_restores_original_and_retains_replacement();missing_original_and_wrong_expected_state_are_preserved();cancellation_after_first_move_restores_original();concurrent_target_is_not_overwritten_during_failed_rollback();exclusive_leases_and_hard_link_rejection();directory_reparse_attempt_cannot_publish_into_a_foreign_directory();atomic_retention_and_exclusive_destination_capability_probe();std::cout<<"Synthetic native Steam transaction/rollback fixtures passed; no live data used.\n";return 0;}
    catch(...) {std::cerr<<"Native Steam transaction regression failed; no private file bytes logged.\n";return 1;}
}
