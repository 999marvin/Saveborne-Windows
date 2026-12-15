// Same-volume, no-replace recovery rename. Every component is opened relative
// to an already opened directory; junctions are never traversed. Write sharing
// permits the kernel's rename-directory open, while handles prohibit renaming
// the directories themselves. No Win32 absolute-path mutation is used.
#include "profile_jobs.h"
#include "windows_fs_safety.h"
#include <Windows.h>
#include <winternl.h>
#include <cstring>
#include <cstddef>
#include <algorithm>
#include <vector>
extern "C" NTSTATUS NTAPI NtSetInformationFile(HANDLE,PIO_STATUS_BLOCK,PVOID,ULONG,FILE_INFORMATION_CLASS);
namespace saveborne { namespace {
struct Handles {std::vector<HANDLE> values;~Handles(){for(const auto h:values)CloseHandle(h);}};
bool ordinary_directory(HANDLE handle){FILE_ATTRIBUTE_TAG_INFO info{};return GetFileInformationByHandleEx(handle,FileAttributeTagInfo,&info,sizeof(info)) && (info.FileAttributes&FILE_ATTRIBUTE_DIRECTORY) && !(info.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT);}
bool relative_open(HANDLE parent,std::filesystem::path const& leaf,ACCESS_MASK access,ULONG options,HANDLE& file,ULONG sharing=FILE_SHARE_READ|FILE_SHARE_WRITE) {
    if(!ordinary_directory(parent) || !local_file_component_valid(leaf))return false;
    const auto name=leaf.wstring();if(name.size()>32760)return false;
    UNICODE_STRING text{};text.Length=static_cast<USHORT>(name.size()*sizeof(wchar_t));text.MaximumLength=text.Length;text.Buffer=const_cast<PWSTR>(name.data());
    OBJECT_ATTRIBUTES attributes{};attributes.Length=sizeof(attributes);attributes.RootDirectory=parent;attributes.ObjectName=&text;attributes.Attributes=OBJ_CASE_INSENSITIVE|OBJ_DONT_REPARSE;
    IO_STATUS_BLOCK result{};auto status=NtCreateFile(&file,access|SYNCHRONIZE,&attributes,&result,nullptr,FILE_ATTRIBUTE_NORMAL,sharing,FILE_OPEN,options|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,nullptr,0);
    if(status==0x103 && file && file!=INVALID_HANDLE_VALUE){if(WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0)status=result.Status;}
    if(status!=0){if(file && file!=INVALID_HANDLE_VALUE)CloseHandle(file);file=INVALID_HANDLE_VALUE;SetLastError(RtlNtStatusToDosError(status));return false;}
    return true;
}
bool parent_handles(std::filesystem::path const& path,Handles& pins,HANDLE& parent) {
    const auto drive=path.root_name().wstring();if(!path.is_absolute() || drive.size()!=2 || drive[1]!=L':' || !((drive[0]>=L'A'&&drive[0]<=L'Z')||(drive[0]>=L'a'&&drive[0]<=L'z')))return false;
    auto handle=CreateFileW(path.root_path().c_str(),GENERIC_READ|FILE_TRAVERSE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
    if(handle==INVALID_HANDLE_VALUE)return false;pins.values.push_back(handle);if(!ordinary_directory(handle))return false;
    for(const auto& part:path.relative_path()) {
        HANDLE child=INVALID_HANDLE_VALUE;if(!relative_open(handle,part,GENERIC_READ|FILE_TRAVERSE,FILE_DIRECTORY_FILE,child))return false;
        pins.values.push_back(child);if(!ordinary_directory(child))return false;handle=child;
    }
    parent=handle;return true;
}
}
bool anchored_recovery_rename(std::filesystem::path const& from,std::filesystem::path const& to,std::vector<HANDLE>& retained) noexcept {
    try {
        if(!local_file_component_valid(from.filename()) || !local_file_component_valid(to.filename()))return false;
        Handles pins;HANDLE source_parent=INVALID_HANDLE_VALUE,target_parent=INVALID_HANDLE_VALUE;
        if(!parent_handles(from.parent_path(),pins,source_parent) || !parent_handles(to.parent_path(),pins,target_parent))return false;
        FILE_ID_INFO source_volume{},target_volume{};if(!GetFileInformationByHandleEx(source_parent,FileIdInfo,&source_volume,sizeof(source_volume)) || !GetFileInformationByHandleEx(target_parent,FileIdInfo,&target_volume,sizeof(target_volume)) || source_volume.VolumeSerialNumber!=target_volume.VolumeSerialNumber)return false;
        retained.reserve(retained.size()+pins.values.size());retained.insert(retained.end(),pins.values.begin(),pins.values.end());pins.values.clear();
        HANDLE file=INVALID_HANDLE_VALUE;if(!relative_open(source_parent,from.filename(),DELETE|FILE_READ_ATTRIBUTES,0,file,FILE_SHARE_READ))return false;pins.values.push_back(file);
        BY_HANDLE_FILE_INFORMATION info{};if(!GetFileInformationByHandle(file,&info) || (info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT) || (!(info.dwFileAttributes&FILE_ATTRIBUTE_DIRECTORY) && info.nNumberOfLinks!=1))return false;
        if(!ordinary_directory(source_parent) || !ordinary_directory(target_parent))return false;
        // NtSetInformationFile requires at least the fixed structure size, even
        // when a short destination name (Lichii's "0") fits before tail padding.
        const auto name=to.filename().wstring();std::vector<unsigned char> bytes((std::max)(sizeof(FILE_RENAME_INFO),offsetof(FILE_RENAME_INFO,FileName)+name.size()*sizeof(wchar_t)));
        auto* rename=reinterpret_cast<FILE_RENAME_INFO*>(bytes.data());rename->ReplaceIfExists=FALSE;rename->RootDirectory=target_parent;rename->FileNameLength=static_cast<DWORD>(name.size()*sizeof(wchar_t));std::memcpy(rename->FileName,name.data(),rename->FileNameLength);
        IO_STATUS_BLOCK result{};auto status=NtSetInformationFile(file,&result,rename,static_cast<ULONG>(bytes.size()),static_cast<FILE_INFORMATION_CLASS>(10));
        if(status==0x103){if(WaitForSingleObject(file,INFINITE)==WAIT_OBJECT_0)status=result.Status;}
        if(status!=0)SetLastError(RtlNtStatusToDosError(status));return status==0;
    }catch(...){return false;}
}
}
