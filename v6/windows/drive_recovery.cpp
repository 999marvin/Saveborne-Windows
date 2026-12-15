// One-time import through an existing user-authorized Drive connection. Only
// lsjson and cat are constructed: no remote mkdir/upload/delete/rename path.
#include "profile_jobs.h"
#include "profile_key.h"
#include "windows_fs_safety.h"
#include <Windows.h>
#include <shlobj.h>
#include <bcrypt.h>
#include <vector>
#include <array>
#include <algorithm>
#include <string_view>
namespace saveborne { namespace {
struct H {HANDLE value=INVALID_HANDLE_VALUE;~H(){close();}void close(){if(value && value!=INVALID_HANDLE_VALUE)CloseHandle(value);value=INVALID_HANDLE_VALUE;}};
struct SecretBytes {std::vector<char> bytes;~SecretBytes(){if(!bytes.empty())SecureZeroMemory(bytes.data(),bytes.size());}};
struct OwnedConfig {
    std::filesystem::path path;HANDLE parent=INVALID_HANDLE_VALUE;
    ~OwnedConfig(){HANDLE file=INVALID_HANDLE_VALUE;if(parent!=INVALID_HANDLE_VALUE && open_relative_file(parent,path.filename(),DELETE|FILE_READ_ATTRIBUTES,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,1,nullptr,file)){FILE_DISPOSITION_INFO remove{TRUE};SetFileInformationByHandle(file,FileDispositionInfo,&remove,sizeof(remove));CloseHandle(file);}}
};
std::wstring quote(std::wstring_view value) {
    std::wstring out=L"\"";std::size_t slashes=0;
    for(const auto c:value){if(c==L'\\'){++slashes;continue;}out.append(slashes*(c==L'\"'?2:1),L'\\');slashes=0;if(c==L'\"')out+=L'\\';out+=c;}
    out.append(slashes*2,L'\\');return out+L'\"';
}
bool leaf(std::wstring_view value){return !value.empty() && value.size()<256 && std::all_of(value.begin(),value.end(),[](wchar_t c){return (c>=L'a'&&c<=L'z')||(c>=L'A'&&c<=L'Z')||(c>=L'0'&&c<=L'9')||c==L'.'||c==L'_'||c==L'-';}) && value!=L"." && value!=L"..";}
bool location(std::wstring_view remote,std::wstring_view folder){return leaf(remote) && folder.size()<=512 && folder.find_first_of(L"\\:\"\r\n\t")==std::wstring_view::npos && !folder.starts_with(L"/") && folder.find(L"..")==std::wstring_view::npos;}
bool drive_connection(std::vector<char> const& bytes,std::wstring_view remote) {
    std::string name;for(const auto c:remote)name+=static_cast<char>(c);const std::string section="["+name+"]";
    const auto trim=[](std::string_view text){const auto first=text.find_first_not_of(" \t\r");if(first==std::string_view::npos)return std::string_view{};return text.substr(first,text.find_last_not_of(" \t\r")-first+1);};
    std::string_view input(bytes.data(),bytes.size());bool selected=false,drive=false;unsigned sections=0,types=0;
    while(!input.empty()) {const auto end=input.find('\n');const auto line=trim(input.substr(0,end));input=end==std::string_view::npos?std::string_view{}:input.substr(end+1);
        if(line.starts_with("[")){selected=line==section;if(selected)++sections;continue;}
        if(!selected || line.empty() || line.starts_with("#") || line.starts_with(";"))continue;
        const auto equals=line.find('=');if(equals!=std::string_view::npos && trim(line.substr(0,equals))=="type"){++types;drive=trim(line.substr(equals+1))=="drive";}
    }
    return sections==1 && types==1 && drive;
}
std::vector<wchar_t> environment() {
    std::vector<wchar_t> out;const auto source=GetEnvironmentStringsW();if(!source)return out;
    for(auto line=source;*line;line+=wcslen(line)+1)if(_wcsnicmp(line,L"RCLONE_",7)!=0){const auto n=wcslen(line);out.insert(out.end(),line,line+n+1);}
    FreeEnvironmentStringsW(source);out.push_back(0);return out;
}
bool run(const std::filesystem::path& helper,const std::vector<std::wstring>& args,HANDLE destination,std::uint64_t maximum,std::string& output,std::uint32_t& diagnostic) {
    diagnostic=1;SECURITY_ATTRIBUTES security{sizeof(security),nullptr,TRUE};H read,write,error_read,error_write,nul,process,thread,job;
    if(!CreatePipe(&read.value,&write.value,&security,0) || !SetHandleInformation(read.value,HANDLE_FLAG_INHERIT,0))return false;
    if(!CreatePipe(&error_read.value,&error_write.value,&security,0) || !SetHandleInformation(error_read.value,HANDLE_FLAG_INHERIT,0))return false;
    nul.value=CreateFileW(L"NUL",GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,&security,OPEN_EXISTING,0,nullptr);if(nul.value==INVALID_HANDLE_VALUE)return false;
    job.value=CreateJobObjectW(nullptr,nullptr);JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};limits.BasicLimitInformation.LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if(!job.value || !SetInformationJobObject(job.value,JobObjectExtendedLimitInformation,&limits,sizeof(limits)))return false;
    SIZE_T size=0;InitializeProcThreadAttributeList(nullptr,1,0,&size);std::vector<unsigned char> storage(size);
    auto attributes=reinterpret_cast<PPROC_THREAD_ATTRIBUTE_LIST>(storage.data());if(!InitializeProcThreadAttributeList(attributes,1,0,&size))return false;
    struct Attributes {PPROC_THREAD_ATTRIBUTE_LIST value;~Attributes(){DeleteProcThreadAttributeList(value);}} cleanup{attributes};
    const HANDLE handles[]={write.value,error_write.value,nul.value};if(!UpdateProcThreadAttribute(attributes,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST,const_cast<HANDLE*>(handles),sizeof(handles),nullptr,nullptr))return false;
    STARTUPINFOEXW startup{};startup.StartupInfo.cb=sizeof(startup);startup.StartupInfo.dwFlags=STARTF_USESTDHANDLES|STARTF_USESHOWWINDOW;startup.StartupInfo.wShowWindow=SW_HIDE;
    startup.StartupInfo.hStdOutput=write.value;startup.StartupInfo.hStdError=error_write.value;startup.StartupInfo.hStdInput=nul.value;startup.lpAttributeList=attributes;
    std::wstring command=quote(helper.wstring());for(const auto& arg:args)command+=L" "+quote(arg);auto env=environment();PROCESS_INFORMATION info{};
    diagnostic=2;if(!CreateProcessW(helper.c_str(),command.data(),nullptr,nullptr,TRUE,EXTENDED_STARTUPINFO_PRESENT|CREATE_SUSPENDED|CREATE_NO_WINDOW|CREATE_UNICODE_ENVIRONMENT,env.data(),helper.parent_path().c_str(),&startup.StartupInfo,&info))return false;
    process.value=info.hProcess;thread.value=info.hThread;
    diagnostic=3;if(!AssignProcessToJobObject(job.value,process.value)){TerminateProcess(process.value,1);return false;}ResumeThread(thread.value);thread.close();write.close();error_write.close();
    SecretBytes errors;const auto drain_errors=[&]{DWORD available=0;std::array<char,4096> bytes{};while(PeekNamedPipe(error_read.value,nullptr,0,nullptr,&available,nullptr)&&available){DWORD received=0;if(!ReadFile(error_read.value,bytes.data(),std::min<DWORD>(available,static_cast<DWORD>(bytes.size())),&received,nullptr))break;const auto keep=std::min<std::size_t>(received,8192-errors.bytes.size());errors.bytes.insert(errors.bytes.end(),bytes.data(),bytes.data()+keep);}SecureZeroMemory(bytes.data(),bytes.size());};
    const auto start=GetTickCount64();std::uint64_t total=0;std::array<char,65536> buffer{};
    diagnostic=4;for(;;){drain_errors();DWORD available=0;if(!PeekNamedPipe(read.value,nullptr,0,nullptr,&available,nullptr))break;
        if(available){DWORD received=0;if(!ReadFile(read.value,buffer.data(),std::min<DWORD>(available,static_cast<DWORD>(buffer.size())),&received,nullptr))return false;
            total+=received;if(total>maximum)return false;
            if(destination!=INVALID_HANDLE_VALUE){DWORD written=0;if(!WriteFile(destination,buffer.data(),received,&written,nullptr)||written!=received){diagnostic=10000+GetLastError();return false;}}
            else output.append(buffer.data(),received);
        }else if(WaitForSingleObject(process.value,25)==WAIT_OBJECT_0) {
            // The child can write and exit during the wait. Drain those final
            // bytes before treating process completion as end of output.
            DWORD remaining=0;if(PeekNamedPipe(read.value,nullptr,0,nullptr,&remaining,nullptr) && remaining)continue;
            break;
        }
        if(GetTickCount64()-start>600000)return false;
    }
    if(WaitForSingleObject(process.value,5000)!=WAIT_OBJECT_0)return false;drain_errors();DWORD code=1;if(!GetExitCodeProcess(process.value,&code))return false;
    if(code==0){diagnostic=0;return true;}
    // Raw provider messages may contain credentials. Classify in bounded,
    // wiped memory; return only a fixed numeric reason, never the text.
    for(auto& c:errors.bytes)if(c>='A'&&c<='Z')c=static_cast<char>(c-'A'+'a');
    const std::string_view message(errors.bytes.data(),errors.bytes.size());diagnostic=1000+std::min<DWORD>(code,999);
    const std::pair<std::string_view,std::uint32_t> reasons[]={{"invalid_grant",203},{"sharing violation",201},{"save config",200},{"object not found",204},{"not found",205},{"cannotdownloadabusivefile",211},{"downloadquotaexceeded",212},{"ratelimitexceeded",213},{"insufficientpermissions",214},{"insufficientfilepermissions",215},{"appnotauthorizedtofile",216},{"access_token_scope_insufficient",217},{"accessnotconfigured",218},{"filenotdownloadable",219},{"403",206},{"404",207},{"failed to create file system",208},{"timeout",209}};
    for(const auto& [needle,value]:reasons)if(message.find(needle)!=std::string_view::npos){diagnostic=value;break;}
    return false;
}
}
ProfileJobResult read_drive_recovery(const std::filesystem::path& profile,const std::wstring& remote,const std::wstring& folder,const std::wstring& name) noexcept {
    try {
        if(!location(remote,folder) || (!name.empty() && (!leaf(name) || !name.ends_with(L".enc"))))return {124,{}};
        PinnedLocalDirectory profile_pin;if(!profile_pin.open(profile))return {123,{}};
        wchar_t module[32768]{};if(!GetModuleFileNameW(nullptr,module,32768))return {121,{}};
        const auto helper=std::filesystem::path(module).parent_path()/L"rclone.exe";PinnedLocalDirectory helper_pin;if(!helper_pin.open(helper.parent_path()))return {121,{}};
        H helper_file;if(!open_relative_file(helper_pin.leaf_handle(),helper.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,helper_file.value))return {121,{}};
        PWSTR roaming=nullptr;if(FAILED(SHGetKnownFolderPath(FOLDERID_RoamingAppData,KF_FLAG_DONT_VERIFY,nullptr,&roaming)))return {120,{}};
        const auto config_source=std::filesystem::path(roaming)/L"rclone"/L"rclone.conf";CoTaskMemFree(roaming);
        PinnedLocalDirectory source_pin;if(!source_pin.open(config_source.parent_path()))return {120,{}};
        H source;if(!open_relative_file(source_pin.leaf_handle(),config_source.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,source.value))return {120,{}};
        LARGE_INTEGER length{};if(!GetFileSizeEx(source.value,&length) || length.QuadPart<1 || length.QuadPart>65536)return {120,{}};
        SecretBytes secret;secret.bytes.resize(static_cast<std::size_t>(length.QuadPart));DWORD count=0;if(!ReadFile(source.value,secret.bytes.data(),static_cast<DWORD>(secret.bytes.size()),&count,nullptr)||count!=secret.bytes.size())return {120,{}};
        if(!drive_connection(secret.bytes,remote))return {120,{}};
        const auto base=profile/L"RecoveryImports";if(ensure_private_profile_directory(base)!=KeyStatus::ok)return {123,{}};
        std::array<unsigned char,16> random{};if(BCryptGenRandom(nullptr,random.data(),static_cast<ULONG>(random.size()),BCRYPT_USE_SYSTEM_PREFERRED_RNG)<0)return {123,{}};
        constexpr wchar_t hex[]=L"0123456789abcdef";std::wstring nonce;for(const auto b:random){nonce+=hex[b>>4];nonce+=hex[b&15];}
        const auto directory=base/nonce;if(ensure_private_profile_directory(directory)!=KeyStatus::ok)return {123,{}};
        PinnedLocalDirectory spool;if(!spool.open(directory))return {123,{}};
        // The helper may atomically refresh its throwaway OAuth configuration.
        // Keep that writable, owner-only directory separate from downloaded
        // backup files. Our own creation/removal stays directory-handle-relative.
        const auto connection=directory/L"Connection";if(ensure_private_profile_directory(connection)!=KeyStatus::ok)return {123,{}};
        PinnedLocalDirectory connection_pin;if(!connection_pin.open(connection,true))return {123,{}};
        OwnedConfig copy{connection/L"connection.conf",connection_pin.leaf_handle()};H cloned;if(create_private_staging_file(connection_pin.leaf_handle(),copy.path.filename(),cloned.value)!=KeyStatus::ok)return {123,{}};
        DWORD written=0;if(!WriteFile(cloned.value,secret.bytes.data(),static_cast<DWORD>(secret.bytes.size()),&written,nullptr)||written!=secret.bytes.size() || !FlushFileBuffers(cloned.value))return {123,{}};cloned.close();
        const std::wstring root=remote+L":"+folder;const std::vector<std::wstring> options{L"--config",copy.path.wstring(),L"--log-level",L"ERROR",L"--retries",L"1",L"--low-level-retries",L"3"};
        if(name.empty()){
            auto args=options;args.insert(args.begin(),{L"lsjson",root,L"--files-only",L"--max-depth",L"1"});std::string listing;
            std::uint32_t diagnostic=0;if(!run(helper,args,INVALID_HANDLE_VALUE,1024*1024,listing,diagnostic))return {122,{},diagnostic};
            const auto size=MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,listing.data(),static_cast<int>(listing.size()),nullptr,0);if(size<1)return {122,{}};
            std::wstring wide(static_cast<std::size_t>(size),L'\0');MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,listing.data(),static_cast<int>(listing.size()),wide.data(),size);return {0,std::move(wide)};
        }
        for(const auto& leaf_name:{name,name+L".sha256"}){
            H destination;if(create_private_staging_file(spool.leaf_handle(),leaf_name,destination.value)!=KeyStatus::ok)return {123,{}};
            auto args=options;args.insert(args.begin(),{L"cat",root+L"/"+leaf_name});std::string unused;
            std::uint32_t diagnostic=0;if(!run(helper,args,destination.value,leaf_name.ends_with(L".sha256")?4096ull:2ull*1024*1024*1024,unused,diagnostic) || !FlushFileBuffers(destination.value))return {122,{},diagnostic};
        }
        // Only a private local path is returned; it contains no account tokens.
        return {0,directory.wstring()};
    }catch(...){return {123,{}};}
}
}
