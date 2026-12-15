#include "game_session.h"
#include "windows_fs_safety.h"
#include <stdexcept>
#include <algorithm>

namespace saveborne {
namespace {
std::wstring quote(const std::wstring& text) {
    if(text.find(L'\0')!=std::wstring::npos) throw std::invalid_argument("Invalid argument");
    std::wstring result=L"\"";std::size_t slashes=0;
    for(const auto ch:text) {
        if(ch==L'\\') {++slashes;continue;}
        result.append(ch==L'"'?slashes*2+1:slashes,L'\\');slashes=0;result+=ch;
    }
    result.append(slashes*2,L'\\');result+=L'"';return result;
}
struct Handle {
    HANDLE value=INVALID_HANDLE_VALUE;
    ~Handle(){if(value && value!=INVALID_HANDLE_VALUE) CloseHandle(value);}
};
}
std::wstring game_command_line(const GameCommand& command) {
    if(command.arguments.size()>1024) throw std::invalid_argument("Too many arguments");
    auto text=quote(command.executable.wstring());
    for(const auto& argument:command.arguments) {
        if(argument.size()>32766) throw std::invalid_argument("Argument too long");
        text+=L' ';text+=quote(argument);
        if(text.size()>32766) throw std::invalid_argument("Command too long");
    }
    if(text.size()>32766) throw std::invalid_argument("Command too long");
    return text;
}
OwnedGameSession::~OwnedGameSession() {
    if(process_) CloseHandle(process_);
    if(job_) CloseHandle(job_);
    if(port_) CloseHandle(port_);
}
bool OwnedGameSession::start(const GameCommand& command) noexcept {
    const auto fail=[this](DWORD error=GetLastError()){last_error_=error?error:ERROR_INVALID_PARAMETER;return false;};
    if(started_ || job_ || port_ || process_) return false;
    try {
        if(_wcsicmp(command.executable.extension().c_str(),L".exe")!=0) return fail(ERROR_BAD_EXE_FORMAT);
        const auto directory=command.working_directory.empty()?command.executable.parent_path():command.working_directory;
        PinnedLocalDirectory executable_parent,current_directory;
        if(!executable_parent.open(command.executable.parent_path()) || !current_directory.open(directory)) return fail();
        Handle image{CreateFileW(command.executable.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr)};
        if(image.value==INVALID_HANDLE_VALUE)return fail();if(!ordinary_file(image.value))return fail(ERROR_CANT_ACCESS_FILE);
        auto text=game_command_line(command);
        job_=CreateJobObjectW(nullptr,nullptr);if(!job_) return fail();
        port_=CreateIoCompletionPort(INVALID_HANDLE_VALUE,nullptr,0,1);if(!port_) return fail();
        JOBOBJECT_ASSOCIATE_COMPLETION_PORT association{this,port_};
        if(!SetInformationJobObject(job_,JobObjectAssociateCompletionPortInformation,&association,sizeof(association))) return fail();
        // No kill-on-close, breakaway, resource limits or inherited handles.
        STARTUPINFOW startup{};startup.cb=sizeof(startup);PROCESS_INFORMATION process{};
        if(!CreateProcessW(command.executable.c_str(),text.data(),nullptr,nullptr,FALSE,
            CREATE_SUSPENDED|(command.hide_window?CREATE_NO_WINDOW:0),nullptr,directory.c_str(),&startup,&process)) return fail();
        Handle thread{process.hThread};process_=process.hProcess;pid_=process.dwProcessId;
        if(!AssignProcessToJobObject(job_,process_) || ResumeThread(thread.value)==static_cast<DWORD>(-1)) {
            const auto error=GetLastError();
            // This process was created suspended here and has never run.
            TerminateProcess(process_,ERROR_PROCESS_ABORTED);WaitForSingleObject(process_,5000);return fail(error);
        }
        started_=true;return true;
    } catch(...) {return fail(ERROR_INVALID_PARAMETER);}
}
DWORD inspect_game_program(const std::filesystem::path& executable,const std::filesystem::path& directory)noexcept{
    try{SetLastError(0);PinnedLocalDirectory parent,cwd;if(!parent.open(executable.parent_path()) || !cwd.open(directory)){const auto error=GetLastError();return error?error:ERROR_INVALID_NAME;}Handle image{CreateFileW(executable.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr)};if(image.value==INVALID_HANDLE_VALUE)return GetLastError();return ordinary_file(image.value)?ERROR_SUCCESS:ERROR_CANT_ACCESS_FILE;}catch(...){return ERROR_INVALID_PARAMETER;}
}
GameTreeObservation OwnedGameSession::wait(DWORD timeout_ms) noexcept {
    if(!started_) return {GameTreeState::not_started,false,0};
    const auto deadline=GetTickCount64()+timeout_ms;
    for(;;) {
        DWORD code=0;const auto root_wait=WaitForSingleObject(process_,0);
        const bool root_closed=root_wait==WAIT_OBJECT_0;
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION accounting{};
        if(root_wait==WAIT_FAILED || !GetExitCodeProcess(process_,&code) ||
            !QueryInformationJobObject(job_,JobObjectBasicAccountingInformation,&accounting,sizeof(accounting),nullptr))
            return {GameTreeState::inspection_failed,root_closed,code};
        if(accounting.ActiveProcesses==0 && root_closed) return {GameTreeState::exited,root_closed,code};
        const auto now=GetTickCount64();if(now>=deadline) return {GameTreeState::active,root_closed,code};
        DWORD message=0;ULONG_PTR key=0;LPOVERLAPPED detail=nullptr;
        const auto remaining=static_cast<DWORD>((std::min)(deadline-now,static_cast<ULONGLONG>(MAXDWORD-1)));
        if(!GetQueuedCompletionStatus(port_,&message,&key,&detail,remaining) && GetLastError()!=WAIT_TIMEOUT)
            Sleep(static_cast<DWORD>((std::min)(remaining,static_cast<DWORD>(20))));
        // Notifications are hints. Always confirm the active count, including
        // after a failed notification dequeue. Only process/job inspection can
        // establish failure; notification delivery cannot contradict exited handles.
    }
}
}
