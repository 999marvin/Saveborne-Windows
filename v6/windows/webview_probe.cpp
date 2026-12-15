#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <MddBootstrap.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.Web.WebView2.Core.h>
#include <winrt/Windows.Foundation.h>
#include <atomic>
#include <filesystem>
#include <iostream>
int wmain(){
    try {
        winrt::init_apartment(winrt::apartment_type::single_threaded);const PACKAGE_VERSION minimum{};
        winrt::check_hresult(MddBootstrapInitialize2(0x00010008,L"",minimum,MddBootstrapInitializeOptions_None));
        struct Runtime{~Runtime(){MddBootstrapShutdown();}}runtime;
        const auto queue=winrt::Microsoft::UI::Dispatching::DispatcherQueueController::CreateOnCurrentThread();
        const auto folder=std::filesystem::temp_directory_path()/(L"saveborne-webview-probe-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));
        if(!std::filesystem::create_directory(folder))return 2;
        const auto operation=winrt::Microsoft::Web::WebView2::Core::CoreWebView2Environment::CreateWithOptionsAsync(L"",folder.wstring(),nullptr);
        std::atomic_bool finished=false;operation.Completed([&](auto const&,auto){finished.store(true);});const auto start=GetTickCount64();
        while(!finished.load()) {if(GetTickCount64()-start>30000){std::cout<<"WebView2 environment probe timed out.\n";return 3;}MsgWaitForMultipleObjectsEx(0,nullptr,50,QS_ALLINPUT,MWMO_INPUTAVAILABLE);MSG message{};while(PeekMessageW(&message,nullptr,0,0,PM_REMOVE)){TranslateMessage(&message);DispatchMessageW(&message);}}
        const auto environment=operation.GetResults();if(!environment)return 4;
        std::cout<<"WebView2 packaged bridge activation and environment creation passed. No page, API key or save profile was opened.\n";return 0;
    }catch(winrt::hresult_error const& error){std::cout<<"WebView2 environment HRESULT 0x"<<std::hex<<static_cast<unsigned int>(error.code().value)<<"\n";return 1;}
    catch(...){std::cout<<"WebView2 environment probe failed.\n";return 1;}
}
