#pragma once
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>

namespace saveborne {
// Highlight only. The user must still request the download and confirm recovery.
// History puts current versions first, but ordering alone cannot select a save.
inline bool highlight_first_cloud_save(const winrt::Windows::Data::Json::JsonObject& review,
    bool has_save, bool channel_fallback) {
    if(has_save || channel_fallback || review.GetNamedNumber(L"offset")!=0)return false;
    const auto heads=review.GetNamedObject(L"expected_heads",nullptr);
    if(!heads || !heads.HasKey(review.GetNamedString(L"target_id")))return false;
    const auto rows=review.GetNamedArray(L"versions");
    if(!rows.Size() || !rows.GetObjectAt(0).GetNamedBoolean(L"current_branch"))return false;
    const auto revision=rows.GetObjectAt(0).GetNamedString(L"revision_id");
    if(revision.empty())return false;
    for(const auto& item:heads){
        const auto ids=item.Value().GetArray();
        if(ids.Size()!=1 || ids.GetStringAt(0)!=revision)return false;
    }
    for(unsigned i=1;i<rows.Size();++i)
        if(rows.GetObjectAt(i).GetNamedBoolean(L"current_branch"))return false;
    return true;
}
}
