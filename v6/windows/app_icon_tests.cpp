#include "app_resources.h"
#include <windows.h>
#include <iostream>
int wmain(int argc,wchar_t** argv){
    if(argc!=4)return 2;
    for(int index=1;index<argc;++index){
        const auto module=LoadLibraryExW(argv[index],nullptr,LOAD_LIBRARY_AS_DATAFILE|LOAD_LIBRARY_AS_IMAGE_RESOURCE);
        if(!module)return 1;
        bool valid=true;
        for(const int size:{16,32,48,64}){
            const auto icon=static_cast<HICON>(LoadImageW(module,MAKEINTRESOURCEW(IDI_SAVEBORNE),IMAGE_ICON,size,size,LR_DEFAULTCOLOR));
            ICONINFO info{};BITMAP bitmap{};
            const bool decoded=icon && GetIconInfo(icon,&info);
            valid=valid && decoded && info.hbmColor && GetObjectW(info.hbmColor,sizeof(bitmap),&bitmap)
                && bitmap.bmWidth==size && bitmap.bmHeight==size;
            if(info.hbmColor)DeleteObject(info.hbmColor);if(info.hbmMask)DeleteObject(info.hbmMask);if(icon)DestroyIcon(icon);
        }
        FreeLibrary(module);if(!valid)return 1;
    }
    std::cout<<"Application and both launchers contain Windows-decodable icons at four sizes. No application was executed or window opened.\n";
}
