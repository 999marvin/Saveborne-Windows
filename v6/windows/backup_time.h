#pragma once
#include <windows.h>
#include <chrono>
#include <optional>
#include <string>
#include <string_view>

namespace saveborne {
// Presentation only. Never use a localized caption as a backup identity or sync clock.
inline std::wstring backup_time_caption(std::wstring_view recorded,
    const DYNAMIC_TIME_ZONE_INFORMATION* zone=nullptr, const wchar_t* locale=LOCALE_NAME_USER_DEFAULT) {
    if(recorded.empty())return L"Time unavailable";
    const auto unknown=[&]{return std::wstring(recorded)+L" (recorded time; format unknown)";};
    if(recorded.size()!=20 || recorded[4]!=L'-' || recorded[7]!=L'-' || recorded[10]!=L'T'
        || recorded[13]!=L':' || recorded[16]!=L':' || recorded[19]!=L'Z')return unknown();
    const auto number=[&](size_t start,size_t length){
        unsigned value=0;
        for(size_t i=start;i<start+length;++i){if(recorded[i]<L'0' || recorded[i]>L'9')return 10000u;value=value*10+static_cast<unsigned>(recorded[i]-L'0');}
        return value;
    };
    const auto year=number(0,4),month=number(5,2),day=number(8,2);
    const auto hour=number(11,2),minute=number(14,2),second=number(17,2);
    if(year<1601 || year>9999 || month<1 || month>12 || day<1 || day>31 || hour>23 || minute>59 || second>59
        || !std::chrono::year_month_day{std::chrono::year{static_cast<int>(year)},std::chrono::month{month},std::chrono::day{day}}.ok())return unknown();
    SYSTEMTIME utc{};utc.wYear=static_cast<WORD>(year);utc.wMonth=static_cast<WORD>(month);utc.wDay=static_cast<WORD>(day);
    utc.wHour=static_cast<WORD>(hour);utc.wMinute=static_cast<WORD>(minute);utc.wSecond=static_cast<WORD>(second);
    SYSTEMTIME local{};FILETIME utc_file{},local_file{};
    const auto fallback=[&]{return std::wstring(recorded)+L" (UTC)";};
    if(!SystemTimeToTzSpecificLocalTimeEx(zone,&utc,&local) || !SystemTimeToFileTime(&utc,&utc_file)
        || !SystemTimeToFileTime(&local,&local_file))return fallback();
    const auto ticks=[](const FILETIME& time){return (static_cast<long long>(time.dwHighDateTime)<<32)|time.dwLowDateTime;};
    const auto offset=(ticks(local_file)-ticks(utc_file))/600000000;
    const auto magnitude=offset<0?-offset:offset;
    const auto two=[](long long value){return (value<10?L"0":L"")+std::to_wstring(value);};
    const auto date_size=GetDateFormatEx(locale,DATE_SHORTDATE,&local,nullptr,nullptr,0,nullptr);
    const auto time_size=GetTimeFormatEx(locale,0,&local,nullptr,nullptr,0);
    if(date_size<=1 || time_size<=1)return fallback();
    std::wstring date(static_cast<size_t>(date_size),L'\0'),time(static_cast<size_t>(time_size),L'\0');
    if(!GetDateFormatEx(locale,DATE_SHORTDATE,&local,nullptr,date.data(),date_size,nullptr)
        || !GetTimeFormatEx(locale,0,&local,nullptr,time.data(),time_size))return fallback();
    date.pop_back();time.pop_back();
    return date+L", "+time+L" (UTC"+(offset<0?L"-":L"+")+two(magnitude/60)+L":"+two(magnitude%60)+L")";
}
inline std::wstring save_modified_caption(double seconds,const DYNAMIC_TIME_ZONE_INFORMATION* zone=nullptr,const wchar_t* locale=LOCALE_NAME_USER_DEFAULT){
    if(!(seconds>0 && seconds<=253402300799.0))return {};
    ULARGE_INTEGER value{};value.QuadPart=(static_cast<ULONGLONG>(seconds)+11644473600ULL)*10000000ULL;
    FILETIME file{value.LowPart,value.HighPart};SYSTEMTIME stamp{};
    if(!FileTimeToSystemTime(&file,&stamp))return {};
    wchar_t utc[24]{};
    swprintf_s(utc,L"%04d-%02d-%02dT%02d:%02d:%02dZ",stamp.wYear,stamp.wMonth,stamp.wDay,stamp.wHour,stamp.wMinute,stamp.wSecond);
    return backup_time_caption(utc,zone,locale);
}
// A recorded backup time says nothing about uncommitted local progress.
inline std::wstring cloud_backup_caption(bool conflicting,std::wstring_view recorded,std::optional<bool> local){
    if(conflicting)return L"Competing cloud versions\nReview before switching devices";
    const auto source=!local?L"Cloud backup":*local?L"Cloud backup from this device":L"Cloud backup from another device";
    return std::wstring(source)+L" (cached)\n"+backup_time_caption(recorded);
}
}
