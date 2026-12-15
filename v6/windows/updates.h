#pragma once
#include <atomic>
#include <filesystem>
#include <string>
#include <vector>
#include "profile_jobs.h"
extern "C" std::uint32_t saveborne_update(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,void(*)(void*,std::uint64_t,std::uint64_t),void*,wchar_t*,std::size_t);
namespace saveborne {
struct UpdateProgress {std::atomic_uint64_t bytes{},total{};};
struct UpdateSecret {std::string value;void set(std::string text){if(!value.empty())SecureZeroMemory(value.data(),value.size());value=std::move(text);}~UpdateSecret(){if(!value.empty())SecureZeroMemory(value.data(),value.size());}};
inline ProfileJobResult update_request(const std::filesystem::path& directory,const std::string& request,const void* cancel,UpdateProgress* progress=nullptr)noexcept{
    try{const auto parent=directory.wstring();std::vector<wchar_t> text(65536);
        const auto report=[](void* context,std::uint64_t bytes,std::uint64_t total)noexcept{if(const auto value=static_cast<UpdateProgress*>(context)){value->total.store(total);value->bytes.store(bytes);}};
        const auto code=saveborne_update(parent.data(),parent.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),cancel,report,progress,text.data(),text.size());return {code,code?std::wstring{}:std::wstring(text.data())};
    }catch(...){return {7,{}};}
}
}
