#include "profile_jobs.h"
#include "profile_key.h"
#include "profile_store.h"
#include "profile_process_guard.h"
#include "game_session.h"
#include "recovery_pins.h"
#include <vector>
#include <thread>
#include <chrono>
namespace {
struct Platform {saveborne::OwnedGameSession game;bool hide;saveborne::LauncherProgress progress=nullptr;void* progress_context=nullptr;};
std::uint32_t start(void* context,const wchar_t* exe,std::size_t exe_length,const SaveborneWideName* args,std::size_t count,const wchar_t* cwd,std::size_t cwd_length) noexcept {
    try {
        auto& platform=*static_cast<Platform*>(context);
        saveborne::GameCommand command{std::wstring(exe,exe_length),std::wstring(cwd,cwd_length),{},platform.hide};
        command.arguments.reserve(count);for(std::size_t i=0;i<count;++i) command.arguments.emplace_back(args[i].text,args[i].length);
        if(!platform.game.start(command))return 1;if(platform.progress){try{platform.progress(platform.progress_context,2,0,0);}catch(...){}}return 0;
    } catch(...) {return 1;}
}
std::uint32_t wait(void* context,std::int32_t* exit_code) noexcept {
    auto& platform=*static_cast<Platform*>(context);
    for(;;) {
        const auto result=platform.game.wait(30000);
        if(result.state==saveborne::GameTreeState::exited) {*exit_code=static_cast<std::int32_t>(result.root_exit_code);return 0;}
        if(result.state!=saveborne::GameTreeState::active) return 1;
    }
}
}
namespace saveborne {
ProfileJobResult profile_launch_settings(const std::filesystem::path& profile,const std::string& request) noexcept{
    try{PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};const auto parent=profile.wstring();std::vector<wchar_t> text(65536);std::uint32_t code=6;for(unsigned attempt=0;attempt<5;++attempt){code=saveborne_profile_launch_settings(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),text.data(),text.size());if(code!=6)break;if(attempt<4)std::this_thread::sleep_for(std::chrono::milliseconds(25*(attempt+1)));}return {code,code==0?std::wstring(text.data()):std::wstring{}};}catch(...){return {7,{}};}
}
ProfileJobResult launch_cloud_profile_game_with_sources(const std::filesystem::path& profile,const std::string& binding,const std::string& request,const std::string& client,bool hide_window,const void* cancel,LauncherProgress progress,void* progress_context) noexcept {
    try{
        PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};
        const auto downloads=profile/L"Downloads-v1";if(ensure_private_profile_directory(downloads)!=KeyStatus::ok)return {22,{}};
        PinnedLocalDirectory downloads_pin;if(!downloads_pin.open(downloads))return {22,{}};
        Platform platform;platform.hide=hide_window;platform.progress=progress;platform.progress_context=progress_context;const auto parent=profile.wstring();std::vector<wchar_t> text(65536);
        detail::RestorePins restore_pins;
        const auto observed=+[](void* context,std::uint32_t phase,std::uint64_t done,std::uint64_t total)noexcept{auto& platform=*static_cast<Platform*>(context);if(platform.progress){try{platform.progress(platform.progress_context,phase,done,total);}catch(...){}}};
        const auto code=saveborne_profile_launch_cloud_observed(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(client.data()),client.size(),reinterpret_cast<const std::uint8_t*>(binding.data()),binding.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),cancel,detail::profile_process_check,start,wait,&platform,detail::pin_recovery_path,detail::rename_recovery_path,&restore_pins,observed,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{},0,platform.game.last_start_error()};
    }catch(...){return {7,{}};}
}
ProfileJobResult launch_local_profile_game_with_sources(const std::filesystem::path& profile,const std::string& binding,const std::string& scan,bool hide_window,const void* cancel) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        Platform platform;platform.hide=hide_window;const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_launch_local_planned(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(binding.data()),binding.size(),reinterpret_cast<const std::uint8_t*>(scan.data()),scan.size(),cancel,detail::profile_process_check,start,wait,&platform,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{},0,platform.game.last_start_error()};
    } catch(...) {return {7,{}};}
}
ProfileJobResult launch_local_profile_game(const std::filesystem::path& profile,const std::string& binding,bool hide_window) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile)) return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok) return {21,{}};
        Platform platform;platform.hide=hide_window;const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_launch_local(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(binding.data()),binding.size(),start,wait,&platform,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{},0,platform.game.last_start_error()};
    } catch(...) {return {7,{}};}
}
}
