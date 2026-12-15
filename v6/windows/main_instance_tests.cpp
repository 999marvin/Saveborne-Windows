#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "main_instance.h"
#include "native_notifications.h"
#include "launch_status.h"
#include "runtime_locator.h"
#include <fstream>
#include <iostream>
#include <atomic>
#include <thread>
int wmain(){try{
    const auto saving=saveborne::notice_xml(saveborne::NativeNotice::saving);if(saving.find(L"duration=\"long\"")==std::wstring::npos || saving.find(L"{progressText}")!=std::wstring::npos || saving.find(L"{progressValueString}")==std::wstring::npos || saveborne::notice_xml(saveborne::NativeNotice::checking).find(L"indeterminate")==std::wstring::npos)throw std::runtime_error("Notification bindings");
    if(saveborne::launch_severity(44)!=1 || saveborne::launch_severity(81)!=2 || saveborne::launch_severity(0)!=0 || saveborne::launch_display_severity(2,0)!=1 || saveborne::launch_display_severity(5,0)!=0 || saveborne::launch_display_severity(2,81)!=2)throw std::runtime_error("Severity");
    const auto key=L"Local\\Saveborne.MainUI.Fixture."+std::to_wstring(GetCurrentProcessId());saveborne::MainInstance primary;if(!primary.acquire(key,false))throw std::runtime_error("Primary registration");
    WNDCLASSW type{};type.lpfnWndProc=DefWindowProcW;type.hInstance=GetModuleHandleW(nullptr);type.lpszClassName=L"SaveborneMainInstanceFixture";if(!RegisterClassW(&type))throw std::runtime_error("Fixture class");
    HWND window=CreateWindowW(type.lpszClassName,L"Synthetic hidden window",WS_OVERLAPPEDWINDOW,0,0,100,100,nullptr,nullptr,type.hInstance,nullptr);if(!window)throw std::runtime_error("Fixture window");unsigned activations=0,updates=0;primary.bind(window,[&]{++activations;},[&]{++updates;});
    std::atomic<bool> done=false,secondary=false;std::thread other([&]{saveborne::MainInstance candidate;secondary=!candidate.acquire(key,false);done=true;});while(!done){MSG message{};while(PeekMessageW(&message,nullptr,0,0,PM_REMOVE)){TranslateMessage(&message);DispatchMessageW(&message);}Sleep(1);}other.join();
    // The test suppresses desktop activation: messages target only this hidden
    // fixture, never an actual Saveborne window or another monitor.
    SendMessageW(window,saveborne::activation_message(),0,0);SendMessageW(window,saveborne::activity_message(),0,0);if(!secondary || activations!=1 || updates!=1)throw std::runtime_error("Single instance routing");DestroyWindow(window);UnregisterClassW(type.lpszClassName,type.hInstance);
    const auto suffix=std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64());const auto registry=L"Software\\Saveborne\\RuntimeFixture-"+suffix;const auto root=std::filesystem::temp_directory_path()/(L"saveborne-runtime-fixture-"+suffix);if(!std::filesystem::create_directory(root))throw std::runtime_error("Fixture exists");
    for(const auto* version:{L"old",L"new"}){const auto folder=root/version;std::filesystem::create_directory(folder);std::ofstream(folder/L"Saveborne.exe")<<"synthetic app";std::ofstream(folder/L"Saveborne.Launcher.exe")<<"synthetic helper";}
    const auto old=root/L"old"/L"Saveborne.exe",fresh=root/L"new"/L"Saveborne.exe";std::filesystem::last_write_time(old,std::filesystem::last_write_time(fresh)-std::chrono::hours(1));
    if(!saveborne::register_current_runtime(old,registry.c_str()) || !saveborne::register_current_runtime(fresh,registry.c_str()) || !saveborne::register_current_runtime(old,registry.c_str()))throw std::runtime_error("Runtime registration");const auto runtime=saveborne::current_runtime(registry.c_str());if(!runtime || runtime->application!=fresh || runtime->launcher!=fresh.parent_path()/L"Saveborne.Launcher.exe")throw std::runtime_error("Runtime downgrade");
    if(RegDeleteKeyW(HKEY_CURRENT_USER,registry.c_str())!=ERROR_SUCCESS || std::filesystem::canonical(root)!=std::filesystem::canonical(std::filesystem::temp_directory_path())/root.filename())throw std::runtime_error("Fixture cleanup");std::filesystem::remove_all(root);
    std::cout<<"Single UI routing, notification binding/severity and current-runtime selection passed with isolated fixtures.\n";return 0;
}catch(...){std::cerr<<"Native notification/activation fixture failed\n";return 1;}}
