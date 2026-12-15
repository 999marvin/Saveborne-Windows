#include "steam_file_transaction.h"
#include "profile_key.h"
#include <bcrypt.h>
#include <winternl.h>
#include <algorithm>
#include <cstddef>
#include <cstring>
extern "C" NTSTATUS NTAPI NtSetInformationFile(HANDLE,PIO_STATUS_BLOCK,PVOID,ULONG,FILE_INFORMATION_CLASS);
namespace {
constexpr std::size_t limit=8*1024*1024;
void wipe(std::vector<std::uint8_t>& bytes) noexcept {if(!bytes.empty()) SecureZeroMemory(bytes.data(),bytes.size());bytes.clear();}
bool read(HANDLE file,std::vector<std::uint8_t>& bytes) {
    wipe(bytes);LARGE_INTEGER size{},zero{};
    if(!saveborne::ordinary_file(file) || !GetFileSizeEx(file,&size) || size.QuadPart<0 || size.QuadPart>static_cast<LONGLONG>(limit) || !SetFilePointerEx(file,zero,nullptr,FILE_BEGIN)) return false;
    bytes.resize(static_cast<std::size_t>(size.QuadPart));DWORD count=0;
    if(!bytes.empty() && (!ReadFile(file,bytes.data(),static_cast<DWORD>(bytes.size()),&count,nullptr) || count!=bytes.size())) {wipe(bytes);return false;}
    return saveborne::ordinary_file(file);
}
bool hash_identity(HANDLE parent,HANDLE file,bool exists,std::array<std::uint8_t,32>& output) {
    FILE_ID_INFO directory{},source{};if(!GetFileInformationByHandleEx(parent,FileIdInfo,&directory,sizeof(directory)) || (exists && !GetFileInformationByHandleEx(file,FileIdInfo,&source,sizeof(source)))) return false;
    BCRYPT_ALG_HANDLE algorithm=nullptr;BCRYPT_HASH_HANDLE hash=nullptr;
    struct Close {BCRYPT_ALG_HANDLE& a;BCRYPT_HASH_HANDLE& h;~Close(){if(h) BCryptDestroyHash(h);if(a) BCryptCloseAlgorithmProvider(a,0);}} close{algorithm,hash};
    if(BCryptOpenAlgorithmProvider(&algorithm,BCRYPT_SHA256_ALGORITHM,nullptr,0)<0 || BCryptCreateHash(algorithm,&hash,nullptr,0,nullptr,0,0)<0) return false;
    const std::uint8_t present=exists?1u:0u;
    return BCryptHashData(hash,reinterpret_cast<PUCHAR>(&directory),sizeof(directory),0)>=0 && BCryptHashData(hash,const_cast<PUCHAR>(&present),1,0)>=0 && BCryptHashData(hash,reinterpret_cast<PUCHAR>(&source),sizeof(source),0)>=0 && BCryptFinishHash(hash,output.data(),static_cast<ULONG>(output.size()),0)>=0;
}
bool rename_no_replace(HANDLE file,HANDLE parent,const std::filesystem::path& destination) {
    FILE_ATTRIBUTE_TAG_INFO directory{};
    if(!GetFileInformationByHandleEx(parent,FileAttributeTagInfo,&directory,sizeof(directory)) || !(directory.FileAttributes&FILE_ATTRIBUTE_DIRECTORY) || (directory.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT)) {SetLastError(ERROR_CANT_ACCESS_FILE);return false;}
    const auto text=destination.filename().wstring();if(text.empty() || text.size()>32760) return false;
    std::vector<std::uint8_t> storage((std::max)(sizeof(FILE_RENAME_INFO),offsetof(FILE_RENAME_INFO,FileName)+text.size()*sizeof(wchar_t)));
    auto* info=reinterpret_cast<FILE_RENAME_INFO*>(storage.data());info->ReplaceIfExists=FALSE;info->RootDirectory=parent;info->FileNameLength=static_cast<DWORD>(text.size()*sizeof(wchar_t));std::memcpy(info->FileName,text.data(),info->FileNameLength);
    IO_STATUS_BLOCK result{};
    // Native FileRenameInformation (10) preserves directory-handle-relative
    // resolution; the Win32 wrapper rejects this non-null RootDirectory here.
    auto status=NtSetInformationFile(file,&result,info,static_cast<ULONG>(storage.size()),static_cast<FILE_INFORMATION_CLASS>(10));
    if(status==0x103) {if(WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0) status=result.Status;}
    if(status!=0) {SetLastError(RtlNtStatusToDosError(status));return false;}return true;
}
bool absent(HANDLE parent,const std::filesystem::path& path) {
    HANDLE file=INVALID_HANDLE_VALUE;
    if(saveborne::open_relative_file(parent,path.filename(),FILE_READ_ATTRIBUTES,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,FILE_OPEN,nullptr,file)) {CloseHandle(file);return false;}
    return GetLastError()==ERROR_FILE_NOT_FOUND;
}
}
namespace saveborne {
SteamFileTransaction::~SteamFileTransaction() {
    if(new_!=INVALID_HANDLE_VALUE) CloseHandle(new_);if(original_!=INVALID_HANDLE_VALUE) CloseHandle(original_);wipe(original_bytes_);wipe(replacement_);
}
SteamFileStatus SteamFileTransaction::open(const std::filesystem::path& shortcuts) noexcept {
    try {
        if(opened_ || !target_.empty() || shortcuts.filename()!=L"shortcuts.vdf" || !pins_.open(shortcuts.parent_path(),true)) return SteamFileStatus::unsafe;target_=shortcuts;
        parent_=pins_.leaf_handle();
        if(parent_==INVALID_HANDLE_VALUE) return SteamFileStatus::unavailable;
        const bool exists=open_relative_file(parent_,target_.filename(),GENERIC_READ|DELETE,0,FILE_OPEN,nullptr,original_);
        if(!exists) {if(GetLastError()!=ERROR_FILE_NOT_FOUND) return GetLastError()==ERROR_CANT_ACCESS_FILE?SteamFileStatus::unsafe:SteamFileStatus::unavailable;}
        else {existed_=true;if(!read(original_,original_bytes_)) return SteamFileStatus::unsafe;}
        if(!hash_identity(parent_,original_,existed_,identity_)) return SteamFileStatus::io;opened_=true;return SteamFileStatus::ok;
    } catch(...) {return SteamFileStatus::io;}
}
SteamFileStatus SteamFileTransaction::stage(const std::string& id,std::span<const std::uint8_t> replacement) noexcept {
    try {
        if(!opened_ || staged_ || new_!=INVALID_HANDLE_VALUE || id.size()!=32 || replacement.size()>limit || !std::all_of(id.begin(),id.end(),[](char c){return (c>='0' && c<='9') || (c>='a' && c<='f');})) return SteamFileStatus::invalid;
        std::wstring name=L"shortcuts.saveborne-";for(const auto c:id) name+=static_cast<wchar_t>(c);
        pending_=target_.parent_path()/(name+L".pending");retained_=target_.parent_path()/(name+L".original");returned_=target_.parent_path()/(name+L".returned");
        if(!absent(parent_,retained_) || !absent(parent_,returned_)) return SteamFileStatus::changed;
        const auto created=create_private_staging_file(parent_,pending_.filename(),new_);
        if(created==KeyStatus::already_exists){if(!open_relative_file(parent_,pending_.filename(),GENERIC_READ|GENERIC_WRITE|DELETE,0,FILE_OPEN,nullptr,new_) || !read(new_,replacement_) || !std::equal(replacement.begin(),replacement.end(),replacement_.begin(),replacement_.end()))return SteamFileStatus::changed;staged_=true;return SteamFileStatus::ok;}
        if(created!=KeyStatus::ok) return SteamFileStatus::io;
        DWORD written=0;if(!replacement.empty() && (!WriteFile(new_,replacement.data(),static_cast<DWORD>(replacement.size()),&written,nullptr) || written!=replacement.size())) return SteamFileStatus::io;
        if(!FlushFileBuffers(new_) || !read(new_,replacement_) || !std::equal(replacement.begin(),replacement.end(),replacement_.begin(),replacement_.end())) return SteamFileStatus::io;
        staged_=true;return SteamFileStatus::ok;
    } catch(...) {return SteamFileStatus::io;}
}
SteamFileStatus SteamFileTransaction::publish(const std::array<std::uint8_t,32>& expected_identity,
    std::optional<std::span<const std::uint8_t>> expected,SteamFileCheckpoint checkpoint,void* context) noexcept {
    try {
        if(!staged_ || retained_old_ || published_ || returned_new_) return SteamFileStatus::invalid;
        if(expected_identity!=identity_ || expected.has_value()!=existed_ || (expected && !std::equal(expected->begin(),expected->end(),original_bytes_.begin(),original_bytes_.end()))) return SteamFileStatus::changed;
        std::vector<std::uint8_t> verified;std::array<std::uint8_t,32> identity{};
        if(!hash_identity(parent_,original_,existed_,identity) || identity!=identity_) return SteamFileStatus::changed;
        if(existed_) {if(!read(original_,verified)) return SteamFileStatus::io;const auto equal=verified==original_bytes_;wipe(verified);if(!equal) return SteamFileStatus::changed;
            if(!rename_no_replace(original_,parent_,retained_)) return SteamFileStatus::io;retained_old_=true;
        } else if(!absent(parent_,target_)) return SteamFileStatus::changed;
        if(checkpoint && !checkpoint(context,SteamFileStep::original_retained)) return rollback()==SteamFileStatus::rolled_back?SteamFileStatus::cancelled:SteamFileStatus::recovery_required;
        if(!rename_no_replace(new_,parent_,target_)) return rollback()==SteamFileStatus::rolled_back?SteamFileStatus::io:SteamFileStatus::recovery_required;
        published_=true;
        if(!read(new_,verified)) return SteamFileStatus::recovery_required;const auto equal=verified==replacement_;wipe(verified);if(!equal) return SteamFileStatus::recovery_required;
        if(checkpoint && !checkpoint(context,SteamFileStep::replacement_published)) return rollback()==SteamFileStatus::rolled_back?SteamFileStatus::cancelled:SteamFileStatus::recovery_required;
        return SteamFileStatus::ok;
    } catch(...) {return SteamFileStatus::recovery_required;}
}
SteamFileStatus SteamFileTransaction::rollback() noexcept {
    try {
        if(!staged_) return SteamFileStatus::invalid;
        if(published_) {if(!rename_no_replace(new_,parent_,returned_)) return SteamFileStatus::recovery_required;published_=false;returned_new_=true;}
        if(retained_old_) {if(!rename_no_replace(original_,parent_,target_)) return SteamFileStatus::recovery_required;retained_old_=false;}
        if(!existed_ && !absent(parent_,target_)) return SteamFileStatus::recovery_required;
        return SteamFileStatus::rolled_back;
    } catch(...) {return SteamFileStatus::recovery_required;}
}
SteamFileStatus SteamFileTransaction::recover_missing(const std::filesystem::path& target,const std::string& id,std::optional<std::span<const std::uint8_t>> expected)noexcept{
    try{
        if(target.filename()!=L"shortcuts.vdf" || id.size()!=32 || id.find_first_not_of("0123456789abcdef")!=std::string::npos)return SteamFileStatus::invalid;
        PinnedLocalDirectory directory;if(!directory.open(target.parent_path(),true))return SteamFileStatus::unsafe;
        HANDLE current=INVALID_HANDLE_VALUE;if(open_relative_file(directory.leaf_handle(),target.filename(),GENERIC_READ,FILE_SHARE_READ,FILE_OPEN,nullptr,current)){CloseHandle(current);return SteamFileStatus::ok;}if(GetLastError()!=ERROR_FILE_NOT_FOUND)return SteamFileStatus::unsafe;
        if(!expected)return SteamFileStatus::ok;
        const auto leaf=L"shortcuts.saveborne-"+std::wstring(id.begin(),id.end())+L".original";
        HANDLE file=INVALID_HANDLE_VALUE;if(!open_relative_file(directory.leaf_handle(),leaf,GENERIC_READ|DELETE,0,FILE_OPEN,nullptr,file))return GetLastError()==ERROR_FILE_NOT_FOUND?SteamFileStatus::ok:SteamFileStatus::unsafe;
        struct Close{HANDLE file;~Close(){CloseHandle(file);}}close{file};std::vector<std::uint8_t> bytes;if(!read(file,bytes))return SteamFileStatus::unsafe;const bool equal=std::equal(expected->begin(),expected->end(),bytes.begin(),bytes.end());wipe(bytes);if(!equal)return SteamFileStatus::changed;
        return rename_no_replace(file,directory.leaf_handle(),target)?SteamFileStatus::ok:SteamFileStatus::recovery_required;
    }catch(...){return SteamFileStatus::recovery_required;}
}
}
