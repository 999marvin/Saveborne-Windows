#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "steam_launcher.h"
#include "runtime_locator.h"
#include <fstream>
#include <iostream>
#include <source_location>
namespace fs=std::filesystem;
static constexpr wchar_t binding[]=L"0123456789abcdef0123456789abcdef";
static void require(bool value,std::source_location where=std::source_location::current()){if(!value){std::cerr<<"Fixture assertion line "<<where.line()<<", Windows status "<<GetLastError()<<".\n";throw std::runtime_error("Steam forwarder fixture");}}
static std::string read(const fs::path& path){std::ifstream input(path,std::ios::binary);return {std::istreambuf_iterator<char>(input),{}};}
static int cache_scenario(std::wstring_view scenario){
    const auto root=fs::temp_directory_path()/(L"saveborne-steam-cache-fixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(fs::create_directory(root));require(fs::create_directory(root/L"build"));
    const auto source=root/L"build"/L"Saveborne.Steam.exe",legacy=root/L"Launcher"/L"Saveborne.Steam.exe";
    const auto write=[](const fs::path& path,std::string_view bytes){std::ofstream output(path,std::ios::binary|std::ios::trunc);require(bool(output));output<<bytes;require(bool(output));};
    write(source,"new verified synthetic image");require(saveborne::ensure_private_profile_directory(legacy.parent_path())==saveborne::KeyStatus::ok);write(legacy,"old or unrelated program, do not overwrite");
    if(scenario==L"cache"){
        const auto first=saveborne::resolve_steam_launcher(source,legacy);require(first.status==saveborne::SteamLauncherInstall::ready);require(first.path!=legacy && read(first.path)==read(source));require(first.path.parent_path().filename().wstring().size()==64);
        require(saveborne::resolve_steam_launcher(source,legacy).path==first.path);
        write(source,"a newer verified synthetic image");const auto next=saveborne::resolve_steam_launcher(source,legacy);require(next.status==saveborne::SteamLauncherInstall::ready && next.path!=first.path);require(read(next.path)==read(source));require(read(first.path)=="new verified synthetic image");
    }else if(scenario==L"collision"){
        const auto first=saveborne::resolve_steam_launcher(source,legacy);require(first.status==saveborne::SteamLauncherInstall::ready);write(first.path,"unrecognized cache contents");
        const auto refused=saveborne::resolve_steam_launcher(source,legacy);require(refused.status==saveborne::SteamLauncherInstall::different && refused.path.empty());require(read(first.path)=="unrecognized cache contents");
        write(first.path,read(source));const auto lock=CreateFileW(first.path.c_str(),GENERIC_READ,0,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);require(lock!=INVALID_HANDLE_VALUE);const auto held=saveborne::resolve_steam_launcher(source,legacy);CloseHandle(lock);require(held.status!=saveborne::SteamLauncherInstall::ready);require(read(first.path)==read(source));
    }else if(scenario==L"unsafe"){
        const auto outside=root/L"Outside";require(fs::create_directory(outside));const auto link=legacy.parent_path()/L"images";
        const auto command=L"cmd /d /c mklink /J \""+link.wstring()+L"\" \""+outside.wstring()+L"\"";
        STARTUPINFOW startup{};startup.cb=sizeof(startup);startup.dwFlags=STARTF_USESHOWWINDOW;startup.wShowWindow=SW_HIDE;PROCESS_INFORMATION process{};auto mutable_command=command;require(CreateProcessW(nullptr,mutable_command.data(),nullptr,nullptr,FALSE,CREATE_NO_WINDOW,nullptr,nullptr,&startup,&process));CloseHandle(process.hThread);require(WaitForSingleObject(process.hProcess,10000)==WAIT_OBJECT_0);DWORD code=1;require(GetExitCodeProcess(process.hProcess,&code));CloseHandle(process.hProcess);require(code==0);
        const auto rejected=saveborne::resolve_steam_launcher(source,legacy);require(fs::remove(link));require(rejected.status==saveborne::SteamLauncherInstall::unsafe && rejected.path.empty());require(fs::is_empty(outside));
        require(saveborne::resolve_steam_launcher(root/L"wrong.exe",legacy).status==saveborne::SteamLauncherInstall::unsafe);
    }else throw std::runtime_error("unknown synthetic scenario");
    require(read(legacy)=="old or unrelated program, do not overwrite");require(fs::canonical(root)==fs::canonical(fs::temp_directory_path())/root.filename());fs::remove_all(root);std::cout<<"Steam helper cache scenario passed; no app, Steam or game was started.\n";return 0;
}
int wmain(int argc,wchar_t** argv){
    if(argc==4 && std::wstring_view(argv[1])==L"--launch-id" && std::wstring_view(argv[2])==binding && std::wstring_view(argv[3])==L"--local-only")return 39;
    if(argc==3)return std::wstring_view(argv[1])==L"--launch-id" && std::wstring_view(argv[2])==binding?37:38;
    try{
        // Console maintenance: deploy only the verified helper image. This never
        // starts it or accesses a Steam library, profile, game or save.
        if(argc==4 && std::wstring_view(argv[1])==L"--prepare-image"){
            const auto prepared=saveborne::resolve_steam_launcher(argv[2],argv[3]);std::wcout<<L"Helper status "<<static_cast<unsigned>(prepared.status)<<L"; path "<<prepared.path.wstring()<<L"\n";return prepared.status==saveborne::SteamLauncherInstall::ready?0:1;
        }
        if(argc==2)return cache_scenario(argv[1]);
        require(saveborne::steam_launch_id(binding) && !saveborne::steam_launch_id(L"bad") && !saveborne::steam_launch_id(L"0123456789abcdef0123456789abcdef --other"));
        const auto suffix=std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64());const auto root=fs::temp_directory_path()/(L"saveborne-steam-forwarder-fixture-"+suffix);require(fs::create_directory(root));require(fs::create_directory(root/L"build"));
        const auto source=root/L"build"/L"Saveborne.Steam.exe",target=root/L"stable"/L"Saveborne.Steam.exe";std::ofstream(source,std::ios::binary)<<"synthetic launcher image";
        require(saveborne::prepare_steam_launcher(source,target)==saveborne::SteamLauncherInstall::ready);require(read(target)==read(source));require(saveborne::prepare_steam_launcher(source,target)==saveborne::SteamLauncherInstall::ready);
        std::ofstream(source,std::ios::binary|std::ios::trunc)<<"different synthetic image";require(saveborne::prepare_steam_launcher(source,target)==saveborne::SteamLauncherInstall::different);require(read(target)=="synthetic launcher image");
        // A registered synthetic process proves that forwarding preserves the
        // opaque ID and waits for/returns the child's exit code. No real profile.
        require(fs::create_directory(root/L"current"));wchar_t module[32768]{};require(GetModuleFileNameW(nullptr,module,32768)!=0);fs::copy_file(module,root/L"current"/L"Saveborne.exe");fs::copy_file(module,root/L"current"/L"Saveborne.Launcher.exe");
        const auto key=L"Software\\Saveborne\\SteamForwarderFixture-"+suffix;require(saveborne::register_current_runtime(root/L"current"/L"Saveborne.exe",key.c_str()));const auto result=saveborne::forward_current_launcher(binding,key.c_str());require(result && *result==37);const auto skipped=saveborne::forward_current_launcher(binding,key.c_str(),true);require(skipped && *skipped==39);
        const auto install=root/L"Programs"/L"Saveborne";
        require(fs::create_directories(install));
        auto set_path=[&](const fs::path& value){
            const auto text=value.wstring();
            require(RegSetKeyValueW(HKEY_CURRENT_USER,key.c_str(),L"InstallPath",REG_SZ,text.c_str(),static_cast<DWORD>((text.size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS);
        };
        set_path(root/L"current");
        require(!saveborne::installed_runtime(key.c_str(),root));
        set_path(install/L"");
        fs::copy_file(module,install/L"Saveborne.exe");
        require(!saveborne::installed_runtime(key.c_str(),root));
        fs::copy_file(module,install/L"Saveborne.Launcher.exe");
        const auto fallback=[&]{return saveborne::installed_runtime(key.c_str(),root);};
        const auto preferred=saveborne::launch_runtime(key.c_str(),fallback);
        require(preferred && preferred->application==root/L"current"/L"Saveborne.exe");
        fs::remove(root/L"current"/L"Saveborne.Launcher.exe");
        require(!saveborne::current_runtime(key.c_str()));
        const auto repaired=saveborne::launch_runtime(key.c_str(),fallback);
        require(repaired && repaired->launcher==install/L"Saveborne.Launcher.exe" && repaired->application==install/L"Saveborne.exe");
        require(!saveborne::launch_runtime(key.c_str(),[]()->std::optional<saveborne::CurrentRuntime>{throw std::runtime_error("unavailable installation");}));
        require(!saveborne::forward_current_launcher(binding,key.c_str()));
        require(RegDeleteKeyValueW(HKEY_CURRENT_USER,key.c_str(),L"Current")==ERROR_SUCCESS);
        require(saveborne::launch_runtime(key.c_str(),fallback).has_value());
        require(RegDeleteKeyW(HKEY_CURRENT_USER,key.c_str())==ERROR_SUCCESS);
        require(fs::canonical(root)==fs::canonical(fs::temp_directory_path())/root.filename());fs::remove_all(root);std::cout<<"Stable launcher deployment, unknown-file preservation and session forwarding passed with synthetic fixtures.\n";return 0;
    }catch(...){std::cerr<<"Steam launcher fixture failed; no private data logged.\n";return 1;}
}
