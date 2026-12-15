#include "cloud_setup_state.h"
#include <iostream>
#include <string_view>
int main(int argc,char** argv){
    if(argc!=2)return 2;
    using namespace saveborne;using S=CloudSetupStep;
    const std::string_view scenario=argv[1];bool ok=false;
    if(scenario=="first-run")ok=cloud_local_refresh_available(false,false,false,false)
        && cloud_setup_step(false,true,true,false,false,false)==S::account
        && cloud_setup_step(false,true,false,false,false,false)==S::registration
        && cloud_setup_step(false,false,true,false,false,false)==S::device;
    else if(scenario=="recovery-storage")ok=cloud_setup_step(false,true,true,true,false,false)==S::recovery
        && cloud_setup_step(false,true,true,true,true,false)==S::storage
        && cloud_setup_step(false,true,true,true,true,true)==S::backup;
    else if(scenario=="loading-retry")ok=!cloud_local_refresh_available(false,false,false,true)
        && cloud_setup_step(true,true,true,true,true,true)==S::loading
        && cloud_local_refresh_available(false,false,false,false)
        && !cloud_local_refresh_available(false,false,true,false)
        && !cloud_local_refresh_available(true,false,false,false)
        && !cloud_local_refresh_available(false,true,false,false);
    else return 2;
    if(!ok){std::cerr<<"Cloud setup state failed\n";return 1;}
    std::cout<<"Cloud setup state passed\n";return 0;
}
