// Console-only developer tool: existing dump, stack/module metadata only.
// Never attaches to a live process, opens a window, or prints locals/memory.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dbgeng.h>
#include <dbghelp.h>
#include <wrl/client.h>
#include <cstdio>
using Microsoft::WRL::ComPtr;
struct DumpOutput final : IDebugOutputCallbacks {
    ULONG refs=1;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id,void** out) override {if(!out)return E_POINTER;*out=nullptr;if(id==__uuidof(IUnknown)||id==__uuidof(IDebugOutputCallbacks)){*out=this;AddRef();return S_OK;}return E_NOINTERFACE;}
    ULONG STDMETHODCALLTYPE AddRef() override {return ++refs;}
    ULONG STDMETHODCALLTYPE Release() override {const auto left=--refs;if(!left)delete this;return left;}
    HRESULT STDMETHODCALLTYPE Output(ULONG,PCSTR text) override {std::fputs(text,stdout);return S_OK;}
};
int wmain(int argc,wchar_t** argv){
    if(argc!=3)return 2;
    const auto engine=LoadLibraryExW(L"dbgeng.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);if(!engine)return 3;
    const auto create=reinterpret_cast<HRESULT(WINAPI*)(REFIID,void**)>(GetProcAddress(engine,"DebugCreate"));if(!create)return 3;
    ComPtr<IDebugClient5> client;if(FAILED(create(__uuidof(IDebugClient5),reinterpret_cast<void**>(client.GetAddressOf()))))return 3;
    ComPtr<IDebugControl4> control;ComPtr<IDebugSymbols3> symbols;if(FAILED(client.As(&control))||FAILED(client.As(&symbols)))return 3;
    auto output=new DumpOutput;client->SetOutputCallbacks(output);output->Release();
    symbols->SetSymbolPathWide(argv[2]);symbols->SetSymbolOptions(SYMOPT_UNDNAME|SYMOPT_DEFERRED_LOADS);
    if(FAILED(client->OpenDumpFileWide(argv[1],0))||FAILED(control->WaitForEvent(0,60000)))return 4;
    const auto result=control->Execute(DEBUG_OUTCTL_THIS_CLIENT,".ecxr; .exr -1; kn 35",DEBUG_EXECUTE_NOT_LOGGED);
    client->EndSession(DEBUG_END_PASSIVE);client->SetOutputCallbacks(nullptr);
    return FAILED(result)?5:0;
}
