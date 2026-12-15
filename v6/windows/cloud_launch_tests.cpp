#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <winrt/base.h>
#include <bcrypt.h>
#include "launcher_job.h"
#include "launch_host_state.h"
#include "cloud_cancellation.h"
#include "native_notifications.h"
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <source_location>
#include <vector>
#include <thread>
#include <atomic>
#include <memory>
namespace fs=std::filesystem;
void require(bool condition,std::source_location where=std::source_location::current()){if(!condition){std::cerr<<"Fixture assertion line "<<where.line()<<".\n";throw std::runtime_error("Native cloud-launch bridge fixture failed");}}
std::string quote(const fs::path& path){const auto text=path.u8string();std::string result="\"";for(auto raw:text){const auto c=static_cast<char>(raw);if(c=='\\'||c=='\"')result+='\\';result+=c;}return result+'\"';}
std::vector<char> read(const fs::path& file){std::ifstream input(file,std::ios::binary);require(input.good());return {std::istreambuf_iterator<char>(input),std::istreambuf_iterator<char>()};}
struct Fixture{
    fs::path root;
    Fixture(){unsigned char nonce[16]{};require(BCryptGenRandom(nullptr,nonce,sizeof(nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)>=0);std::wstring name=L"saveborne-cloud-launch-fixture-";for(auto b:nonce){name+=L"0123456789abcdef"[b>>4];name+=L"0123456789abcdef"[b&15];}root=fs::temp_directory_path()/name;require(fs::create_directory(root));}
    ~Fixture(){const auto attributes=GetFileAttributesW(root.c_str());if(attributes==INVALID_FILE_ATTRIBUTES || attributes&FILE_ATTRIBUTE_REPARSE_POINT || fs::canonical(root)!=fs::canonical(fs::temp_directory_path())/root.filename() || !root.filename().wstring().starts_with(L"saveborne-cloud-launch-fixture-"))std::terminate();fs::remove_all(root);}
};
int wmain(int argc,wchar_t** argv){
    if(argc==2 && (std::wstring_view(argv[1])==L"--game" || std::wstring_view(argv[1])==L"--game-abnormal")){std::ofstream file(L"game.sav",std::ios::binary);file<<"synthetic after-game progress";const bool ok=file.good();file.close();if(std::wstring_view(argv[1])==L"--game-abnormal")ExitProcess(ok?0xc000013a:1);return ok?0:1;}
    try{
        if(argc==2 && std::wstring_view(argv[1])==L"--session-receipts"){
            winrt::init_apartment();
            using saveborne::SessionReceipt;
            const std::wstring id(32,L'a');
            const auto check=[&](const std::wstring& fields){return saveborne::session_receipt(id,L"{\"session_id\":\""+id+L"\","+fields+L"}");};
            require(check(LR"("state":"captured","snapshot_id":"fixture")")==SessionReceipt::captured);
            require(check(LR"("state":"captured")")==SessionReceipt::invalid);
            require(check(LR"("state":"no_save_yet")")==SessionReceipt::no_save);
            require(check(LR"("state":"no_save_yet","snapshot_id":"unexpected")")==SessionReceipt::invalid);
            require(check(LR"("state":"completed")")==SessionReceipt::completed);
            require(check(LR"("state":"held")")==SessionReceipt::held);
            require(check(LR"("state":false)")==SessionReceipt::invalid);
            require(saveborne::session_receipt(id,L"broken")==SessionReceipt::invalid);
            require(saveborne::session_receipt(id,LR"({"session_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","state":"completed"})")==SessionReceipt::invalid);
            std::cout<<"Capture and cloud replies matched the requested session. Invalid and unrelated receipts refused.\n";
            return 0;
        }
        if(argc==2 && std::wstring_view(argv[1])==L"--notice-phases"){
            const auto verification=saveborne::notice_xml(saveborne::NativeNotice::verifying),transfer=saveborne::notice_xml(saveborne::NativeNotice::transferring);
            require(verification.find(L"indeterminate")!=std::wstring::npos && verification.find(L"Verifying game saves")!=std::wstring::npos && verification.find(L"{progressValue}")==std::wstring::npos);
            require(transfer.find(L"{progressValue}")!=std::wstring::npos && transfer.find(L"before play")==std::wstring::npos && transfer.find(L"before the game")==std::wstring::npos);
            const auto held=saveborne::launch_dashboard_status(6,118,true);
            require(held.severity==1 && held.text.find(L"Launch setup")!=std::wstring::npos && saveborne::launch_severity(118)==1);
            const auto retry=saveborne::launch_dashboard_status(6,109,true);require(retry.severity==1 && retry.text.find(L"retry synchronization")!=std::wstring::npos && saveborne::launch_severity(109)==1);
            require(saveborne::launch_dashboard_status(9,0,true).text.find(L"interrupted")!=std::wstring::npos && saveborne::launch_dashboard_status(10,0,true).text.find(L"Local backup saved")!=std::wstring::npos);
            require(std::wstring_view(saveborne::notice_body(saveborne::NativeNotice::local_saving)).find(L"skipped")!=std::wstring_view::npos && std::wstring_view(saveborne::notice_body(saveborne::NativeNotice::local_only)).find(L"not changed")!=std::wstring_view::npos);
            std::cout<<"Verification is indeterminate; transfer bytes are separate from synchronized success. No notification was shown.\n";return 0;
        }
        Fixture fixture;const auto game=fixture.root/L"Game";require(fs::create_directory(game));const auto source=game/L"game.sav";{std::ofstream file(source,std::ios::binary);file<<"synthetic before-game progress";}
        std::wstring self(32768,L'\0');const auto length=GetModuleFileNameW(nullptr,self.data(),static_cast<DWORD>(self.size()));require(length>0&&length<self.size());self.resize(length);const auto executable=game/L"SaveborneSyntheticCloudBridge.exe";require(fs::copy_file(fs::path(self),executable));
        const auto id=std::string(32,'c'),key=std::string(64,'6');const auto config_file=fixture.root/L"fixture.json",profile=fixture.root/L"Profile";
        const auto config=std::string("{\"config_version\":4,\"cloud\":{\"recovery_key\":\"")+key+"\"},\"custom_targets\":[{\"id\":\"custom:fixture\",\"name\":\"Synthetic game\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"path\":"+quote(source)+"}],\"saveborne_process_bindings\":{\"custom:fixture\":["+quote(executable)+"]},\"saveborne_launch_bindings\":{\""+id+"\":{\"schema\":1,\"id\":\""+id+"\",\"name\":\"Synthetic game\",\"executable\":"+quote(executable)+",\"arguments\":[\"--game\"],\"working_directory\":"+quote(game)+",\"targets\":[\"custom:fixture\"],\"destination\":null,\"offline_policy\":\"allow_play_and_queue\",\"tracking\":\"owned_process_tree\",\"enabled\":true}}}";
        {std::ofstream file(config_file,std::ios::binary);auto text=config;if(argc==2 && (std::wstring_view(argv[1])==L"--local-only" || std::wstring_view(argv[1])==L"--abnormal-local" || std::wstring_view(argv[1])==L"--queue-drained" || std::wstring_view(argv[1])==L"--missing-command")){const auto at=text.find("\"destination\":null");require(at!=std::string::npos);text.replace(at,18,"\"destination\":{\"kind\":\"cloud\",\"route_id\":\"dddddddddddddddddddddddddddddddd\"}");text.insert(1,"\"saveborne_cloud_routes\":{\"dddddddddddddddddddddddddddddddd\":{\"id\":\"dddddddddddddddddddddddddddddddd\",\"provider\":\"google-drive\",\"account_identity\":\"account_1\",\"vault_identity\":\"folder_1\",\"key_context\":\"5c6c1aed4b77a7ac3603cceee7caf7009ce4e0f0d694677c684f4a79834e1bc0\"}},");}if(argc==2 && (std::wstring_view(argv[1])==L"--abnormal" || std::wstring_view(argv[1])==L"--abnormal-local")){const auto offset=text.find("\"--game\"");require(offset!=std::string::npos);text.replace(offset,8,"\"--game-abnormal\"");}file<<text;}require(saveborne::import_profile(config_file,profile).code==0);const auto protected_key=read(profile/L"profile-key.dpapi");
        const auto scan=std::string("{\"locations\":{\"documents\":")+quote(fixture.root/L"Empty"/L"Documents")+",\"roaming\":"+quote(fixture.root/L"Empty"/L"Roaming")+",\"local\":"+quote(fixture.root/L"Empty"/L"Local")+"}}";const std::string client=R"({"client_id":"123456789-test.apps.googleusercontent.com","client_secret":null})";
        const auto mode=argc==2?std::wstring_view(argv[1]):std::wstring_view{};
        const auto unchanged=[&]{const auto bytes=read(source);require(std::string(bytes.begin(),bytes.end())=="synthetic before-game progress" && read(profile/L"profile-key.dpapi")==protected_key && !fs::exists(profile/L"Backups"));};
        if(mode==L"--missing-command"){
            fs::rename(executable,game/L"RelocatedFixture.exe");
            for(const bool local_only:{false,true}){
                const auto held=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client,nullptr,nullptr,local_only);
                require(held.code==122 && !held.game_observed && !held.cloud_completed);
                const auto state=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"custom:fixture"})");
                require(!state.code && state.json.find(L"\"program_ready\":false")!=std::wstring::npos &&
                    state.json.find(L"\"session_active\":false")!=std::wstring::npos &&
                    state.json.find(L"\"code\":122")!=std::wstring::npos);
                unchanged();
            }
            std::cout<<"Missing command held before both launch modes with setup status and unchanged saves.\n";
            return 0;
        }
        if(mode==L"--queue-drained"){
            const auto before=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"custom:fixture"})");
            require(!before.code);
            const auto mismatch=saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client,nullptr,nullptr,nullptr,std::wstring(32,L'e'));
            require(mismatch.code==5 && mismatch.json==saveborne::queued_vault_changed);
            const auto same=saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client,nullptr,nullptr,nullptr,std::wstring(32,L'd'));
            require(!same.code && same.json==saveborne::no_pending_upload);
            const auto result=saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client);
            require(!result.code && result.json==saveborne::no_pending_upload);
            const auto after=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"custom:fixture"})");
            require(!after.code && before.json==after.json);
            const auto text=saveborne::notice_xml(saveborne::NativeNotice::queue_changed,0,L"Fixture");
            require(text.find(L"No upload was waiting")!=std::wstring::npos && text.find(L"verified")==std::wstring::npos);
            unchanged();
            std::cout<<"Drained queue avoided a transfer and preserved profile and saves.\n";return 0;
        }
        if(mode==L"--local-only"){
            const std::vector<std::wstring> cli{L"--launch-id",std::wstring(id.begin(),id.end()),L"--local-only"};require(saveborne::parse_launch_arguments(cli)==id);
            auto invalid=cli;invalid[2]=L"--unsafe";require(!saveborne::parse_launch_arguments(invalid));
            for(unsigned attempt=0;attempt<2;++attempt){const auto result=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,{},nullptr,nullptr,true);if(result.code)std::cerr<<"Local-only bridge status "<<result.code<<".\n";require(!result.code && result.local_only && result.game_observed && !result.cloud_completed && !result.game_exit_code);require(result.capture_status.find(L"\"state\":\"captured\"")!=std::wstring::npos);}
            require(read(profile/L"profile-key.dpapi")==protected_key);const auto state=saveborne::profile_launch_settings(profile,R"({"action":"background_read"})");require(!state.code && state.json.find(L"\"queued_targets\":[]")!=std::wstring::npos);
            require(saveborne::launch_dashboard_status(10,0,true).text.find(L"cloud sync skipped")!=std::wstring::npos && saveborne::launch_display_severity(10,0)==1);
            std::cout<<"Native local-only admission, repeated owned execution, encrypted capture and no automatic cloud queue passed.\n";return 0;
        }
        if(mode==L"--status-contention" || mode==L"--status-persistent"){
            require(saveborne::record_owned_launch_status(profile,id,6,82).code==0);
            const auto directory=profile/L"saveborne-config-v1";const auto lock_path=directory/L"profile.lock";
            HANDLE lock=CreateFileW(lock_path.c_str(),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);require(lock!=INVALID_HANDLE_VALUE);
            OVERLAPPED range{};require(LockFileEx(lock,LOCKFILE_EXCLUSIVE_LOCK|LOCKFILE_FAIL_IMMEDIATELY,0,MAXDWORD,MAXDWORD,&range));
            const bool persistent=mode==L"--status-persistent";
            std::jthread release([&]{if(!persistent){Sleep(60);UnlockFileEx(lock,0,MAXDWORD,MAXDWORD,&range);CloseHandle(lock);}});
            const auto result=saveborne::record_owned_launch_status(profile,id,7);
            release.join();if(persistent){UnlockFileEx(lock,0,MAXDWORD,MAXDWORD,&range);CloseHandle(lock);}
            if(!persistent && result.code)std::cerr<<"Final status write returned "<<result.code<<".\n";
            require(result.code==(persistent?6u:0u));
            const auto state=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"custom:fixture"})");require(state.code==0 && state.json.find(persistent?L"\"code\":82":L"\"stage\":7")!=std::wstring::npos);unchanged();
            std::cout<<"Final display status contention checked without launching, capturing or synchronizing.\n";return 0;
        }
        if(mode==L"--idle-cloud-lease"){
            const auto body=std::string("{\"action\":\"resolve_cloud_game\",\"route_id\":\"")+std::string(32,'0')+"\",\"snapshot_id\":\"1-"+std::string(32,'0')+"\",\"revision_id\":\""+std::string(64,'0')+"\",\"source\":{\"id\":\"custom:fixture\",\"name\":\"Synthetic save\",\"emulator\":\"Fixture engine\",\"kind\":\"FILE\",\"path\":"+quote(source)+",\"enabled\":true},\"expected_heads\":{\"custom:fixture\":[]}}";
            HANDLE active=CreateFileW((profile/L"launch-host.lock").c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL,nullptr);require(active!=INVALID_HANDLE_VALUE);const auto blocked=saveborne::profile_cloud_job(profile,client,body);CloseHandle(active);require(blocked.code==6);unchanged();const auto idle=saveborne::profile_cloud_job(profile,client,body);require(idle.code==111);unchanged();std::cout<<"Idle cloud choice shares the execution lease; live host refused, released host reached local validation only.\n";return 0;
        }
        if(mode==L"--abnormal" || mode==L"--abnormal-local"){
            const bool local=mode==L"--abnormal-local";
            const auto closed=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client,nullptr,nullptr,local);
            require(closed.local_only==local && saveborne::launch_display_code(closed)==141 && !saveborne::postgame_retry_pending(closed));
            const auto display=saveborne::profile_launch_settings(profile,R"({"action":"read","target_id":"custom:fixture"})");
            require(!display.code && display.json.find(L"\"stage\":7")!=std::wstring::npos && display.json.find(L"\"code\":141")!=std::wstring::npos);
            require(closed.code==0 && closed.game_observed && static_cast<DWORD>(closed.game_exit_code)==0xc000013a && !closed.cloud_completed && closed.capture_status.find(L"\"state\":\"captured\"")!=std::wstring::npos && read(profile/L"profile-key.dpapi")==protected_key);const auto states=saveborne::profile_launch_settings(profile,R"({"action":"session_summary"})");require(states.code==0 && states.json.find(L"review_required")!=std::wstring::npos);std::cout<<"Abnormal synthetic close was observed, backup retained for review, no cloud success fabricated.\n";return 0;
        }
        if(mode==L"--interrupted"){
            const auto prior=saveborne::launch_local_profile_game_with_sources(profile,id,scan,true,nullptr);require(prior.code==0 && prior.json.find(L"waiting_for_stable_saves")!=std::wstring::npos);
            const auto next=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client);require(next.code==0 && next.game_observed && next.game_exit_code==0 && read(profile/L"profile-key.dpapi")==protected_key);
            const auto states=saveborne::profile_launch_settings(profile,R"({"action":"session_summary"})");require(states.code==0 && states.json.find(L"review_required")!=std::wstring::npos && states.json.find(L"pending_sync")!=std::wstring::npos);std::cout<<"Stopped capture retained for review; next owned launch and backup completed.\n";return 0;
        }
        if(mode==L"--request" || mode==L"--safety"){
            const auto request=profile/L"launch-request.lock";HANDLE pending=CreateFileW(request.c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL,nullptr);require(pending!=INVALID_HANDLE_VALUE);
            if(mode==L"--safety"){CloseHandle(pending);pending=INVALID_HANDLE_VALUE;fs::create_hard_link(request,profile/L"request-alias");}
            const auto expected=mode==L"--request"?6u:22u;const auto held=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client);require(held.code==expected && !held.game_observed);require(saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client).code==expected);if(pending!=INVALID_HANDLE_VALUE)CloseHandle(pending);
            if(mode==L"--safety"){fs::remove(profile/L"request-alias");const auto marker=profile/L"launch-background.lock";{std::ofstream file(marker);file<<"";}fs::create_hard_link(marker,profile/L"marker-alias");require(saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client).code==22);}
            unchanged();std::cout<<"Foreground intent/unsafe request preserved saves and blocked retries and game spawn.\n";return 0;
        }
        if(mode==L"--transfer-timeout"){
            auto transfer=std::make_unique<saveborne::CloudTransferLease>();
            require(transfer->acquire(profile)==0);
            unsigned attempts=0,questions=0;
            const auto start=GetTickCount64();
            const auto launched=saveborne::launch_with_transfer_retry([&]{
                ++attempts;
                return saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client);
            },[&]{
                require(++questions==1 && GetTickCount64()-start>=30000);
                require(saveborne::launch_host_state(profile,L"launch-request.lock")==saveborne::LaunchHostState::idle);
                require(saveborne::launch_host_state(profile)==saveborne::LaunchHostState::busy);
                unchanged();
                transfer.reset();
                return true;
            });
            require(attempts==2 && questions==1 && !launched.code && launched.game_observed && launched.capture_confirmed);
            std::cout<<"Timed-out transfer released launch priority and explicit retry captured once.\n";return 0;
        }
        if(mode==L"--sync-handoff"){
            auto transfer=std::make_unique<saveborne::CloudTransferLease>();
            require(transfer->acquire(profile)==0);
            require(saveborne::launch_host_state(profile)==saveborne::LaunchHostState::busy);
            require(saveborne::launch_host_state(profile,L"launch-background.lock")==saveborne::LaunchHostState::busy);
            require(saveborne::profile_cloud_job(profile,client,R"({"action":"synchronize_game"})").code==6);
            struct Report{std::vector<std::uint32_t> phases;std::atomic_bool waiting=false;} report;
            const auto observer=[](void* context,std::uint32_t phase,std::uint64_t,std::uint64_t){
                auto& state=*static_cast<Report*>(context);state.phases.push_back(phase);
                if(phase==4)state.waiting=true;
            };
            bool intent=false,blocked=false;
            std::jthread release([&]{
                for(unsigned attempt=0;attempt<400 && !report.waiting;++attempt)Sleep(10);
                intent=saveborne::launch_host_state(profile,L"launch-request.lock")==saveborne::LaunchHostState::busy;
                transfer.reset();
                saveborne::CloudTransferLease next;
                blocked=next.acquire(profile)==6;
            });
            const auto launched=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client,observer,&report);
            release.join();
            require(intent && blocked && launched.code==0 && launched.game_observed && launched.capture_confirmed);
            require(report.phases==std::vector<std::uint32_t>({4,1,2,3}));
            saveborne::CloudTransferLease after;
            require(after.acquire(profile)==0 && read(profile/L"profile-key.dpapi")==protected_key);
            std::cout<<"SmartSync yielded to launch, prevented a second transfer, and admitted work after capture.\n";return 0;
        }
        if(mode==L"--handoff" || mode==L"--handoff-cancel"){
            const auto lock=[&](const wchar_t* name){const auto handle=CreateFileW((profile/name).c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL,nullptr);require(handle!=INVALID_HANDLE_VALUE);return handle;};
            HANDLE background=lock(L"launch-background.lock"),host=lock(L"launch-host.lock");saveborne::CloudCancellation cancelled;
            std::vector<std::uint32_t> phases;const auto observer=[](void* context,std::uint32_t phase,std::uint64_t,std::uint64_t){static_cast<std::vector<std::uint32_t>*>(context)->push_back(phase);};
            const bool stop=mode==L"--handoff-cancel";std::jthread release([&]{Sleep(150);if(stop)cancelled.request();else{CloseHandle(host);CloseHandle(background);}});
            const auto began=GetTickCount64();const auto result=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",cancelled.token(),true,client,observer,&phases);const auto elapsed=GetTickCount64()-began;release.join();
            if(stop){CloseHandle(host);CloseHandle(background);require(result.code==48 && !result.game_observed && elapsed<2000 && phases==std::vector<std::uint32_t>{4});unchanged();}
            else{require(result.code==0 && result.game_observed && elapsed>=100 && phases==std::vector<std::uint32_t>({4,1,2,3}));require(read(profile/L"profile-key.dpapi")==protected_key);}
            require(saveborne::notice_xml(saveborne::NativeNotice::waiting).find(L"indeterminate")!=std::wstring::npos);std::cout<<"Foreground wait yielded to the current synthetic transfer; cancellation and phase order checked.\n";return 0;
        }
        const auto before_launch=read(source);HANDLE lease=CreateFileW((profile/L"launch-host.lock").c_str(),GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL,nullptr);require(lease!=INVALID_HANDLE_VALUE);
        const auto refused=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client);require(saveborne::retry_pending_launch_sync(profile,"custom:fixture",scan,client).code==6);require(saveborne::hold_pending_launch_sync(profile,"{}").code==6);CloseHandle(lease);require(refused.code==6 && !refused.game_observed && read(source)==before_launch);
        std::vector<std::uint32_t> phases;const auto observer=[](void* context,std::uint32_t phase,std::uint64_t,std::uint64_t){static_cast<std::vector<std::uint32_t>*>(context)->push_back(phase);};
        const auto result=saveborne::run_local_launcher_job(profile,id,scan,L"Synthetic PC",nullptr,true,client,observer,&phases);require(phases==std::vector<std::uint32_t>({1,2,3}));
        if(result.code)std::cerr<<"Native bridge status "<<result.code<<".\n";
        require(result.code==0 && result.game_observed && result.game_exit_code==0 && !result.cloud_completed && result.capture_status.find(L"\"state\":\"captured\"")!=std::wstring::npos);
        require(read(profile/L"profile-key.dpapi")==protected_key);const auto after=read(source);require(std::string(after.begin(),after.end())=="synthetic after-game progress");
        const auto log_bytes=read(profile/L"Diagnostics"/L"Launcher"/L"events.log");const std::string log(log_bytes.begin(),log_bytes.end());require(log.find("event=18 value=00000001")!=std::string::npos && log.find("event=19 value=00000000")!=std::string::npos && log.find("event=20 value=")!=std::string::npos && log.find("game.sav")==std::string::npos && log.find("--game")==std::string::npos);
        std::cout<<"Native cloud-capable bridge preserved local policy, tracked owned exit and captured the synthetic save. No real account or cloud used.\n";return 0;
    }catch(const std::exception&){std::cerr<<"Native cloud-launch bridge fixture failed.\n";return 1;}
}
