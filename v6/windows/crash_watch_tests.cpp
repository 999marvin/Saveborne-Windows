#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "crash_watch.h"
#include <fstream>
#include <iostream>
#include <stdexcept>
namespace fs=std::filesystem;
void check(bool value){if(!value)throw std::runtime_error("Crash watcher fixture failed");}
int wmain(int argc,wchar_t** argv){
    if(argc==2 && std::wstring_view(argv[1])==L"--child-ok")return 0;
    if(argc==2 && std::wstring_view(argv[1])==L"--child-fail"){ExitProcess(0xc0000005);}
    if(argc!=2)return 1;fs::path root;
    try{
        if(std::wstring_view(argv[1])==L"scope"){
            const auto pid=GetCurrentProcessId();const auto own=std::to_string(pid),other=std::to_string(pid+1);
            const auto result=saveborne::crash_breadcrumbs(" event=2 value=00000003\n pid="+own+" event=6 value=00000000\n pid="+other+" event=2 value=00000005\n pid="+own+" event=5 value=c0000005\n",pid);
            check(result.operation==6 && result.event==5 && result.value==0xc0000005);
            const auto restart=saveborne::crash_breadcrumbs(" event=2 value=00000003\n event=1 value=00000000\n event=5 value=c0000005\n",pid);check(restart.operation==0 && restart.event==5);
            const auto legacy=saveborne::crash_breadcrumbs(" event=2 value=00000003\n event=6 value=00000000\n",pid);check(legacy.operation==6 && legacy.event==6);
            std::cout<<"Crash breadcrumb scope fixture passed\n";return 0;
        }
        GUID id{};check(SUCCEEDED(CoCreateGuid(&id)));wchar_t text[40]{};check(StringFromGUID2(id,text,40)>0);root=fs::temp_directory_path()/(L"saveborne-crashwatch-test-"+std::wstring(text));check(fs::create_directory(root));
        const bool breadcrumbs=std::wstring_view(argv[1])==L"breadcrumbs";
        const bool shutdown=std::wstring_view(argv[1])==L"shutdown";
        const bool failure=breadcrumbs || shutdown || std::wstring_view(argv[1])==L"failure";check(failure || std::wstring_view(argv[1])==L"normal");
        if(breadcrumbs){check(saveborne::ensure_private_profile_directory(root/L"Diagnostics")==saveborne::KeyStatus::ok);std::ofstream log(root/L"Diagnostics/events.log");log<<"synthetic-private-value-not-for-report\n event=13 value=00000002\n event=14 value=00000000\n event=16 value=00000000\n event=17 value=00000001\n event=5 value=c0000005\n";check(static_cast<bool>(log));}
        const auto exe=saveborne::current_executable();auto command=L"\""+exe+L"\" "+(failure?L"--child-fail":L"--child-ok");STARTUPINFOW startup{};startup.cb=sizeof(startup);PROCESS_INFORMATION child{};check(CreateProcessW(exe.c_str(),command.data(),nullptr,nullptr,FALSE,CREATE_NO_WINDOW,nullptr,nullptr,&startup,&child)!=FALSE);CloseHandle(child.hThread);
        if(shutdown){check(saveborne::ensure_private_profile_directory(root/L"Diagnostics")==saveborne::KeyStatus::ok);std::ofstream log(root/L"Diagnostics/events.log");log<<"private-value-never-in-report\n pid="<<child.dwProcessId<<" event=2 value=00000003\n pid="<<child.dwProcessId<<" event=6 value=00000000\n pid="<<GetCurrentProcessId()<<" event=2 value=00000005\n";check(static_cast<bool>(log));}
        const auto result=saveborne::watch_crash_process(child.hProcess,root/L"Diagnostics",false);CloseHandle(child.hProcess);check(static_cast<DWORD>(result)==(failure?0xc0000005u:0u));
        if(failure){unsigned files=0;for(const auto& item:fs::directory_iterator(root/L"Diagnostics")){if(item.path().extension()!=L".txt")continue;++files;std::ifstream input(item.path());std::string report((std::istreambuf_iterator<char>(input)),{});check(report.find("0xc0000005")!=std::string::npos && report.size()<2048);if(breadcrumbs)check(report.find("Last operation: automatic launch save result")!=std::string::npos && report.find("Last diagnostic event: 5")!=std::string::npos && report.find("synthetic-private-value")==std::string::npos);if(shutdown)check(report.find("Last operation: closing application")!=std::string::npos && report.find("Last diagnostic event: 6")!=std::string::npos && report.find("private-value-never")==std::string::npos);}check(files==1);}else check(!fs::exists(root/L"Diagnostics"));
        const auto attributes=GetFileAttributesW(root.c_str());check(attributes!=INVALID_FILE_ATTRIBUTES && !(attributes&FILE_ATTRIBUTE_REPARSE_POINT) && fs::canonical(root)==fs::canonical(fs::temp_directory_path())/root.filename());fs::remove_all(root);std::cout<<"Native crash watcher fixture passed\n";return 0;
    }catch(...){std::cerr<<"Native crash watcher fixture failed; synthetic files retained\n";return 1;}
}
