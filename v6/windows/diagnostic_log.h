#pragma once
#include "profile_key.h"
#include "windows_fs_safety.h"
#include <Windows.h>
#include <cstdio>
#include <memory>
namespace saveborne {
inline constexpr char preview_build[]=__DATE__ " " __TIME__;
// Fixed codes only. No free-form messages, paths, arguments, credentials or dumps.
enum class DiagnosticEvent:unsigned {start=1,tab_requested=2,tab_displayed=3,xaml_failure=4,native_failure=5,exit=6,launch_setup_open=7,launch_setup_saving=8,launch_setup_result=9,cloud_started=10,cloud_finished=11,notification_error=12,discovery_started=13,discovery_finished=14,catalog_finished=15,automatic_launch_resolved=16,automatic_launch_saved=17,launch_stage=18,launch_result=19,launch_elapsed_ms=20,launch_status_failed=21,game_exit=22,close_prepared=23,steam_helper_prepared=24};
class DiagnosticLog final{
public:
    bool open(const std::filesystem::path& directory) noexcept{
        try{
            close();pins_=std::make_unique<PinnedLocalDirectory>();
            if(ensure_private_profile_directory(directory)!=KeyStatus::ok || !pins_->open(directory)){close();return false;}
            const auto path=directory/L"events.log";
            file_=CreateFileW(path.c_str(),GENERIC_WRITE,FILE_SHARE_READ,nullptr,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL|FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
            if(file_==INVALID_HANDLE_VALUE){close();return false;}
            BY_HANDLE_FILE_INFORMATION info{};
            if(!GetFileInformationByHandle(file_,&info) || info.dwFileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY) || info.nNumberOfLinks!=1){close();return false;}
            directory_=directory;write(DiagnosticEvent::start,0);return true;
        }catch(...){close();return false;}
    }
    void write(DiagnosticEvent event,unsigned value) noexcept{
        if(!TryAcquireSRWLockExclusive(&lock_))return;
        if(file_!=INVALID_HANDLE_VALUE){
            LARGE_INTEGER size{},position{};
            if(GetFileSizeEx(file_,&size)){
                if(size.QuadPart>256*1024 && (!SetFilePointerEx(file_,position,nullptr,FILE_BEGIN)||!SetEndOfFile(file_))){ReleaseSRWLockExclusive(&lock_);return;}
                SetFilePointerEx(file_,position,nullptr,FILE_END);
                SYSTEMTIME now{};GetSystemTime(&now);char line[256]{};
                const int length=std::snprintf(line,sizeof(line),"%04u-%02u-%02uT%02u:%02u:%02u.%03uZ build=%s pid=%lu event=%u value=%08x\r\n",now.wYear,now.wMonth,now.wDay,now.wHour,now.wMinute,now.wSecond,now.wMilliseconds,preview_build,GetCurrentProcessId(),static_cast<unsigned>(event),value);
                if(length>0 && static_cast<size_t>(length)<sizeof(line)){DWORD written=0;WriteFile(file_,line,static_cast<DWORD>(length),&written,nullptr);}
            }
        }
        ReleaseSRWLockExclusive(&lock_);
    }
    void close() noexcept{if(file_!=INVALID_HANDLE_VALUE){CloseHandle(file_);file_=INVALID_HANDLE_VALUE;}pins_.reset();}
    ~DiagnosticLog(){close();}
    const std::filesystem::path& directory()const noexcept{return directory_;}
private:
    HANDLE file_=INVALID_HANDLE_VALUE;SRWLOCK lock_=SRWLOCK_INIT;
    std::unique_ptr<PinnedLocalDirectory> pins_;std::filesystem::path directory_;
};
inline DiagnosticLog diagnostic_log;
inline LONG WINAPI diagnostic_crash(EXCEPTION_POINTERS* error) noexcept{
    diagnostic_log.write(DiagnosticEvent::native_failure,error&&error->ExceptionRecord?error->ExceptionRecord->ExceptionCode:0);
    return EXCEPTION_CONTINUE_SEARCH;
}
}
