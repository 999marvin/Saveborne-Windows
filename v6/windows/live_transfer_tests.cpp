#include "live_transfer.h"
#include <iostream>
#include <stdexcept>
#include <limits>
#include <vector>
namespace fs=std::filesystem;
namespace {
void require(bool ok){if(!ok)throw std::runtime_error("Transient transfer fixture failed");}
unsigned notifications=0;void changed(){++notifications;}
std::wstring self(){std::wstring text(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,text.data(),static_cast<DWORD>(text.size()));require(size && size<text.size());text.resize(size);return text;}
struct Process{PROCESS_INFORMATION value{};~Process(){if(value.hThread)CloseHandle(value.hThread);if(value.hProcess)CloseHandle(value.hProcess);}};
struct Event{HANDLE value;~Event(){if(value)CloseHandle(value);}};
void child_case(const fs::path& profile,bool crash){
    SECURITY_ATTRIBUTES security{sizeof(security),nullptr,TRUE};Event ready{CreateEventW(&security,TRUE,FALSE,nullptr)},done{CreateEventW(&security,TRUE,FALSE,nullptr)};require(ready.value && done.value);
    SIZE_T size=0;InitializeProcThreadAttributeList(nullptr,1,0,&size);std::vector<BYTE> storage(size);auto* attributes=reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(storage.data());require(InitializeProcThreadAttributeList(attributes,1,0,&size)!=FALSE);
    struct Attributes{LPPROC_THREAD_ATTRIBUTE_LIST value;~Attributes(){DeleteProcThreadAttributeList(value);}} cleanup{attributes};HANDLE allowed[]{ready.value,done.value};require(UpdateProcThreadAttribute(attributes,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST,allowed,sizeof(allowed),nullptr,nullptr)!=FALSE);
    const auto executable=self();auto command=L"\""+executable+L"\" --publisher \""+profile.wstring()+L"\" "+std::to_wstring(reinterpret_cast<std::uintptr_t>(ready.value))+L" "+std::to_wstring(reinterpret_cast<std::uintptr_t>(done.value))+(crash?L" crash":L" normal");STARTUPINFOEXW startup{};startup.StartupInfo.cb=sizeof(startup);startup.lpAttributeList=attributes;Process process;
    require(CreateProcessW(executable.c_str(),command.data(),nullptr,nullptr,TRUE,CREATE_NO_WINDOW|EXTENDED_STARTUPINFO_PRESENT,nullptr,nullptr,&startup.StartupInfo,&process.value)!=FALSE);require(WaitForSingleObject(ready.value,5000)==WAIT_OBJECT_0);
    const auto state=saveborne::read_live_transfer(profile);require(state && state->pid==process.value.dwProcessId && state->stage==12 && state->complete==8 && state->total==16 && saveborne::transfer_progress_text(state->stage,state->complete,state->total).find(L"50%")!=std::wstring::npos);
    SetEvent(done.value);require(WaitForSingleObject(process.value.hProcess,5000)==WAIT_OBJECT_0);DWORD code=0;require(GetExitCodeProcess(process.value.hProcess,&code) && code==(crash?7u:0u));require(WaitForSingleObject(state->owner.get(),0)==WAIT_OBJECT_0 && !saveborne::read_live_transfer(profile));require(!fs::exists(profile));
}
}
int wmain(int argc,wchar_t** argv){try{
    if(argc==6 && std::wstring_view(argv[1])==L"--publisher"){
        const auto ready=reinterpret_cast<HANDLE>(static_cast<std::uintptr_t>(std::stoull(argv[3]))),done=reinterpret_cast<HANDLE>(static_cast<std::uintptr_t>(std::stoull(argv[4])));
        saveborne::LiveTransferWriter writer(argv[2],std::string(32,'c'));writer.update(12,8,16);SetEvent(ready);require(WaitForSingleObject(done,5000)==WAIT_OBJECT_0);if(std::wstring_view(argv[5])==L"crash")ExitProcess(7);return 0;
    }
    require(argc==2);const std::wstring_view mode(argv[1]);
    if(mode==L"meter"){
        for(const auto stage:{8u,9u,10u,12u}){
            const auto quarter=saveborne::transfer_meter(stage,256,1024);require(quarter && !quarter->indeterminate && quarter->percent==25);
            const auto full=saveborne::transfer_meter(stage,std::numeric_limits<std::uint64_t>::max(),1);require(full && !full->indeterminate && full->percent==100);
            const auto unknown=saveborne::transfer_meter(stage,1,0);require(unknown && unknown->indeterminate && unknown->percent==0);
        }
        for(const auto stage:{1u,3u,6u,11u,13u}){const auto check=saveborne::transfer_meter(stage,1024,1024);require(check && check->indeterminate && check->percent==0);}
        require(!saveborne::transfer_meter(0,0,0) && !saveborne::transfer_meter(14,0,0));std::cout<<"Transfer meter fixture passed\n";return 0;
    }
    const auto profile=fs::temp_directory_path()/(L"saveborne-transfer-fixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(!fs::exists(profile));
    if(mode==L"basic"){
        require(!saveborne::read_live_transfer(profile));{
            saveborne::LiveTransferWriter writer(profile,std::string(32,'a'),changed);writer.update(10,25,100);auto state=saveborne::read_live_transfer(profile);require(state && state->binding==std::string(32,'a') && state->complete==25 && notifications==1);
            for(unsigned i=0;i<1000;++i)writer.update(10,25,100);require(notifications==1);writer.update(13,100,100);state=saveborne::read_live_transfer(profile);require(state && state->stage==13 && saveborne::transfer_progress_text(13,100,100).find(L'%')==std::wstring::npos);
            writer.update(12,std::numeric_limits<std::uint64_t>::max(),1);state=saveborne::read_live_transfer(profile);require(state && state->complete==1 && saveborne::transfer_progress_text(12,state->complete,state->total).find(L"100%")!=std::wstring::npos);
            writer.update(9,1,0);state=saveborne::read_live_transfer(profile);require(state && saveborne::transfer_progress_text(9,1,0).find(L'%')==std::wstring::npos);writer.clear();require(!saveborne::read_live_transfer(profile));
        }require(!saveborne::read_live_transfer(profile));require(!fs::exists(profile));
    }else if(mode==L"isolation"){
        auto old=std::make_unique<saveborne::LiveTransferWriter>(profile,std::string(32,'a'));old->update(10,1,10);const auto other=profile.wstring()+L"-other";saveborne::LiveTransferWriter separate(other,std::string(32,'b'));separate.update(12,5,10);require(saveborne::read_live_transfer(profile)->binding==std::string(32,'a') && saveborne::read_live_transfer(other)->binding==std::string(32,'b'));
        auto next=std::make_unique<saveborne::LiveTransferWriter>(profile,std::string(32,'c'));next->update(10,7,10);old.reset();require(saveborne::read_live_transfer(profile)->binding==std::string(32,'c'));next.reset();require(!saveborne::read_live_transfer(profile));require(!fs::exists(profile) && !fs::exists(other));
    }else if(mode==L"child-exit" || mode==L"child-crash")child_case(profile,mode==L"child-crash");else require(false);
    std::cout<<"Transient transfer console case passed; no UI, notification, network or save/config files used.\n";return 0;
}catch(...){std::cerr<<"Transient transfer console fixture failed.\n";return 1;}}
