#include "windows_fs_safety.h"
#include <cwctype>
#include <string>
#include <winternl.h>
#include <cstddef>
#include <cstring>
#include <algorithm>
#include <stdexcept>
extern "C" NTSTATUS NTAPI NtSetInformationFile(HANDLE,PIO_STATUS_BLOCK,PVOID,ULONG,FILE_INFORMATION_CLASS);

namespace saveborne {
bool rename_relative_no_replace(HANDLE file,HANDLE directory,const std::filesystem::path& leaf)noexcept{
    try{
        FILE_ATTRIBUTE_TAG_INFO parent{};
        if(!local_file_component_valid(leaf) || !GetFileInformationByHandleEx(directory,FileAttributeTagInfo,&parent,sizeof(parent)) || !(parent.FileAttributes&FILE_ATTRIBUTE_DIRECTORY) || (parent.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT)){SetLastError(ERROR_INVALID_NAME);return false;}
        const auto text=leaf.wstring();if(text.size()>32760){SetLastError(ERROR_FILENAME_EXCED_RANGE);return false;}
        std::vector<std::uint8_t> storage((std::max)(sizeof(FILE_RENAME_INFO),offsetof(FILE_RENAME_INFO,FileName)+text.size()*sizeof(wchar_t)));auto* rename=reinterpret_cast<FILE_RENAME_INFO*>(storage.data());rename->ReplaceIfExists=FALSE;rename->RootDirectory=directory;rename->FileNameLength=static_cast<DWORD>(text.size()*sizeof(wchar_t));std::memcpy(rename->FileName,text.data(),rename->FileNameLength);
        IO_STATUS_BLOCK result{};auto status=NtSetInformationFile(file,&result,rename,static_cast<ULONG>(storage.size()),static_cast<FILE_INFORMATION_CLASS>(10));if(status==0x103 && WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0)status=result.Status;if(status!=0){SetLastError(RtlNtStatusToDosError(status));return false;}return true;
    }catch(...){SetLastError(ERROR_INVALID_PARAMETER);return false;}
}
namespace {
bool component_valid(const std::wstring& name) {
    if (name.empty() || name == L"." || name == L".." || name.back() == L'.' || name.back() == L' ') return false;
    for (const auto c : name) if (c < 32 || std::wstring(L"\\/:<>|?*\"").find(c) != std::wstring::npos) return false;
    auto stem = name.substr(0, name.find(L'.'));
    while (!stem.empty() && stem.back() == L' ') stem.pop_back();
    for (auto& c : stem) c = static_cast<wchar_t>(towupper(c));
    if (stem == L"CON" || stem == L"PRN" || stem == L"AUX" || stem == L"NUL") return false;
    if (stem.size() == 4 && (stem.starts_with(L"COM") || stem.starts_with(L"LPT")) &&
        (std::wstring(L"123456789¹²³").find(stem.back()) != std::wstring::npos)) return false;
    return true;
}
}
PinnedLocalDirectory::~PinnedLocalDirectory() { for (const auto handle : handles_) CloseHandle(handle); }
std::filesystem::path native_local_path(const std::filesystem::path& path) {
    const auto drive=path.root_name().wstring();
    if(!path.is_absolute() || drive.size()!=2 || drive[1]!=L':' ||
        !((drive[0]>=L'A' && drive[0]<=L'Z') || (drive[0]>=L'a' && drive[0]<=L'z')))
        throw std::invalid_argument("Local drive path required");
    auto normal=path.root_path();
    for(const auto& part:path.relative_path()) {
        if(part.empty())continue;
        if(!component_valid(part.wstring()))throw std::invalid_argument("Unsafe path component");
        normal/=part;
    }
    auto native=L"\\\\?\\"+normal.make_preferred().wstring();
    if(native.size()>=32767)throw std::invalid_argument("Path too long");
    return std::filesystem::path(native);
}
bool local_file_component_valid(const std::filesystem::path& leaf) noexcept {
    try { return !leaf.has_parent_path() && component_valid(leaf.wstring()); }
    catch (...) { return false; }
}
bool PinnedLocalDirectory::open(const std::filesystem::path& directory,bool entry_updates) noexcept {
    if (!handles_.empty()) return false;
    try {
        const auto drive = directory.root_name().wstring();
        if (!directory.is_absolute() || drive.size() != 2 || drive[1] != L':' ||
            !((drive[0] >= L'A' && drive[0] <= L'Z') || (drive[0] >= L'a' && drive[0] <= L'z'))) return false;
        auto current = directory.root_path();
        std::vector<std::filesystem::path> paths{current};
        for (const auto& part : directory.relative_path()) {
            // std::filesystem represents a final directory separator as an
            // empty component. It does not change the directory's identity.
            if(part.empty())continue;
            if (!component_valid(part.wstring())) {SetLastError(ERROR_INVALID_NAME);return false;}
            current /= part; paths.push_back(current);
        }
        handles_.reserve(paths.size());
        for (std::size_t index=0;index<paths.size();++index) {
            const auto& path=paths[index];
            // Metadata-only access does not participate in sharing checks.
            // Request actual read access so deny-write/delete is enforced.
            const bool final_updates=entry_updates && index+1==paths.size();
            const auto native=native_local_path(path);
            const auto handle = CreateFileW(native.c_str(), GENERIC_READ|FILE_TRAVERSE, FILE_SHARE_READ|(final_updates?FILE_SHARE_WRITE:0), nullptr,
                OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
            if (handle == INVALID_HANDLE_VALUE) return false;
            FILE_ATTRIBUTE_TAG_INFO info{};
            if (!GetFileInformationByHandleEx(handle, FileAttributeTagInfo, &info, sizeof(info)) ||
                !(info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) || (info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT)) {
                CloseHandle(handle); return false;
            }
            handles_.push_back(handle);
        }
        return true;
    } catch (...) { return false; }
}
bool ordinary_file(HANDLE file) noexcept {
    BY_HANDLE_FILE_INFORMATION info{};
    return GetFileInformationByHandle(file, &info) && info.nNumberOfLinks == 1 &&
        !(info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT));
}
bool open_relative_file(HANDLE directory,const std::filesystem::path& leaf,DWORD access,DWORD sharing,
    ULONG disposition,PSECURITY_DESCRIPTOR descriptor,HANDLE& output,bool write_through) noexcept {
    if(output!=INVALID_HANDLE_VALUE) {SetLastError(ERROR_INVALID_HANDLE);return false;}
    try {
        if(!local_file_component_valid(leaf)) {SetLastError(ERROR_INVALID_NAME);return false;}
        const auto valid_parent=[&] {FILE_ATTRIBUTE_TAG_INFO info{};return GetFileInformationByHandleEx(directory,FileAttributeTagInfo,&info,sizeof(info)) && (info.FileAttributes&FILE_ATTRIBUTE_DIRECTORY) && !(info.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT);};
        if(!valid_parent()) {SetLastError(ERROR_CANT_ACCESS_FILE);return false;}
        const auto name=leaf.wstring();if(name.size()>32760) {SetLastError(ERROR_INVALID_NAME);return false;}
        UNICODE_STRING text{};text.Length=static_cast<USHORT>(name.size()*sizeof(wchar_t));text.MaximumLength=text.Length;text.Buffer=const_cast<PWSTR>(name.data());
        OBJECT_ATTRIBUTES attributes{};attributes.Length=sizeof(attributes);attributes.RootDirectory=directory;attributes.ObjectName=&text;attributes.Attributes=OBJ_CASE_INSENSITIVE|OBJ_DONT_REPARSE;attributes.SecurityDescriptor=descriptor;
        IO_STATUS_BLOCK result{};HANDLE file=INVALID_HANDLE_VALUE;
        auto status=NtCreateFile(&file,access|SYNCHRONIZE,&attributes,&result,nullptr,FILE_ATTRIBUTE_NORMAL,sharing,disposition,
            FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT|(write_through?FILE_WRITE_THROUGH:0),nullptr,0);
        if(status==0x103 && file!=INVALID_HANDLE_VALUE && file) {if(WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0) status=result.Status;}
        if(status!=0) {if(file!=INVALID_HANDLE_VALUE && file) CloseHandle(file);SetLastError(RtlNtStatusToDosError(status));return false;}
        if(!ordinary_file(file) || !valid_parent()) {CloseHandle(file);SetLastError(ERROR_CANT_ACCESS_FILE);return false;}
        output=file;return true;
    } catch(...) {SetLastError(ERROR_INVALID_PARAMETER);return false;}
}
}
