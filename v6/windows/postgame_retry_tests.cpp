#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "background_agent.h"
#include "launcher_job.h"
#include "native_notifications.h"
#include "first_save_refresh.h"
#include <iostream>
#include <stdexcept>
#include <source_location>
void require(bool ok,std::source_location where=std::source_location::current()){if(!ok){std::cerr<<"Post-game retry assertion "<<where.line()<<'\n';throw std::runtime_error("retry fixture failed");}}
int main(){try{
    {
        saveborne::LauncherJobResult held;
        held.code=6;
        unsigned prompts=0,attempts=0;
        const auto cancel=[&]{return saveborne::launch_with_transfer_retry([&]{++attempts;return held;},[&]{++prompts;return false;});};
        require(cancel().code==6 && prompts==0);
        held.transfer_wait_expired=true;
        require(cancel().transfer_wait_expired && prompts==1 && attempts==2);
        held.game_observed=true;
        require(cancel().code==6 && prompts==1);
        const auto xml=saveborne::notice_xml(saveborne::NativeNotice::launch_cancelled);
        require(xml.find(L"Launch cancelled")!=std::wstring::npos && xml.find(L"<progress")==std::wstring::npos);
    }
    for(const auto* status:{L"Synchronization verified",L"Synchronized with cloud",L"Cloud backup verified",L"Queued upload verified"}){
        const auto pending=saveborne::visible_sync_status(status,0,true);
        require(pending.severity==1 && pending.text.find(L"still queued")!=std::wstring::npos);
        const auto done=saveborne::visible_sync_status(status,0,false);
        require(done.severity==0 && done.text==status);
    }
    require(saveborne::visible_sync_status(L"Checking saves",0,true).text==L"Checking saves");
    require(saveborne::visible_sync_status(L"Reconnect Google Drive",2,true).severity==2);
    for(unsigned auth:{40u,42u}){
        std::uint32_t first=0;
        require(!saveborne::stop_upload_retries(55,first) && first==55);
        require(!saveborne::stop_upload_retries(43,first) && first==55);
        require(saveborne::stop_upload_retries(auth,first) && first==auth);
        require(std::wstring_view(saveborne::smart_sync_error_state(first))==L"sign_in");
    }
    for(unsigned code=1;code<=255;++code){
        std::uint32_t first=0;
        require(saveborne::stop_upload_retries(code,first)==(code==40 || code==42 || code==44 || code==48 || code==109 || code==110 || code==140));
        require(first==code);
        const std::wstring_view state=saveborne::smart_sync_error_state(code);
        require((state==L"sign_in")==(code==40 || code==42));
        require((state==L"review")==(code==55 || code==88 || code==130));
        require((state==L"cancelled")==(code==48));
    }
    require(saveborne::smart_sync_reconnect_available(L"vault",L"vault",true));
    require(!saveborne::smart_sync_reconnect_available(L"vault",L"other",true));
    require(!saveborne::smart_sync_reconnect_available(L"vault",L"vault",false));
    require(!saveborne::smart_sync_reconnect_available(L"",L"",true));
    std::cout<<"SmartSync account errors stop the batch and reconnect only the matching vault.\n";
    for(std::uint32_t stage=0;stage<=12;++stage){const bool after_exit=stage==3 || stage==4 || stage==5 || stage==7 || stage==10;require(saveborne::first_save_discovery_due(false,stage,12,11)==after_exit);require(!saveborne::first_save_discovery_due(true,stage,12,11));require(!saveborne::first_save_discovery_due(false,stage,12,12));require(!saveborne::first_save_discovery_due(false,stage,11,12));}
    for(auto action:{L"versions",L"download_revision"}){
        require(saveborne::steam_recovery_read(action,false,L"game-vault",L"game-vault"));
        require(!saveborne::steam_recovery_read(action,true,L"game-vault",L"game-vault"));
        require(!saveborne::steam_recovery_read(action,false,L"",L""));
        require(!saveborne::steam_recovery_read(action,false,L"game-vault",L"different"));
    }
    for(auto action:{L"sync_game",L"resolve_cloud",L"resolve_local",L"upload_game",L"retry_upload",L"download_game"})
        require(!saveborne::steam_recovery_read(action,false,L"game-vault",L"game-vault"));
    for(auto action:{L"versions",L"download_revision",L"resolve_local",L"resolve_cloud"}){
        require(saveborne::steam_conflict_action(action,true,L"game",L"game",11,11,true));
        require(!saveborne::steam_conflict_action(action,true,L"game",L"default",11,11,true));
        require(!saveborne::steam_conflict_action(action,true,L"game",L"game",11,12,true));
        require(!saveborne::steam_conflict_action(action,false,L"game",L"game",11,11,true));
        require(!saveborne::steam_conflict_action(action,true,L"",L"",11,11,true));
    }
    for(auto action:{L"resolve_local",L"resolve_cloud"})
        require(!saveborne::steam_conflict_action(action,true,L"game",L"game",11,11,false));
    for(auto action:{L"sync_game",L"upload_game",L"retry_upload",L"history"})
        require(!saveborne::steam_conflict_action(action,true,L"game",L"game",11,11,true));
    std::cout<<"Steam conflict review restricted to original vault and confirmed choices.\n";
    require(saveborne::obsolete_first_save_notice(true,6,128));
    require(saveborne::obsolete_first_save_notice(true,8,0));
    require(!saveborne::obsolete_first_save_notice(false,6,128));
    require(!saveborne::obsolete_first_save_notice(true,6,88));
    std::cout<<"Steam first-save vault reads and stale notices passed.\n";
    saveborne::BackgroundHistoryRetries retry;
    DWORD wait=0;
    const std::set<std::wstring> games{L"a",L"b",L"c"};
    require(retry.unavailable(L"a",1000)==0);
    require(retry.ready(games,wait,1001)==std::vector<std::wstring>{L"b",L"c"});
    require(wait==29999 && retry.delayed_code()==44);
    // Two failures throttle the next pass, even if Drive is reachable by Windows.
    require(retry.unavailable(L"b",2000)==30000);
    require(retry.ready(games,wait,32000)==std::vector<std::wstring>{L"c",L"a",L"b"});
    retry.completed(L"c");
    require(retry.unavailable(L"a",33000)==0);
    require(retry.ready({L"a",L"b"},wait,33000)==std::vector<std::wstring>{L"b"});
    require(wait==60000);
    retry.completed(L"b");
    require(retry.ready({L"a"},wait,93000)==std::vector<std::wstring>{L"a"});
    retry.unavailable(L"a",93000);
    require(retry.ready({L"a"},wait,93000).empty() && wait==120000);
    for(const ULONGLONG now:{213000ull,453000ull,693000ull}){
        retry.unavailable(L"a",now);
        require(retry.ready({L"a"},wait,now).empty() && wait==240000);
    }
    require(retry.next(L"b",693000)==30000ul);
    retry.hold(L"c",55);
    require(retry.delayed_code()==109);
    retry.network_changed();
    require(retry.ready(games,wait,694000)==std::vector<std::wstring>{L"a"});
    require(wait==29000 && retry.review_code()==55);
    retry.completed(L"a");
    require(retry.delayed_code()==109);
    require(retry.ready({},wait,695000).empty() && wait==INFINITE && !retry.delayed_code());
    retry.requested();
    // Slow requests can finish after the preceding game's deadline. Even
    // then a full queue must get one attempt each before a second attempt.
    std::set<std::wstring> full;
    for(unsigned i=0;i<128;++i)full.insert(L"game-"+std::to_wstring(i));
    std::set<std::wstring> tried;
    for(unsigned i=0;i<128;++i){
        const auto now=1000ull+60000ull*i;
        const auto eligible=retry.ready(full,wait,now);
        require(!eligible.empty() && tried.insert(eligible.front()).second);
        require(retry.unavailable(eligible.front(),now)==(i%2?30000ul:0ul));
    }
    require(tried==full);
    retry.requested();
    require(retry.next(L"mixed",1000)==30000ul);
    require(!retry.unavailable(L"mixed",32000));
    retry.network_changed();
    require(retry.next(L"mixed",33000)==60000ul);
    require(retry.delayed_code()==109);
    retry.requested();
    std::cout<<"Per-game Drive outage backoff, fair retry order and network wake passed.\n";
    require(saveborne::upload_queue_summary(0,0)==L"No uploads queued");
    require(saveborne::upload_queue_summary(0,1)==L"1 game waiting for Google sign-in");
    require(saveborne::upload_queue_summary(1,2)==L"1 game queued · 2 games waiting for Google sign-in");
    require(saveborne::upload_queue_summary(2,0)==L"2 games queued");
    require(retry.review_code(true)==42 && retry.review_code()==0);
    retry.hold(L"expired",42);retry.hold(L"missing",40);
    retry.hold(L"conflict",55);retry.hold(L"permission",43);retry.hold(L"budget",110);
    require(retry.next(L"history",1000)==30000ul);
    require(retry.review_code()==42);
    retry.reconnected();
    require(retry.ready({L"expired",L"missing",L"conflict",L"permission",L"budget",L"history"},wait,2000)
        ==std::vector<std::wstring>{L"expired",L"missing"});
    require(wait==29000 && retry.review_code()==110);
    retry.requested();
    require(retry.next(L"a",1000)==30000ul);
    require(retry.next(L"b",2000)==30000ul);
    retry.hold(L"c",110);
    require(retry.ready({L"a",L"b",L"c",L"d"},wait,11000)==std::vector<std::wstring>{L"d"});
    require(wait==20000 && retry.review_code()==110);
    require(retry.ready({L"a",L"b",L"c"},wait,30999).empty() && wait==1);
    require(retry.ready({L"a",L"b",L"c"},wait,31000)==std::vector<std::wstring>{L"a"} && wait==1000);
    require(retry.next(L"a",31000)==60000ul);
    require(retry.ready({L"a",L"b"},wait,32000)==std::vector<std::wstring>{L"b"} && wait==59000);
    require(retry.review_code()==0);
    require(retry.ready({},wait,32001).empty() && wait==INFINITE);
    require(retry.ready({L"a"},wait,32002).size()==1);
    retry.hold(L"a",109);
    require(retry.ready({L"a"},wait,33000).empty() && wait==INFINITE);
    retry.requested();
    require(retry.ready({L"a"},wait,33001).size()==1);
    require(retry.next(L"fixture:first")==30000ul);require(retry.next(L"fixture:second")==30000ul);
    require(retry.next(L"fixture:first")==60000ul);require(retry.next(L"fixture:first")==120000ul);require(!retry.next(L"fixture:first"));
    require(retry.next(L"fixture:second")==60000ul);retry.completed(L"fixture:first");require(retry.next(L"fixture:first")==30000ul);
    retry.requested();require(retry.next(L"fixture:second")==30000ul);require(!retry.next(L""));require(!retry.next(std::wstring(1025,L'x')));
    retry.requested();for(unsigned i=0;i<128;++i)require(retry.next(L"fixture:"+std::to_wstring(i))==30000ul);require(!retry.next(L"fixture:overflow"));retry.completed(L"fixture:0");require(retry.next(L"fixture:overflow")==30000ul);
    saveborne::LauncherJobResult result;result.code=109;require(!saveborne::postgame_retry_pending(result));result.game_observed=true;require(!saveborne::postgame_retry_pending(result));result.capture_status=L"unconfirmed reply";
    require(!saveborne::postgame_retry_pending(result));
    result.capture_confirmed=true;
    const auto returned=std::move(result);
    require(saveborne::postgame_retry_pending(returned) && saveborne::postgame_retry_pending(result));
    result.game_exit_code=1;require(!saveborne::postgame_retry_pending(result));result.game_exit_code=0;result.local_only=true;require(!saveborne::postgame_retry_pending(result));result.local_only=false;result.code=100;require(!saveborne::postgame_retry_pending(result));
    result.code=44;require(saveborne::postgame_retry_pending(result));
    result.game_observed=false;require(!saveborne::postgame_retry_pending(result));
    result.game_observed=true;result.awaiting_first_save=true;require(!saveborne::postgame_retry_pending(result));
    result.awaiting_first_save=false;result.code=110;require(!saveborne::postgame_retry_pending(result));
    require(saveborne::launch_dashboard_status(6,110,true).text.find(L"budget")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,44,true).text.find(L"queued")==std::wstring::npos);
    require(saveborne::launch_dashboard_status(7,44,true).text.find(L"backup queued")!=std::wstring::npos);
    require(saveborne::launch_dashboard_status(6,138,true).severity==2);
    const auto queued=saveborne::launch_dashboard_status(7,109,true),preplay=saveborne::launch_dashboard_status(6,109,true);require(queued.severity==1 && queued.text.find(L"backup queued")!=std::wstring::npos);require(preplay.text.find(L"backup queued")==std::wstring::npos);
    const auto queued_notice=saveborne::notice_xml(saveborne::NativeNotice::queued,109,L"Fixture & game"),review=saveborne::notice_xml(saveborne::NativeNotice::review,109,L"Fixture & game");require(queued_notice.find(L"Fixture &amp; game")!=std::wstring::npos && queued_notice.find(L"backup queued")!=std::wstring::npos);require(review.find(L"backup queued")==std::wstring::npos);
    std::cout<<"Bounded per-game retries, foreground/pre-play separation and truthful queued notification content passed. No agent, timer, network, profile, banner or window was opened.\n";return 0;
}catch(...){return 1;}}
