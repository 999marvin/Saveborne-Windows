#include "live_transfer.h"
#include <aclapi.h>
#include <sddl.h>
#include <bcrypt.h>
#include <algorithm>
#include <array>
#include <cstring>
#include <string_view>
#include <vector>
namespace saveborne {
namespace {
struct Handle{HANDLE value=nullptr;~Handle(){if(value && value!=INVALID_HANDLE_VALUE)CloseHandle(value);}};
struct View{void* value=nullptr;~View(){if(value)UnmapViewOfFile(value);}};
struct Wire{std::uint32_t version=1,size=sizeof(Wire),pid=0,stage=0;std::uint64_t born=0,nonce=0,complete=0,total=0;std::array<char,32> binding{};};
std::uint64_t file_time(FILETIME time){return (static_cast<std::uint64_t>(time.dwHighDateTime)<<32)|time.dwLowDateTime;}
std::vector<BYTE> user_sid(HANDLE process){HANDLE token=nullptr;if(!OpenProcessToken(process,TOKEN_QUERY,&token))return {};Handle owner{token};DWORD size=0;GetTokenInformation(token,TokenUser,nullptr,0,&size);if(!size || size>32768)return {};std::vector<BYTE> data(size);if(!GetTokenInformation(token,TokenUser,data.data(),size,&size))return {};return data;}
bool owned_object(HANDLE object,const std::vector<BYTE>& user){PSID owner=nullptr;PSECURITY_DESCRIPTOR descriptor=nullptr;const auto code=GetSecurityInfo(object,SE_KERNEL_OBJECT,OWNER_SECURITY_INFORMATION,&owner,nullptr,nullptr,nullptr,&descriptor);const bool ok=code==ERROR_SUCCESS && owner && EqualSid(owner,reinterpret_cast<const TOKEN_USER*>(user.data())->User.Sid);if(descriptor)LocalFree(descriptor);return ok;}
std::wstring object_name(const std::filesystem::path& profile,const std::vector<BYTE>& user){
    auto path=std::filesystem::absolute(profile).lexically_normal().wstring();if(path.empty() || path.size()>32760)return {};CharLowerBuffW(path.data(),static_cast<DWORD>(path.size()));
    std::array<BYTE,32> hash{};if(BCryptHash(BCRYPT_SHA256_ALG_HANDLE,nullptr,0,reinterpret_cast<PUCHAR>(path.data()),static_cast<ULONG>(path.size()*sizeof(wchar_t)),hash.data(),static_cast<ULONG>(hash.size()))<0)return {};
    LPWSTR sid=nullptr;if(!ConvertSidToStringSidW(reinterpret_cast<const TOKEN_USER*>(user.data())->User.Sid,&sid))return {};std::wstring name=L"Local\\Saveborne.Transfer.v1.";name+=sid;LocalFree(sid);name+=L'.';for(auto byte:hash){name+=L"0123456789abcdef"[byte>>4];name+=L"0123456789abcdef"[byte&15];}return name;
}
bool binding_valid(std::string_view value){return value.size()==32 && value.find_first_not_of("0123456789abcdefABCDEF")==std::string_view::npos;}
unsigned percent(std::uint64_t complete,std::uint64_t total){return total?static_cast<unsigned>((std::min)(100.0,100.0*static_cast<double>(complete)/static_cast<double>(total))):101u;}
struct Lock{HANDLE handle;bool held;explicit Lock(HANDLE value,DWORD wait=0):handle(value),held(false){const auto status=WaitForSingleObject(handle,wait);held=status==WAIT_OBJECT_0 || status==WAIT_ABANDONED;}~Lock(){if(held)ReleaseMutex(handle);}};
}
struct LiveTransferWriter::State{
    Handle mutex,mapping;View view;Wire wire;void(*changed)()=nullptr;ULONGLONG updated=0;unsigned last_percent=102;bool active=false;
    bool write(const Wire& next){Lock lock(mutex.value,20);if(!lock.held)return false;const auto old=static_cast<const Wire*>(view.value);if(old->nonce && old->nonce!=wire.nonce)return false;std::memcpy(view.value,&next,sizeof(next));return true;}
    void notify()noexcept{try{if(changed)changed();}catch(...){}}
};
LiveTransferWriter::LiveTransferWriter(const std::filesystem::path& profile,const std::string& binding,void(*changed)())noexcept{
    try{
        if(!binding_valid(binding))return;auto user=user_sid(GetCurrentProcess());if(user.empty())return;const auto name=object_name(profile,user);if(name.empty())return;
        LPWSTR sid=nullptr;if(!ConvertSidToStringSidW(reinterpret_cast<const TOKEN_USER*>(user.data())->User.Sid,&sid))return;const std::wstring sddl=std::wstring(L"O:")+sid+L"D:P(A;;GA;;;"+sid+L")";LocalFree(sid);
        PSECURITY_DESCRIPTOR descriptor=nullptr;if(!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(),SDDL_REVISION_1,&descriptor,nullptr))return;struct Descriptor{PSECURITY_DESCRIPTOR value;~Descriptor(){LocalFree(value);}} cleanup{descriptor};SECURITY_ATTRIBUTES security{sizeof(security),descriptor,FALSE};
        auto state=std::make_unique<State>();state->mutex.value=CreateMutexW(&security,FALSE,(name+L".mutex").c_str());state->mapping.value=CreateFileMappingW(INVALID_HANDLE_VALUE,&security,PAGE_READWRITE,0,sizeof(Wire),(name+L".state").c_str());if(!state->mutex.value || !state->mapping.value || !owned_object(state->mutex.value,user) || !owned_object(state->mapping.value,user))return;
        state->view.value=MapViewOfFile(state->mapping.value,FILE_MAP_READ|FILE_MAP_WRITE,0,0,sizeof(Wire));if(!state->view.value)return;FILETIME born{},exit{},kernel{},cpu{};if(!GetProcessTimes(GetCurrentProcess(),&born,&exit,&kernel,&cpu))return;
        state->wire.pid=GetCurrentProcessId();state->wire.born=file_time(born);if(BCryptGenRandom(nullptr,reinterpret_cast<PUCHAR>(&state->wire.nonce),sizeof(state->wire.nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)<0 || !state->wire.nonce)return;std::copy(binding.begin(),binding.end(),state->wire.binding.begin());state->changed=changed;
        {Lock lock(state->mutex.value,20);if(!lock.held)return;std::memcpy(state->view.value,&state->wire,sizeof(Wire));}state_=std::move(state);
    }catch(...){}
}
void LiveTransferWriter::update(std::uint32_t stage,std::uint64_t complete,std::uint64_t total)noexcept{
    if(!state_ || stage<1 || stage>13)return;const auto now=GetTickCount64();const auto next_percent=percent(complete,total);if(state_->active && state_->wire.stage==stage && (state_->last_percent==next_percent || (now-state_->updated<250 && next_percent<100)))return;
    auto next=state_->wire;next.stage=stage;next.complete=total?(std::min)(complete,total):complete;next.total=total;
    if(!state_->write(next))return;state_->wire=next;state_->active=true;state_->updated=now;state_->last_percent=next_percent;state_->notify();
}
void LiveTransferWriter::clear()noexcept{if(!state_ || !state_->active)return;auto next=state_->wire;next.stage=0;next.complete=next.total=0;if(!state_->write(next))return;state_->wire=next;state_->active=false;state_->notify();}
LiveTransferWriter::~LiveTransferWriter(){clear();}
std::optional<LiveTransfer> read_live_transfer(const std::filesystem::path& profile)noexcept{
    try{
        const auto user=user_sid(GetCurrentProcess());if(user.empty())return {};const auto name=object_name(profile,user);if(name.empty())return {};
        Handle mutex{OpenMutexW(SYNCHRONIZE|MUTEX_MODIFY_STATE|READ_CONTROL,FALSE,(name+L".mutex").c_str())};Handle mapping{OpenFileMappingW(FILE_MAP_READ|READ_CONTROL,FALSE,(name+L".state").c_str())};if(!mutex.value || !mapping.value || !owned_object(mutex.value,user) || !owned_object(mapping.value,user))return {};
        View view{MapViewOfFile(mapping.value,FILE_MAP_READ,0,0,sizeof(Wire))};if(!view.value)return {};Wire wire;{Lock lock(mutex.value);if(!lock.held)return {};std::memcpy(&wire,view.value,sizeof(wire));}
        const std::string binding(wire.binding.begin(),wire.binding.end());if(wire.version!=1 || wire.size!=sizeof(Wire) || wire.stage<1 || wire.stage>13 || !wire.nonce || !wire.pid || !wire.born || !binding_valid(binding) || (wire.total && wire.complete>wire.total))return {};
        auto process=std::shared_ptr<void>(OpenProcess(SYNCHRONIZE|PROCESS_QUERY_LIMITED_INFORMATION,FALSE,wire.pid),[](void* handle){if(handle)CloseHandle(handle);});if(!process || WaitForSingleObject(process.get(),0)!=WAIT_TIMEOUT)return {};FILETIME born{},exit{},kernel{},cpu{};if(!GetProcessTimes(process.get(),&born,&exit,&kernel,&cpu) || file_time(born)!=wire.born)return {};const auto publisher=user_sid(process.get());if(publisher.empty() || !EqualSid(reinterpret_cast<const TOKEN_USER*>(publisher.data())->User.Sid,reinterpret_cast<const TOKEN_USER*>(user.data())->User.Sid))return {};
        return LiveTransfer{binding,wire.stage,wire.pid,wire.complete,wire.total,wire.born,std::move(process)};
    }catch(...){return {};}
}
std::optional<TransferMeter> transfer_meter(std::uint32_t stage,std::uint64_t complete,std::uint64_t total) noexcept{
    if(stage<1 || stage>13)return {};
    const bool bytes=stage==8 || stage==9 || stage==10 || stage==12;
    if(!bytes || !total)return TransferMeter{};
    return TransferMeter{false,100.0*static_cast<double>((std::min)(complete,total))/static_cast<double>(total)};
}
std::wstring transfer_progress_text(std::uint32_t stage,std::uint64_t complete,std::uint64_t total){
    const bool upload=stage==8 || stage==10,download=stage==9 || stage==12;
    std::wstring text=upload?L"Uploading encrypted backup":download?L"Downloading encrypted backup":stage==3?L"Saving protected cloud settings":stage==6 || stage==11 || stage==13?L"Verifying cloud data":L"Checking cloud connection";
    if((upload || download) && total)text+=L" · "+std::to_wstring(percent(complete,total))+L"%";else text+=L"…";return text;
}
}
