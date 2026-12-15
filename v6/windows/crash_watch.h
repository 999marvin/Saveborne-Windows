#pragma once
#include "diagnostic_log.h"
#include <shellapi.h>
#include <shlobj.h>
#include <charconv>
#include <cstdio>
#include <string>
#include <vector>
namespace saveborne {
inline const char* diagnostic_operation(unsigned event){switch(event){case 2:case 3:return "navigation";case 6:case 23:return "closing application";case 7:return "opening launch setup";case 8:return "saving launch setup";case 9:return "launch setup result";case 10:return "cloud operation started";case 11:return "cloud operation finished";case 13:return "save discovery started";case 14:return "save discovery result";case 15:return "game catalog result";case 16:return "automatic launch lookup result";case 17:return "automatic launch save result";default:return "not recorded";}}
struct CrashBreadcrumbs{unsigned event=0,value=0,operation=0;};
inline CrashBreadcrumbs crash_breadcrumbs(std::string_view text,DWORD pid)noexcept{
    CrashBreadcrumbs result;size_t start=0;
    while(start<text.size()){
        const auto end=text.find('\n',start);const auto line=text.substr(start,end==text.npos?text.size()-start:end-start);start=end==text.npos?text.size():end+1;
        if(const auto marker=line.find(" pid=");marker!=line.npos){unsigned owner=0;const auto first=line.data()+marker+5;const auto parsed=std::from_chars(first,line.data()+line.size(),owner);if(parsed.ec!=std::errc{} || owner!=pid)continue;}
        const auto marker=line.find(" event=");if(marker==line.npos)continue;unsigned event=0,value=0;
        const auto parsed=std::from_chars(line.data()+marker+7,line.data()+line.size(),event);
        if(parsed.ec!=std::errc{} || line.data()+line.size()-parsed.ptr<15 || std::string_view(parsed.ptr,7)!=" value=")continue;
        const auto hex=std::from_chars(parsed.ptr+7,parsed.ptr+15,value,16);if(hex.ec!=std::errc{})continue;
        result.event=event;result.value=value;if(event==1)result.operation=0;
        if(event==2 || event==3 || event==6 || event==23 || (event>=7 && event<=11) || (event>=13 && event<=17))result.operation=event;
    }
    return result;
}
inline std::wstring current_executable(){std::wstring path(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,path.data(),static_cast<DWORD>(path.size()));if(!size || size>=path.size())return {};path.resize(size);return path;}
// Monitors only this app's inherited process handle. It never debugs games,
// inspects memory, uploads dumps or changes Windows crash/privacy settings.
inline int watch_crash_process(HANDLE process,const std::filesystem::path& folder,bool display){
    const auto pid=GetProcessId(process);if(!pid || pid==GetCurrentProcessId())return ERROR_INVALID_HANDLE;
    std::wstring image(32768,L'\0');DWORD size=static_cast<DWORD>(image.size());
    if(!QueryFullProcessImageNameW(process,0,image.data(),&size))return ERROR_INVALID_HANDLE;
    image.resize(size);if(_wcsicmp(image.c_str(),current_executable().c_str())!=0)return ERROR_INVALID_PARAMETER;
    if(WaitForSingleObject(process,INFINITE)!=WAIT_OBJECT_0)return ERROR_GEN_FAILURE;
    DWORD code=0;if(!GetExitCodeProcess(process,&code))return ERROR_GEN_FAILURE;
    if(!code)return 0;
    if(ensure_private_profile_directory(folder)!=KeyStatus::ok)return ERROR_ACCESS_DENIED;
    PinnedLocalDirectory pins;if(!pins.open(folder))return ERROR_ACCESS_DENIED;
    // Only fixed numeric breadcrumbs enter the crash report; no log strings,
    // game arguments, URLs, save paths, credentials or memory snapshots.
    unsigned event=0,value=0,operation=0;HANDLE log=INVALID_HANDLE_VALUE;
    if(open_relative_file(pins.leaf_handle(),L"events.log",GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_WRITE,1,nullptr,log)){
        if(ordinary_file(log)){LARGE_INTEGER length{};if(GetFileSizeEx(log,&length) && length.QuadPart>=0 && length.QuadPart<=300*1024){std::string bytes(static_cast<size_t>(length.QuadPart),'\0');DWORD read=0;if(ReadFile(log,bytes.data(),static_cast<DWORD>(bytes.size()),&read,nullptr)){bytes.resize(read);const auto crumb=crash_breadcrumbs(bytes,pid);event=crumb.event;value=crumb.value;operation=crumb.operation;}}}CloseHandle(log);
    }
    SYSTEMTIME now{};GetSystemTime(&now);wchar_t filename[96]{};
    swprintf_s(filename,L"crash-%04u%02u%02u-%02u%02u%02u-%lu.txt",now.wYear,now.wMonth,now.wDay,now.wHour,now.wMinute,now.wSecond,pid);
    HANDLE report=INVALID_HANDLE_VALUE;bool saved=false;
    if(open_relative_file(pins.leaf_handle(),filename,GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ,2,nullptr,report)){
        char text[1024]{};const auto count=std::snprintf(text,sizeof(text),"Saveborne stopped unexpectedly\r\nBuild: %s\r\nProcess: %lu\r\nExit code: 0x%08lx\r\nLast operation: %s\r\nLast diagnostic event: %u\r\nLast diagnostic value: 0x%08x\r\nNo save data, credentials, memory or keys are included.\r\nIf Windows created a dump, it remains private in LocalAppData/CrashDumps.\r\n",preview_build,pid,code,diagnostic_operation(operation),event,value);
        if(count>0 && static_cast<size_t>(count)<sizeof(text)){DWORD written=0;saved=WriteFile(report,text,static_cast<DWORD>(count),&written,nullptr) && written==static_cast<DWORD>(count) && FlushFileBuffers(report);}CloseHandle(report);
    }
    if(display){wchar_t text[1500]{};swprintf_s(text,L"Saveborne has crashed (0x%08lX).\n\nLast operation: %S.\nEvent %u, status 0x%08X.\n%s\n%s\n\nExisting saves and backups were not deleted. If a save operation was interrupted, reopen Saveborne to review it.\n\nOpen the diagnostic folder?",code,diagnostic_operation(operation),event,value,saved?L"A small diagnostic report was saved in:":L"The report could not be written. Existing diagnostics are in:",folder.c_str());if(MessageBoxW(nullptr,text,L"Saveborne crashed",MB_YESNO|MB_ICONERROR|MB_SETFOREGROUND)==IDYES)ShellExecuteW(nullptr,L"open",folder.c_str(),nullptr,nullptr,SW_SHOWNORMAL);}
    return static_cast<int>(code);
}
inline bool start_crash_watcher() noexcept{
    try{
        const auto exe=current_executable();if(exe.empty())return false;
        HANDLE parent=nullptr;if(!DuplicateHandle(GetCurrentProcess(),GetCurrentProcess(),GetCurrentProcess(),&parent,PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,TRUE,0))return false;
        SIZE_T bytes=0;InitializeProcThreadAttributeList(nullptr,1,0,&bytes);std::vector<unsigned char> storage(bytes);
        auto* list=reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(storage.data());
        if(!InitializeProcThreadAttributeList(list,1,0,&bytes)){CloseHandle(parent);return false;}
        if(!UpdateProcThreadAttribute(list,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST,&parent,sizeof(parent),nullptr,nullptr)){DeleteProcThreadAttributeList(list);CloseHandle(parent);return false;}
        auto command=L"\""+exe+L"\" --crash-watch "+std::to_wstring(reinterpret_cast<UINT_PTR>(parent));
        STARTUPINFOEXW startup{};startup.StartupInfo.cb=sizeof(startup);startup.lpAttributeList=list;PROCESS_INFORMATION child{};
        const auto created=CreateProcessW(exe.c_str(),command.data(),nullptr,nullptr,TRUE,EXTENDED_STARTUPINFO_PRESENT|CREATE_NO_WINDOW,nullptr,nullptr,&startup.StartupInfo,&child);
        DeleteProcThreadAttributeList(list);CloseHandle(parent);if(!created)return false;CloseHandle(child.hThread);CloseHandle(child.hProcess);return true;
    }catch(...){return false;}
}
inline int crash_watch_entry(std::wstring_view argument){
    if(argument.empty() || argument.size()>24 || argument.find_first_not_of(L"0123456789")!=std::wstring_view::npos)return ERROR_INVALID_PARAMETER;
    std::wstring text(argument);wchar_t* end=nullptr;const auto number=wcstoull(text.c_str(),&end,10);if(!end || *end || !number)return ERROR_INVALID_PARAMETER;
    const auto process=reinterpret_cast<HANDLE>(static_cast<UINT_PTR>(number));PWSTR local=nullptr;
    if(FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData,KF_FLAG_DONT_VERIFY,nullptr,&local)) || !local)return ERROR_PATH_NOT_FOUND;
    const auto folder=std::filesystem::path(local)/L"Saveborne"/L"Diagnostics";CoTaskMemFree(local);
    const auto result=watch_crash_process(process,folder,true);CloseHandle(process);return result;
}
}
