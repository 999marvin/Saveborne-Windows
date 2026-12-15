#pragma once
#include "profile_jobs.h"
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Data.Json.h>

namespace saveborne {
// Only join pages from the same immutable profile revision. A concurrent
// commit is a transient busy result, never permission to process a partial list.
template<class Read>
ProfileJobResult collect_upload_queue(Read read)noexcept{
    using namespace winrt::Windows::Data::Json;
    try{
        auto result=read(0u);
        if(result.code)return result;
        const auto model=JsonObject::Parse(result.json);
        const auto revision=model.GetNamedString(L"queue_revision");
        const auto count=model.GetNamedNumber(L"queued_count");
        const auto ids=model.GetNamedArray(L"queued_targets");
        const auto states=model.GetNamedArray(L"queued_status");
        if(count>128 || ids.Size()>count || states.Size()!=ids.Size())return {7,{}};
        if(ids.Size()==count)return result;
        if(!ids.Size())return {7,{}};
        while(ids.Size()<count){
            const auto part=read(ids.Size());
            if(part.code)return {part.code==5?6u:part.code,{}};
            const auto page=JsonObject::Parse(part.json);
            if(page.GetNamedString(L"queue_revision")!=revision || page.GetNamedNumber(L"queued_count")!=count)return {6,{}};
            const auto next=page.GetNamedArray(L"queued_targets");
            const auto statuses=page.GetNamedArray(L"queued_status");
            if(!next.Size() || next.Size()>count-ids.Size() || next.Size()!=statuses.Size())return {7,{}};
            for(const auto& item:next)ids.Append(item);
            for(const auto& status:statuses)states.Append(status);
        }
        return {0,std::wstring(model.Stringify())};
    }catch(...){return {7,{}};}
}
inline ProfileJobResult read_upload_queue(const std::filesystem::path& profile)noexcept{
    return collect_upload_queue([&](unsigned offset){
        return profile_launch_settings(profile,R"({"action":"background_read","offset":)"+std::to_string(offset)+"}");
    });
}
}
