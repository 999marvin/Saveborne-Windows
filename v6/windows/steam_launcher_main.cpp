#include "runtime_locator.h"
#include "steam_launcher.h"
#include <shellapi.h>
int WINAPI wWinMain(HINSTANCE,HINSTANCE,PWSTR,int){
    int count=0;auto** arguments=CommandLineToArgvW(GetCommandLineW(),&count);std::wstring id;
    if(arguments && count==3 && std::wstring_view(arguments[1])==L"--launch-id" && saveborne::steam_launch_id(arguments[2]))id=arguments[2];if(arguments)LocalFree(arguments);
    if(id.empty())return ERROR_INVALID_PARAMETER;
    if(const auto result=saveborne::forward_current_launcher(id))return *result;
    MessageBoxW(nullptr,L"Open Saveborne once to register the current version, then start this game again. No game or save operation was started.",L"Saveborne launcher unavailable",MB_OK|MB_ICONWARNING);
    return ERROR_FILE_NOT_FOUND;
}
