#include <winsock2.h>
#include "profile_jobs.h"
#include "profile_key.h"
#include "profile_store.h"
#include <iphlpapi.h>
#include <ws2tcpip.h>
#include <algorithm>
#include <vector>

extern "C" std::uint32_t saveborne_profile_device_share(const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,saveborne::DeviceCodeReady,void*,wchar_t*,std::size_t);
extern "C" std::uint32_t saveborne_device_receive(const std::uint8_t*,std::size_t,const void*,void**);
extern "C" std::uint32_t saveborne_device_commit(void*,const wchar_t*,std::size_t,const std::uint8_t*,std::size_t,const void*,wchar_t*,std::size_t);
extern "C" void saveborne_device_pending_destroy(void*);

namespace saveborne {
std::vector<std::wstring> device_enrollment_addresses() noexcept {
    try {
        ULONG size=16384;std::vector<unsigned char> bytes(size);ULONG code=0;
        for(unsigned attempt=0;attempt<3;++attempt){
            code=GetAdaptersAddresses(AF_INET,GAA_FLAG_SKIP_ANYCAST|GAA_FLAG_SKIP_MULTICAST|GAA_FLAG_SKIP_DNS_SERVER|GAA_FLAG_INCLUDE_GATEWAYS,nullptr,reinterpret_cast<IP_ADAPTER_ADDRESSES*>(bytes.data()),&size);
            if(code!=ERROR_BUFFER_OVERFLOW)break;if(size>1048576)return {};bytes.resize(size);
        }
        if(code!=NO_ERROR)return {};
        std::vector<std::wstring> result,fallback;
        for(auto adapter=reinterpret_cast<IP_ADAPTER_ADDRESSES*>(bytes.data());adapter;adapter=adapter->Next){
            if(adapter->OperStatus!=IfOperStatusUp || adapter->IfType==IF_TYPE_SOFTWARE_LOOPBACK)continue;
            for(auto address=adapter->FirstUnicastAddress;address;address=address->Next){
                if(address->Address.iSockaddrLength<static_cast<int>(sizeof(sockaddr_in)) || address->Address.lpSockaddr->sa_family!=AF_INET)continue;
                const auto native=reinterpret_cast<const sockaddr_in*>(address->Address.lpSockaddr);const auto value=ntohl(native->sin_addr.s_addr);
                if(!((value>>24)==10 || (value>>20)==0xac1 || (value>>16)==0xc0a8 || (value>>16)==0xa9fe))continue;
                wchar_t text[INET_ADDRSTRLEN]{};if(InetNtopW(AF_INET,&native->sin_addr,text,static_cast<DWORD>(std::size(text)))){auto& list=adapter->FirstGatewayAddress?result:fallback;if(std::find(list.begin(),list.end(),text)==list.end())list.emplace_back(text);}
            }
        }
        for(const auto& item:fallback)if(std::find(result.begin(),result.end(),item)==result.end())result.push_back(item);if(result.size()>8)result.resize(8);return result;
    }catch(...){return {};}
}
ProfileJobResult share_profile_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel,DeviceCodeReady ready,void* context) noexcept {
    try {
        PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};
        ProfileKey key;if(load_profile_key(profile,key)!=KeyStatus::ok)return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto code=saveborne_profile_device_share(parent.data(),parent.size(),key.data(),key.size(),reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),cancel,ready,context,text.data(),text.size());
        return {code,code==0?std::wstring(text.data()):std::wstring{}};
    }catch(...){return {7,{}};}
}
static ProfileJobResult receive_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel,bool existing_only) noexcept {
    try {
        // Authenticate before creating even a destination directory/storage key.
        void* raw=nullptr;const auto code=saveborne_device_receive(reinterpret_cast<const std::uint8_t*>(request.data()),request.size(),cancel,&raw);
        std::unique_ptr<void,decltype(&saveborne_device_pending_destroy)> pending(raw,saveborne_device_pending_destroy);
        if(code)return {code,{}};
        if(!existing_only && ensure_private_profile_directory(profile)!=KeyStatus::ok)return {22,{}};
        PinnedLocalDirectory guard;if(!guard.open(profile))return {22,{}};
        ProfileKey key;auto status=load_profile_key(profile,key);
        if(!existing_only && status==KeyStatus::missing)status=create_profile_key(profile,key);
        if(status!=KeyStatus::ok)return {21,{}};
        const auto parent=profile.wstring();std::vector<wchar_t> text(4096);
        const auto committed=saveborne_device_commit(pending.release(),parent.data(),parent.size(),key.data(),key.size(),cancel,text.data(),text.size());
        return {committed,committed==0?std::wstring(text.data()):std::wstring{}};
    }catch(...){return {7,{}};}
}
ProfileJobResult create_profile_from_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept {return receive_device_code(profile,request,cancel,false);}
ProfileJobResult copy_artwork_from_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept {return receive_device_code(profile,request,cancel,true);}
ProfileJobResult verify_profile_device_code(const std::filesystem::path& profile,const std::string& request,const void* cancel) noexcept {return receive_device_code(profile,request,cancel,true);}
}
