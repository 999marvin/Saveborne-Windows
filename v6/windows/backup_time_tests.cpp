#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "backup_time.h"
#include <iostream>
#include <stdexcept>

DYNAMIC_TIME_ZONE_INFORMATION read_zone(std::wstring_view key) {
    DYNAMIC_TIME_ZONE_INFORMATION zone{};
    for(DWORD index=0;;++index){
        const auto result=EnumDynamicTimeZoneInformation(index,&zone);
        if(result!=ERROR_SUCCESS)throw std::runtime_error("Windows timezone rules unavailable");
        if(key==zone.TimeZoneKeyName)return zone;
    }
}

int main() {
    const auto europe=read_zone(L"W. Europe Standard Time");
    unsigned checked=0;
    const auto expect=[&](std::wstring_view utc,const DYNAMIC_TIME_ZONE_INFORMATION& zone,std::wstring_view date,std::wstring_view time,std::wstring_view offset){
        const auto actual=saveborne::backup_time_caption(utc,&zone,L"de-DE");++checked;
        if(actual.find(date)==std::wstring::npos || actual.find(time)==std::wstring::npos || !actual.ends_with(offset)){
            std::wcerr<<L"Incorrect date/time caption for "<<utc<<L": "<<actual<<L"; Windows error "<<GetLastError()<<L'\n';return false;
        }return true;
    };
    if(!expect(L"2026-12-31T23:30:12Z",europe,L"01.01.2027",L"00:30:12",L"(UTC+01:00)")
        || !expect(L"2026-07-01T22:30:00Z",europe,L"02.07.2026",L"00:30:00",L"(UTC+02:00)")
        || !expect(L"2026-03-29T00:59:59Z",europe,L"29.03.2026",L"01:59:59",L"(UTC+01:00)")
        || !expect(L"2026-03-29T01:00:00Z",europe,L"29.03.2026",L"03:00:00",L"(UTC+02:00)")
        || !expect(L"2026-10-25T00:30:00Z",europe,L"25.10.2026",L"02:30:00",L"(UTC+02:00)")
        || !expect(L"2026-10-25T01:30:00Z",europe,L"25.10.2026",L"02:30:00",L"(UTC+01:00)"))return 1;
    if(!expect(L"2028-02-29T12:00:00Z",europe,L"29.02.2028",L"13:00:00",L"(UTC+01:00)"))return 1;
    auto fixed=read_zone(L"Nepal Standard Time");
    if(!expect(L"2026-12-31T20:30:00Z",fixed,L"01.01.2027",L"02:15:00",L"(UTC+05:45)"))return 1;
    fixed=read_zone(L"Newfoundland Standard Time");
    if(!expect(L"2027-01-01T01:00:00Z",fixed,L"31.12.2026",L"21:30:00",L"(UTC-03:30)"))return 1;
    for(const auto invalid:{L"2026-02-29T12:00:00Z",L"2026-13-01T12:00:00Z",L"2026-12-01T24:00:00Z",L"2026-12-01T12:00:60Z",L"2026-12-01T12:00:00+01:00",L"202x-12-01T12:00:00Z",L"2026-12-x1T12:00:00Z",L"not a date"}){
        ++checked;const auto caption=saveborne::backup_time_caption(invalid,&europe,L"de-DE");
        if(!caption.starts_with(invalid) || !caption.ends_with(L"(recorded time; format unknown)"))return 1;
    }
    ++checked;if(saveborne::backup_time_caption(L"")!=L"Time unavailable")return 1;
    ++checked;if(saveborne::backup_time_caption(L"2026-12-07T01:36:52Z",&europe,L"invalid-locale")!=L"2026-12-07T01:36:52Z (UTC)")return 1;
    ++checked;const auto active=saveborne::backup_time_caption(L"2026-12-07T01:36:52Z");
    if(active.starts_with(L"2026-12-07T") || active.find(L"(UTC")==std::wstring::npos || !active.ends_with(L")"))return 1;
    ++checked;if(saveborne::cloud_backup_caption(true,L"2026-12-07T01:36:52Z",true)!=L"Competing cloud versions\nReview before switching devices")return 1;
    ++checked;if(saveborne::cloud_backup_caption(false,L"2026-12-07T01:36:52Z",true)!=L"Cloud backup from this device (cached)\n"+active)return 1;
    ++checked;if(saveborne::cloud_backup_caption(false,L"2026-12-07T01:36:52Z",false)!=L"Cloud backup from another device (cached)\n"+active)return 1;
    ++checked;if(saveborne::cloud_backup_caption(false,L"",std::nullopt)!=L"Cloud backup (cached)\nTime unavailable")return 1;
    ++checked;if(!saveborne::save_modified_caption(0).empty() || !saveborne::save_modified_caption(253402300800.).empty())return 1;
    ++checked;if(saveborne::save_modified_caption(1735689600.,&europe,L"de-DE")!=saveborne::backup_time_caption(L"2025-01-01T00:00:00Z",&europe,L"de-DE"))return 1;
    std::cout<<checked<<" backup time cases passed; no OS settings changed\n";return 0;
}
