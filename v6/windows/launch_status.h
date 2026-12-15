#pragma once
#include <cstdint>
#include <string>
#include <string_view>
#include <Windows.h>
namespace saveborne {
struct ActivityLine {
    std::wstring_view time,level,message;
    unsigned severity{};
};
inline ActivityLine activity_line(std::wstring_view line){
    ActivityLine row{line.substr(0,12),L"Info",line.size()>=14?line.substr(14):line};
    const auto end=row.message.find(L']');
    if(end!=std::wstring_view::npos && (row.message.starts_with(L"[WARNING") ||
            row.message.starts_with(L"[ERROR") || row.message.starts_with(L"[INFO]"))){
        row.level=row.message.substr(1,end-1);
        row.severity=row.level.starts_with(L"ERROR")?2u:row.level.starts_with(L"WARNING")?1u:0u;
        row.message.remove_prefix(end+1);
        if(row.message.starts_with(L" "))row.message.remove_prefix(1);
    }else if(row.message.starts_with(L"SmartSync finished")){
        row.level=L"Summary";
        row.severity=row.message.find(L" · 0 failed")==std::wstring_view::npos ||
            row.message.find(L" · 0 need review")==std::wstring_view::npos ? 1u : 0u;
    }else if(row.message.find(L" failed")!=std::wstring_view::npos || row.message.find(L"could not")!=std::wstring_view::npos || row.message.find(L" unavailable")!=std::wstring_view::npos){
        row.level=L"Warning"; row.severity=1;
    }
    return row;
}
inline bool activity_matches(std::wstring_view line,int filter,std::wstring_view query){
    const auto severity=activity_line(line).severity;
    if((filter==1 && !severity) || (filter==2 && severity!=2) || (filter==3 && severity!=1) || (filter==4 && severity))return false;
    return query.empty() || FindNLSStringEx(LOCALE_NAME_USER_DEFAULT,FIND_FROMSTART|NORM_IGNORECASE,
        line.data(),static_cast<int>(line.size()),query.data(),static_cast<int>(query.size()),nullptr,nullptr,nullptr,0)>=0;
}
inline std::uint32_t classified_launch_error(DWORD error){switch(error){case ERROR_SHARING_VIOLATION:return 120;case ERROR_ELEVATION_REQUIRED:return 121;case ERROR_FILE_NOT_FOUND:case ERROR_PATH_NOT_FOUND:case ERROR_DIRECTORY:case ERROR_INVALID_NAME:return 122;case ERROR_BAD_EXE_FORMAT:case ERROR_EXE_MACHINE_TYPE_MISMATCH:return 123;case ERROR_ACCESS_DENIED:return 124;case ERROR_INVALID_IMAGE_HASH:case ERROR_ACCESS_DISABLED_BY_POLICY:return 125;default:return 81;}}
inline unsigned launch_severity(std::uint32_t code){switch(code){case 0:return 0;case 5:case 6:case 11:case 44:case 48:case 55:case 85:case 86:case 88:case 109:case 110:case 140:case 141:case 111:case 112:case 117:case 118:case 119:case 126:case 127:case 128:case 129:case 130:case 137:return 1;default:return 2;}}
inline unsigned launch_display_severity(std::uint32_t stage,std::uint32_t code){return code?launch_severity(code):(stage==2 || stage==7 || stage==9 || stage==10?1u:0u);}
inline bool offers_drive_sign_in(std::uint32_t code){return code==40 || code==42 || code==43;}
// Missing account or invalid credentials affect the entire vault. A 403
// can be file-specific, and a full account can still receive newer saves.
inline const wchar_t* smart_sync_error_state(std::uint32_t code) noexcept {
    switch(code){
    case 40: case 42:return L"sign_in";
    case 55: case 88: case 130:return L"review";
    case 48:return L"cancelled";
    default:return L"failed";
    }
}
// A login failure applies to every capture in this binding. Return it even
// when a different capture already needs review, so reconnect remains available.
inline bool stop_upload_retries(std::uint32_t code,std::uint32_t& first_error) noexcept {
    if(code==40 || code==42){first_error=code;return true;}
    if(!first_error)first_error=code;
    return code==44 || code==48 || code==109 || code==110 || code==140;
}
inline bool smart_sync_reconnect_available(std::wstring_view failed,std::wstring_view selected,bool matches_key) noexcept {
    return matches_key && !failed.empty() && failed==selected;
}
inline std::wstring launch_status_text(std::uint32_t stage,std::uint32_t code){
    if(code==11)return L"Game or emulator was running · close it and retry synchronization";
    if(code==137)return L"Missing game arguments · open Launch setup and select the game";
    if(code==130)return L"Save or setup changed. Close the game and choose Synchronize now.";
    if(code==129)return L"Google Drive setup missing. Install a build with Google sign-in.";
    if(code==128)return L"Cloud progress found. Open the game menu and choose Recover cloud save.";
    if(code==126)return L"Could not download the cloud save. Reconnect and launch again to get your progress.";
    if(code==127)return L"Could not check Google Drive. Reconnect and launch again.";
    if(code==141)return L"Game exited with an error. Local backup kept for review. Nothing was uploaded. Open Backup history to inspect it.";
    if(code==119)return L"Game exited with an error before a save was found. No backup was created.";
    if(code==118)return L"Game file moved or missing · open Launch setup and retry synchronization";
    if(code==117)return L"Game file moved or missing · review Launch setup";
    if(code==139)return L"Restore interrupted. Open Cloud and choose Finish interrupted recovery before playing.";
    if(code==138)return L"Session backup or upload unconfirmed. Check Backup history and Activity.";
    if(code==44)return stage==7?L"Cloud unavailable \u00b7 backup queued":L"Cloud unavailable. Reconnect and retry synchronization.";
    if(code==140)return L"Google storage is full. Free up space in your Google account, then retry.";
    if(code==110)return L"Upload budget reached. Review storage in Cloud.";
    if(code==109)return stage==7?L"Cloud history is changing · backup queued":L"Cloud history is still changing · retry synchronization";
    switch(code){case 120:return L"Windows could not open the selected program because it is locked (32)";case 121:return L"The selected program requires administrator permission (740)";case 122:return L"The selected program or Start in folder is missing or invalid";case 123:return L"The selected program is not a compatible Windows application";case 124:return L"Windows denied access to the selected program or folder (5)";case 125:return L"Windows security policy blocked the selected program";default:break;}
    if(code){switch(code){case 5:return L"Settings changed during synchronization; review and retry";case 6:return L"Another game session or transfer is active";case 41:return L"Google Drive setup missing. Install a build with Google sign-in.";case 40:case 42:case 43:return L"Open Cloud and choose Reconnect Google Drive";case 48:return L"Synchronization stopped; backup retained";case 55:case 88:return L"Local and cloud progress need conflict review";case 81:return L"Game could not start; check program, arguments and folder";case 82:return L"Game session state could not be saved or confirmed; backup held";case 83:return L"Game process exit could not be verified; backup held";case 85:return L"Save locations or closed writers could not be verified";case 86:case 87:return L"Backup retained; session attachment needs review";case 111:return L"Incoming save needs recovery review; game was not started";case 112:return L"Selected cloud version unavailable; refresh its versions";default:return L"Synchronization failed (code "+std::to_wstring(code)+L"); review Activity";}}
    switch(stage){case 9:return L"Playing with local saves · cloud sync skipped";case 10:return L"Local backup saved · cloud sync skipped";case 8:return L"No save detected yet";case 1:return L"Checking saves before play…";case 2:return L"Playing · sync after exit";case 3:return L"Capturing a stable backup…";case 4:return L"Synchronizing encrypted backup…";case 5:return L"Synchronization verified";case 7:return L"Local backup retained; cloud sync unconfirmed";default:return L"Session needs review";}
}
inline bool offers_local_play(std::uint32_t code,bool already_local,bool game_observed){
    if(already_local || game_observed)return false;
    return code==5 || (code>=40 && code<=44) || code==55 || code==88 || code==109 || code==110 || code==140
        || code==111 || code==126 || code==127 || code==128 || code==129;
}
inline bool offers_cloud_review(std::uint32_t code){return code==128 || code==55 || code==88;}
inline bool offers_launch_setup(std::uint32_t code){
    return code==117 || code==118 || code==122 || code==123 || code==137;
}
inline bool matches_game_review(std::string_view requested,std::string_view binding,std::uint32_t stage,
    std::uint32_t code,bool acknowledged,unsigned targets){
    if(requested.empty() || requested!=binding || stage!=6 || acknowledged || !targets)return false;
    // Sign-in applies to the whole vault, including games with save + NAND.
    return offers_drive_sign_in(code) || (targets==1 && (offers_cloud_review(code) || offers_launch_setup(code)));
}
// A Steam review request can open a read-only picker only for the same
// unresolved launch. A different vault or a new local save requires a fresh choice.
struct SteamReview {
    std::string binding;
    std::wstring route;
    double sequence;
    unsigned code;
    bool matches(std::string_view current_binding,std::wstring_view current_route,double current_sequence,
                 unsigned stage,unsigned current_code,bool acknowledged,unsigned targets,bool has_save) const {
        return !route.empty() && route==current_route && sequence>0 && sequence==current_sequence &&
            code==current_code && offers_cloud_review(code) && has_save==(code!=128) &&
            matches_game_review(binding,current_binding,stage,code,acknowledged,targets);
    }
};
inline std::wstring local_play_prompt(std::uint32_t code){
    if(code==128)return L"Cloud progress exists for this game, but no local save was found. To continue your progress, choose No and open Recover cloud save in the Saveborne game menu.\n\nStart with local saves only? Choose Yes if the game needs to create a save folder first. This session will not upload or download saves.";
    const auto reason=(code==129 || code==41)?L"This build is missing Google sign-in. Saveborne cannot check for progress from other devices.":
        code==140?L"Google storage is full. Free up space in your Google account before syncing this device again.":
        code==110?L"Your upload budget is full. Review storage under Cloud before syncing this device again.":
        code==109?L"Cloud history is still changing. This device may have older progress.":
        code==111?L"Saveborne could not safely apply the incoming save. Check Backup history before switching devices.":
        code==5?L"Settings changed during the cloud check. Retry synchronization before switching devices.":
        offers_drive_sign_in(code)?L"Open Cloud and choose Reconnect Google Drive. Local progress may be older.":
        code==44?L"Google Drive is unavailable. This device may have older progress.":
        code==126?L"Your cloud save could not be downloaded. This device may have older progress.":
        code==127?L"Saveborne could not reach Google Drive to check your progress.":
        code==88 || code==55?L"Your local and cloud saves need review.":
        L"The cloud check could not finish.";
    return std::wstring(reason)+L"\n\nPlay with local saves only? Saveborne will back up your progress on this device after play and skip cloud transfers for this session.\n\nChoose No to cancel this launch.";
}
struct LaunchDashboardStatus{std::wstring text;unsigned severity;};
inline LaunchDashboardStatus visible_sync_status(const std::wstring& status,unsigned severity,bool queued){
    if(queued && !severity && (status==L"Synchronization verified" || status==L"Synchronized with cloud" ||
        status==L"Cloud backup verified" || status==L"Queued upload verified"))
        return {L"Save verified · Upload still queued",1};
    return {status,severity};
}
inline LaunchDashboardStatus launch_dashboard_status(std::uint32_t stage,std::uint32_t code,bool host_idle,bool acknowledged=false){
    if(acknowledged)return {L"Previous session warning reviewed",0};
    if(host_idle && (code==138 || code==139))return {launch_status_text(stage,code),2};
    if(host_idle && (code==44 || code==110 || code==140 || code==109 || code==118 || code==119 || code==126 || code==127 || code==128 || code==129 || code==130 || code==88 || code==55))return {launch_status_text(stage,code),1};
    if(host_idle && code==6)return {L"Ready to retry · previous attempt was busy",0};
    if(host_idle && code==11)return {L"Previous sync found a running game · retry synchronization",1};
    if(host_idle && code==117)return {L"Previous launch could not locate its game file · review Launch setup",1};
    if(stage==6 && offers_launch_setup(code)){
        const auto text=launch_status_text(stage,code);
        return {host_idle?L"Last launch · "+text:text,launch_severity(code)};
    }
    if(host_idle && stage==6 && (code==5 || (code>=40 && code<=43) || code==111))
        return {launch_status_text(stage,code),launch_severity(code)};
    if(host_idle && stage==6 && code)return {L"Previous session needs review",1};
    if(host_idle && !code && ((stage>=1 && stage<=4) || stage==9))return {L"Previous session interrupted · review Activity",1};
    return {launch_status_text(stage,code),launch_display_severity(stage,code)};
}
}
