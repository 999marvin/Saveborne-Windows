#pragma once
#include "profile_store.h"
namespace saveborne::detail {
std::uint32_t profile_process_check(void*,const wchar_t*,std::size_t,const wchar_t*,std::size_t,const SaveborneWideName*,std::size_t) noexcept;
}
