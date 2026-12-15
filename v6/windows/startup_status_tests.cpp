#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "profile_jobs.h"
#include "launch_host_state.h"
#include "launcher_job.h"
#include "launch_status.h"
#include "tray_icon.h"
#include "main_instance.h"
#include <fstream>
#include <iostream>
#include <thread>
#include <chrono>
#include <source_location>
namespace fs=std::filesystem;
static void require(bool value,std::source_location where=std::source_location::current()){if(!value){std::cerr<<"Fixture line "<<where.line()<<", Windows status "<<GetLastError()<<".\n";throw std::runtime_error("Isolated startup/status check failed");}}
int main(){try{
    constexpr auto warning=L"20:34:00.082  [WARNING 11] Mario Kart Retro Rewind";
    constexpr auto error=L"20:32:17.219  [ERROR 42] Reconnect Google Drive";
    constexpr auto info=L"20:34:00.203  [INFO] Wii Sports";
    require(saveborne::activity_line(warning).level==L"WARNING 11");
    require(saveborne::activity_line(info).message==L"Wii Sports");
    require(saveborne::activity_matches(warning,1,L"retro") && saveborne::activity_matches(warning,3,L"11"));
    require(!saveborne::activity_matches(warning,2,L"") && !saveborne::activity_matches(info,1,L""));
    require(saveborne::activity_matches(error,2,L"google") && !saveborne::activity_matches(error,4,L""));
    require(saveborne::activity_matches(info,4,L"sports") && !saveborne::activity_matches(info,0,L"missing"));
    require(saveborne::activity_matches(L"20:34:00.083  SmartSync finished \u00b7 10 synchronized \u00b7 1 need review \u00b7 3 failed",1,L""));
    require(saveborne::activity_matches(L"20:34:00.083  SmartSync finished \u00b7 10 synchronized \u00b7 0 need review \u00b7 0 failed",4,L""));
    std::cout<<"Activity filters and severity passed.\n";
    for(unsigned code:{5u,40u,41u,42u,43u,44u,55u,88u,109u,110u,140u,111u,126u,127u,128u,129u}){
        require(saveborne::offers_local_play(code,false,false));
        require(!saveborne::offers_local_play(code,true,false));
        require(!saveborne::offers_local_play(code,false,true));
        require(saveborne::local_play_prompt(code).find(L"The cloud check could not finish")==std::wstring::npos);
        require(saveborne::launch_dashboard_status(6,code,true).text.find(L"Previous session needs review")==std::wstring::npos);
    }
    for(unsigned code:{0u,6u,11u,48u,82u,83u,117u,118u,138u,139u})
        require(!saveborne::offers_local_play(code,false,false));
    require(!saveborne::offers_drive_sign_in(140));
    require(saveborne::local_play_prompt(140).find(L"Google storage is full")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,140,true).severity==1);
    require(saveborne::local_play_prompt(110).find(L"budget")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,139,true).text.find(L"Finish interrupted recovery")!=std::wstring::npos);
    std::cout<<"Pre-launch budget fallback, recovery hold and postgame retry exclusion passed.\n";
    const auto pending=saveborne::launch_dashboard_status(7,0,true);
    require(pending.severity==1 && pending.text.find(L"unconfirmed")!=std::wstring::npos);
    require(pending.text.find(L"Reconnect")==std::wstring::npos);
    require(pending.text!=saveborne::launch_dashboard_status(5,0,true).text);
    std::cout<<"Requeued login capture remains unconfirmed until receipt.\n";
    const std::string review="0000000000000001fedcba9876543210";
    const auto parsed=saveborne::parse_review_id(review);
    require(parsed && parsed->high==1 && parsed->low==0xfedcba9876543210ull);
    require(saveborne::review_binding({static_cast<WPARAM>(parsed->high),static_cast<std::uint64_t>(static_cast<LPARAM>(parsed->low))})==review);
    for(const auto invalid:{"","123","0000000000000001fedcba9876543210x","0000000000000001fedcba987654321z","-000000000000001fedcba9876543210"})
        require(!saveborne::parse_review_id(invalid));
    for(unsigned code:{128u,55u,88u,117u,118u,122u,123u,137u}){
        require(saveborne::matches_game_review(review,review,6,code,false,1));
        require(!saveborne::matches_game_review(review,"other",6,code,false,1));
        require(!saveborne::matches_game_review(review,review,6,code,true,1));
        require(!saveborne::matches_game_review(review,review,6,code,false,2));
        require(!saveborne::matches_game_review(review,review,5,code,false,1));
    }
    for(unsigned code:{128u,55u,88u}){
        const bool saved=code!=128;
        const saveborne::SteamReview request{std::string(review),L"steam-vault",42,code};
        require(request.matches(review,L"steam-vault",42,6,code,false,1,saved));
        require(!request.matches(review,L"default",42,6,code,false,1,saved));
        require(!request.matches(review,L"steam-vault",43,6,code,false,1,saved));
        require(!request.matches("different",L"steam-vault",42,6,code,false,1,saved));
        require(!request.matches(review,L"steam-vault",42,6,code,true,1,saved));
        require(!request.matches(review,L"steam-vault",42,6,code,false,1,!saved));
        require(!request.matches(review,L"steam-vault",42,6,code,false,2,saved));
        require(!request.matches(review,L"steam-vault",42,6,42,false,1,saved));
    }
    for(unsigned code:{40u,42u,43u}){
        require(saveborne::offers_drive_sign_in(code));
        for(unsigned targets:{1u,2u}){
            require(saveborne::matches_game_review(review,review,6,code,false,targets));
            require(!saveborne::matches_game_review(review,review,6,code,true,targets));
            require(!saveborne::matches_game_review(review,"other",6,code,false,targets));
            require(!saveborne::matches_game_review(review,review,7,code,false,targets));
        }
        require(!saveborne::matches_game_review(review,review,6,code,false,0));
        require(saveborne::launch_status_text(6,code).find(L"Reconnect Google Drive")!=std::wstring::npos);
    }
    for(unsigned code:{0u,41u,44u,45u,55u,129u})require(!saveborne::offers_drive_sign_in(code));
    require(saveborne::local_play_prompt(41).find(L"missing Google sign-in")!=std::wstring::npos);
    std::cout<<"Drive sign-in routing and paired save targets passed.\n";
    require(!saveborne::matches_game_review(review,review,6,44,false,1));
    for(unsigned code:{117u,118u,122u,123u,137u}){
        require(saveborne::offers_launch_setup(code) && !saveborne::offers_cloud_review(code));
        const auto status=saveborne::launch_dashboard_status(6,code,true);
        require(status.text.find(L"Previous session needs review")==std::wstring::npos);
        require(status.severity==saveborne::launch_severity(code));
        require(saveborne::launch_dashboard_status(6,code,true,true).severity==0);
    }
    for(unsigned code:{0u,6u,44u,55u,88u,119u,128u,130u})require(!saveborne::offers_launch_setup(code));
    std::cout<<"Targeted launch setup and retained error checks passed.\n";
    std::cout<<"Cloud review ID handoff and stale status rejection passed.\n";
    using saveborne::tray_activity_tip;
    require(tray_activity_tip(L"Uploading 100%",L"Example",L"Batch",L"Queue",L"Verified")==L"Saveborne\nUploading 100%\nExample");
    require(tray_activity_tip({}, {}, L"SmartSync 2 of 5", L"Queued", {})==L"Saveborne\nSmartSync 2 of 5");
    require(tray_activity_tip({}, {}, {}, L"2 games queued", L"Verified")==L"Saveborne\n2 games queued");
    require(tray_activity_tip({}, {}, {}, {}, L"Last launch failed")==L"Saveborne\nLast launch failed");
    require(tray_activity_tip({}, {}, {}, {}, {}).find(L"verified")==std::wstring::npos);
    require(tray_activity_tip(L"Checking",L"A\nB",{}, {}, {})==L"Saveborne\nChecking\nA B");
    std::wstring title(113,L'x');title+=wchar_t(0xd83d);title+=wchar_t(0xde00);title+=L"long title";
    const auto tip=tray_activity_tip(L"x",title,{}, {}, {});
    require(tip.size()==126 && tip.back()==L'\u2026' && tip[124]==L'x');
    std::cout<<"Tray progress, queue priority and Unicode limits passed.\n";
    for(const bool idle:{false,true}){
        const auto incoming=saveborne::launch_dashboard_status(6,126,idle);
        const auto offline=saveborne::launch_dashboard_status(6,127,idle);
        require(incoming.severity==1 && incoming.text.find(L"download")!=std::wstring::npos);
        require(offline.severity==1 && offline.text.find(L"Google Drive")!=std::wstring::npos);
        require(saveborne::launch_dashboard_status(6,88,idle).text.find(L"conflict")!=std::wstring::npos);
    }
    require(saveborne::launch_dashboard_status(6,129,true).text.find(L"Google sign-in")!=std::wstring::npos);
    require(saveborne::local_play_prompt(129).find(L"missing Google sign-in")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,128,true).text.find(L"Recover cloud save")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,128,false).severity==1);
    require(saveborne::local_play_prompt(128).find(L"will not upload")!=std::wstring::npos);
    require(saveborne::local_play_prompt(126).find(L"older progress")!=std::wstring::npos);
    require(saveborne::local_play_prompt(127).find(L"older progress")==std::wstring::npos);
    require(saveborne::launch_dashboard_status(8,0,true).text==L"No save detected yet" && saveborne::launch_dashboard_status(8,0,true).severity==0);
    require(saveborne::launch_dashboard_status(6,82,true).text==L"Previous session needs review" && saveborne::launch_dashboard_status(6,82,true).severity==1);
    require(saveborne::launch_dashboard_status(6,82,false).severity==2 && saveborne::launch_dashboard_status(6,82,false).text.find(L"saved or confirmed")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,82,true,true).severity==0 && saveborne::launch_dashboard_status(5,0,true).text==L"Synchronization verified" && saveborne::launch_dashboard_status(2,0,false).text==L"Playing · sync after exit");
    const auto temp=fs::temp_directory_path();const auto root=temp/(L"saveborne-startup-fixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(!fs::exists(root));require(saveborne::create_profile(root).code==0);
    const auto quote=[](fs::path path){const auto bytes=path.generic_string();return std::string("\"")+bytes+"\"";};
    const auto request=std::string("{\"locations\":{\"documents\":")+quote(root/L"documents")+",\"roaming\":"+quote(root/L"roaming")+",\"local\":"+quote(root/L"local")+"}}";
    const auto lockfile=CreateFileW((root/L"saveborne-config-v1"/L"profile.lock").c_str(),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);require(lockfile!=INVALID_HANDLE_VALUE);OVERLAPPED position{};require(LockFileEx(lockfile,LOCKFILE_EXCLUSIVE_LOCK|LOCKFILE_FAIL_IMMEDIATELY,0,MAXDWORD,MAXDWORD,&position)!=0);
    std::thread release([lockfile]{Sleep(140);CloseHandle(lockfile);});const auto discovered=saveborne::discover_profile_saves(root,request);release.join();require(discovered.code==0);std::cout<<"Startup discovery recovered from a synthetic profile-lock collision.\n";
    const auto reader=CreateFileW((root/L"saveborne-config-v1"/L"profile.lock").c_str(),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);require(reader!=INVALID_HANDLE_VALUE);OVERLAPPED read_position{};require(LockFileEx(reader,LOCKFILE_FAIL_IMMEDIATELY,0,MAXDWORD,MAXDWORD,&read_position)!=0);const auto shared=saveborne::discover_profile_saves(root,request);CloseHandle(reader);require(shared.code==0);std::cout<<"Concurrent profile readers no longer fail each other at startup.\n";
    require(saveborne::discover_profile_saves(root,"{invalid").code==1);std::cout<<"Malformed discovery still reports failure.\n";
    require(saveborne::launch_host_state(root)==saveborne::LaunchHostState::idle);const auto lease=root/L"launch-host.lock";require(!fs::exists(lease));{std::ofstream file(lease);file<<"";}const auto active=CreateFileW(lease.c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_EXISTING,0,nullptr);require(active!=INVALID_HANDLE_VALUE);require(saveborne::launch_host_state(root)==saveborne::LaunchHostState::busy);require(saveborne::hold_pending_launch_sync(root,"{}").code==6);CloseHandle(active);require(saveborne::launch_host_state(root)==saveborne::LaunchHostState::idle);fs::create_hard_link(lease,root/L"other-link");require(saveborne::launch_host_state(root)==saveborne::LaunchHostState::unavailable);std::cout<<"Host state follows kernel ownership; active review is blocked, stale filenames and unsafe links are distinguished.\n";
    require(fs::canonical(root).parent_path()==fs::canonical(temp) && root.filename().wstring().starts_with(L"saveborne-startup-fixture-"));fs::remove_all(root);return 0;
}catch(...){std::cerr<<"Isolated startup/status fixture failed.\n";return 1;}}
