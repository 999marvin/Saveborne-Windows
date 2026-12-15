#include "game_session.h"
#include <bcrypt.h>
#include <iostream>
#include <stdexcept>
#include <source_location>
#include <memory>
namespace fs=std::filesystem;
void require(bool ok,std::source_location at=std::source_location::current()) {
    if(!ok){std::cerr<<"Session assertion line "<<at.line()<<"\n";throw std::runtime_error("Session regression failed");}
}
struct Event {
    HANDLE value=nullptr;std::wstring name;
    Event(const std::wstring& text):name(text){value=CreateEventW(nullptr,TRUE,FALSE,name.c_str());require(value!=nullptr && GetLastError()!=ERROR_ALREADY_EXISTS);}
    ~Event(){if(value){SetEvent(value);CloseHandle(value);}}
};
std::wstring image() {
    std::wstring text(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,text.data(),static_cast<DWORD>(text.size()));
    require(size>0 && size<text.size());text.resize(size);return text;
}
int fixture_child(int argc,wchar_t** argv) {
    require(argc==5);const auto gate=OpenEventW(SYNCHRONIZE,FALSE,argv[2]);
    const auto ready=OpenEventW(EVENT_MODIFY_STATE,FALSE,argv[3]);const auto done=OpenEventW(EVENT_MODIFY_STATE,FALSE,argv[4]);
    require(gate && ready && done);
    // Publish only this synthetic child identity before the readiness signal.
    const auto pid_file=CreateFileW(L"child.pid",GENERIC_WRITE,FILE_SHARE_READ,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr);
    require(pid_file!=INVALID_HANDLE_VALUE);const auto pid=GetCurrentProcessId();DWORD written=0;
    require(WriteFile(pid_file,&pid,sizeof(pid),&written,nullptr)!=0 && written==sizeof(pid));CloseHandle(pid_file);
    require(SetEvent(ready)!=0);
    const auto result=WaitForSingleObject(gate,15000);require(result==WAIT_OBJECT_0);SetEvent(done);
    CloseHandle(gate);CloseHandle(ready);CloseHandle(done);return 0;
}
int fixture_parent(int argc,wchar_t** argv) {
    require(argc==12);require(fs::current_path()==fs::path(argv[5]));
    require(std::wstring(argv[6]).empty());require(std::wstring(argv[7])==L"space word");
    require(std::wstring(argv[8])==L"quote\"inside");require(std::wstring(argv[9])==L"trailing\\");
    require(std::wstring(argv[10])==L"日本語");require(std::wstring(argv[11])==L"&not-a-shell|argument");
    saveborne::GameCommand child{image(),{}, {L"--fixture-child",argv[2],argv[3],argv[4]},true};
    auto command=saveborne::game_command_line(child);STARTUPINFOW startup{};startup.cb=sizeof(startup);PROCESS_INFORMATION process{};
    require(CreateProcessW(child.executable.c_str(),command.data(),nullptr,nullptr,FALSE,CREATE_NO_WINDOW,nullptr,nullptr,&startup,&process)!=0);
    CloseHandle(process.hThread);CloseHandle(process.hProcess);return 17; // Launcher exits before its child.
}
int wmain(int argc,wchar_t** argv) {
    if(argc==4 && std::wstring_view(argv[1])==L"--inspect"){const auto error=saveborne::inspect_game_program(argv[2],argv[3]);std::cout<<"Read-only program/path inspection: Windows status "<<error<<". No process started.\n";return 0;}
    try {
        if(argc>1 && std::wstring(argv[1])==L"--fixture-child") return fixture_child(argc,argv);
        if(argc>1 && std::wstring(argv[1])==L"--fixture-parent") return fixture_parent(argc,argv);
        if(argc==2 && std::wstring_view(argv[1])==L"--fixture-abnormal-exit") ExitProcess(0xc000013a);
        if(argc==2 && std::wstring_view(argv[1])==L"--abnormal-exit-only") {
            saveborne::GameCommand command{image(),fs::path(image()).parent_path(),{L"--fixture-abnormal-exit"},true};
            saveborne::OwnedGameSession session;require(session.start(command));const auto result=session.wait(10000);
            require(result.state==saveborne::GameTreeState::exited && result.root_exited && result.root_exit_code==0xc000013a);
            std::cout<<"Abnormal synthetic close retained exact exit code and verified the complete owned tree.\n";return 0;
        }
        unsigned char nonce[16]{};require(BCryptGenRandom(nullptr,nonce,sizeof(nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);
        std::wstring prefix=L"Local\\SaveborneSessionFixture-";for(auto byte:nonce){prefix+=L"0123456789abcdef"[byte>>4];prefix+=L"0123456789abcdef"[byte&15];}
        const auto directory=fs::temp_directory_path()/prefix.substr(prefix.find(L'\\')+1);require(fs::create_directory(directory));
        for(unsigned pass=0;pass<3;++pass) {
            const auto part=prefix+std::to_wstring(pass);Event gate(part+L"gate"),ready(part+L"ready"),done(part+L"done");
            saveborne::GameCommand command{image(),fs::path(directory.wstring()+L"\\"),{L"--fixture-parent",gate.name,ready.name,done.name,directory.wstring(),L"",L"space word",L"quote\"inside",L"trailing\\",L"日本語",L"&not-a-shell|argument"},true};
            auto session=std::make_unique<saveborne::OwnedGameSession>();require(session->start(command));require(!session->start(command));
            require(WaitForSingleObject(ready.value,10000)==WAIT_OBJECT_0);
            const auto pid_file=CreateFileW((directory/L"child.pid").c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);
            require(pid_file!=INVALID_HANDLE_VALUE);DWORD child_pid=0,bytes=0;
            require(ReadFile(pid_file,&child_pid,sizeof(child_pid),&bytes,nullptr)!=0 && bytes==sizeof(child_pid));CloseHandle(pid_file);
            const auto child=OpenProcess(SYNCHRONIZE,FALSE,child_pid);require(child!=nullptr);
            saveborne::GameTreeObservation status{};
            for(unsigned attempt=0;attempt<20;++attempt){status=session->wait(50);if(status.root_exited)break;}
            require(status.state==saveborne::GameTreeState::active && status.root_exited && status.root_exit_code==17);
            if(pass==1) session.reset(); // Tracking release must not kill the child.
            require(SetEvent(gate.value)!=0);require(WaitForSingleObject(done.value,10000)==WAIT_OBJECT_0);
            require(WaitForSingleObject(child,10000)==WAIT_OBJECT_0);CloseHandle(child);require(fs::remove(directory/L"child.pid"));
            // A zero-time observation must detect completion without consuming
            // an ACTIVE_PROCESS_ZERO packet. Notifications are not the authority.
            if(session) {
                auto closed=session->wait(pass==2?0:10000);
                // Job accounting can settle after the individual process handle
                // signals. Exercise query-only fallback without assuming instant
                // accounting propagation or consuming completion-port packets.
                if(pass==2) for(unsigned retry=0;retry<200 && closed.state==saveborne::GameTreeState::active;++retry) {Sleep(5);closed=session->wait(0);}
                require(closed.state==saveborne::GameTreeState::exited && closed.root_exit_code==17);
            }
        }
        saveborne::GameCommand bad{image(),directory,{std::wstring(L"bad\0argument",12)},true};
        saveborne::OwnedGameSession rejected;require(!rejected.start(bad));
        const auto expected=fs::canonical(fs::temp_directory_path())/directory.filename();require(fs::canonical(directory)==expected);require(fs::remove(directory));
        std::cout<<"Owned game session: child tracking, root exit code, exact arguments and non-terminating cleanup passed.\n";return 0;
    } catch(...) {std::cerr<<"Owned game session regression failed.\n";return 1;}
}
