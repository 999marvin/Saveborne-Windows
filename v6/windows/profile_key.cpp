#include "profile_key.h"
#include "windows_fs_safety.h"
#include <Windows.h>
#include <wincrypt.h>
#include <bcrypt.h>
#include <sddl.h>
#include <aclapi.h>
#include <algorithm>
#include <vector>

namespace saveborne {
namespace {
constexpr std::array<BYTE, 16> magic{'S','a','v','e','b','o','r','n','e','K','e','y','V','1',0,0};
constexpr char entropy[] = "saveborne-windows-profile-key-v1";
struct Handle { HANDLE value = INVALID_HANDLE_VALUE; ~Handle() { if (value != INVALID_HANDLE_VALUE && value) CloseHandle(value); } };
struct Local { void* value = nullptr; ~Local() { if (value) LocalFree(value); } };
struct ProtectedBlob { DATA_BLOB value{}; ~ProtectedBlob() { if (value.pbData) { SecureZeroMemory(value.pbData, value.cbData); LocalFree(value.pbData); } } };
template<std::size_t N> struct Secret { std::array<BYTE, N> value{}; ~Secret() { SecureZeroMemory(value.data(), value.size()); } };

bool current_user(std::vector<BYTE>& token_user) {
    Handle token;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token.value)) return false;
    DWORD size = 0;
    GetTokenInformation(token.value, TokenUser, nullptr, 0, &size);
    if (!size || size > 65536) return false;
    token_user.resize(size);
    return GetTokenInformation(token.value, TokenUser, token_user.data(), size, &size) != FALSE;
}
bool private_descriptor(Local& descriptor) {
    std::vector<BYTE> user;
    if (!current_user(user)) return false;
    Local text;
    if (!ConvertSidToStringSidW(reinterpret_cast<TOKEN_USER*>(user.data())->User.Sid, reinterpret_cast<LPWSTR*>(&text.value))) return false;
    const auto sid = static_cast<const wchar_t*>(text.value);
    const std::wstring sddl = std::wstring(L"O:") + sid + L"D:P(A;;FA;;;" + sid + L")";
    return ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &descriptor.value, nullptr) != FALSE;
}
bool private_file(HANDLE file) {
    std::vector<BYTE> user;
    if (!current_user(user)) return false;
    Local descriptor;
    PSID owner = nullptr; PACL dacl = nullptr;
    if (GetSecurityInfo(file, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        &owner, nullptr, &dacl, nullptr, &descriptor.value) != ERROR_SUCCESS) return false;
    SECURITY_DESCRIPTOR_CONTROL control{}; DWORD revision = 0;
    if (!GetSecurityDescriptorControl(descriptor.value, &control, &revision) || !(control & SE_DACL_PROTECTED) ||
        !dacl || dacl->AceCount != 1 || !EqualSid(owner, reinterpret_cast<TOKEN_USER*>(user.data())->User.Sid)) return false;
    void* ace = nullptr;
    if (!GetAce(dacl, 0, &ace)) return false;
    const auto allowed = static_cast<ACCESS_ALLOWED_ACE*>(ace);
    return allowed->Header.AceType == ACCESS_ALLOWED_ACE_TYPE && !(allowed->Header.AceFlags & INHERITED_ACE) &&
        (allowed->Mask & FILE_ALL_ACCESS) == FILE_ALL_ACCESS &&
        EqualSid(&allowed->SidStart, reinterpret_cast<TOKEN_USER*>(user.data())->User.Sid);
}
DATA_BLOB context() { return {static_cast<DWORD>(sizeof(entropy)-1), reinterpret_cast<BYTE*>(const_cast<char*>(entropy))}; }
}
ProfileKey::~ProfileKey() { SecureZeroMemory(value_.data(), value_.size()); }
RecoveryKeyFile::~RecoveryKeyFile() { if (file_ != INVALID_HANDLE_VALUE) CloseHandle(file_); }
KeyStatus RecoveryKeyFile::create(const std::filesystem::path& path) noexcept {
    try {
        if (file_ != INVALID_HANDLE_VALUE || !local_file_component_valid(path.filename()) ||
            !parent_.open(path.parent_path())) return KeyStatus::unsafe_path;
        Local descriptor;
        if (!private_descriptor(descriptor)) return KeyStatus::access_failed;
        SECURITY_ATTRIBUTES attributes{sizeof(attributes),descriptor.value,FALSE};
        file_ = CreateFileW(path.c_str(),GENERIC_READ|GENERIC_WRITE|READ_CONTROL,0,&attributes,CREATE_NEW,
            FILE_FLAG_OPEN_REPARSE_POINT|FILE_FLAG_WRITE_THROUGH,nullptr);
        if (file_ == INVALID_HANDLE_VALUE) {
            const auto error=GetLastError();
            return error==ERROR_FILE_EXISTS || error==ERROR_ALREADY_EXISTS ? KeyStatus::already_exists : KeyStatus::access_failed;
        }
        if (!ordinary_file(file_) || !private_file(file_)) return KeyStatus::unsafe_path;
        return KeyStatus::ok;
    } catch (...) { return KeyStatus::access_failed; }
}

KeyStatus ensure_private_profile_directory(const std::filesystem::path& directory) noexcept {
    try {
        if(directory.filename().empty() || directory==directory.root_path()) return KeyStatus::unsafe_path;
        const auto attributes=GetFileAttributesW(directory.c_str());
        if(attributes!=INVALID_FILE_ATTRIBUTES) {
            PinnedLocalDirectory guard;if(!guard.open(directory)) return KeyStatus::unsafe_path;
            Handle file{CreateFileW(directory.c_str(),GENERIC_READ|READ_CONTROL,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT,nullptr)};
            return file.value!=INVALID_HANDLE_VALUE && private_file(file.value)?KeyStatus::ok:KeyStatus::unsafe_path;
        }
        const auto error=GetLastError();if(error!=ERROR_FILE_NOT_FOUND && error!=ERROR_PATH_NOT_FOUND) return KeyStatus::access_failed;
        const auto parent=directory.parent_path();
        if(GetFileAttributesW(parent.c_str())==INVALID_FILE_ATTRIBUTES) {
            const auto result=ensure_private_profile_directory(parent);if(result!=KeyStatus::ok) return result;
        }
        PinnedLocalDirectory guard;if(!guard.open(parent)) return KeyStatus::unsafe_path;
        Local descriptor;if(!private_descriptor(descriptor)) return KeyStatus::access_failed;
        SECURITY_ATTRIBUTES security{sizeof(security),descriptor.value,FALSE};
        if(!CreateDirectoryW(directory.c_str(),&security)) return KeyStatus::access_failed;
        return KeyStatus::ok;
    } catch(...) {return KeyStatus::access_failed;}
}

RecoveryKeyReadFile::~RecoveryKeyReadFile() {if(file_!=INVALID_HANDLE_VALUE) CloseHandle(file_);}
KeyStatus RecoveryKeyReadFile::open(const std::filesystem::path& path) noexcept {
    try {
        if(file_!=INVALID_HANDLE_VALUE || !local_file_component_valid(path.filename()) || !parent_.open(path.parent_path())) return KeyStatus::unsafe_path;
        file_=CreateFileW(path.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
        if(file_==INVALID_HANDLE_VALUE) return GetLastError()==ERROR_FILE_NOT_FOUND?KeyStatus::missing:KeyStatus::access_failed;
        if(!ordinary_file(file_)) return KeyStatus::unsafe_path;
        LARGE_INTEGER size{};if(!GetFileSizeEx(file_,&size)) return KeyStatus::access_failed;
        if(size.QuadPart<1 || size.QuadPart>4096) return KeyStatus::invalid_key_file;return KeyStatus::ok;
    } catch(...) {return KeyStatus::access_failed;}
}
KeyStatus create_private_staging_file(HANDLE directory,const std::filesystem::path& leaf,HANDLE& output) noexcept {
    if(output!=INVALID_HANDLE_VALUE) return KeyStatus::access_failed;
    try {
        if(!local_file_component_valid(leaf)) return KeyStatus::unsafe_path;
        Local descriptor;if(!private_descriptor(descriptor)) return KeyStatus::access_failed;
        Handle file;
        if(!open_relative_file(directory,leaf,GENERIC_READ|GENERIC_WRITE|DELETE|READ_CONTROL,0,2,descriptor.value,file.value,true)) {const auto error=GetLastError();return error==ERROR_FILE_EXISTS || error==ERROR_ALREADY_EXISTS?KeyStatus::already_exists:KeyStatus::access_failed;}
        if(!ordinary_file(file.value) || !private_file(file.value)) return KeyStatus::unsafe_path;
        output=file.value;file.value=INVALID_HANDLE_VALUE;return KeyStatus::ok;
    } catch(...) {return KeyStatus::access_failed;}
}
KeyStatus create_profile_key(const std::filesystem::path& directory, ProfileKey& output) noexcept {
    SecureZeroMemory(output.value_.data(), output.value_.size());
    try {
        PinnedLocalDirectory guard;
        if (!guard.open(directory)) return KeyStatus::unsafe_path;
        const auto store = directory / L"saveborne-config-v1";
        if (GetFileAttributesW(store.c_str()) != INVALID_FILE_ATTRIBUTES) return KeyStatus::profile_exists;
        if (GetLastError() != ERROR_FILE_NOT_FOUND) return KeyStatus::access_failed;
        Secret<32> random;
        if (BCryptGenRandom(nullptr, random.value.data(), static_cast<ULONG>(random.value.size()), BCRYPT_USE_SYSTEM_PREFERRED_RNG) < 0) return KeyStatus::protection_failed;
        Secret<80> plaintext;
        std::copy(magic.begin(), magic.end(), plaintext.value.begin());
        constexpr char hex[] = "0123456789abcdef";
        for (std::size_t i = 0; i < random.value.size(); ++i) {
            plaintext.value[16+i*2] = static_cast<BYTE>(hex[random.value[i] >> 4]);
            plaintext.value[17+i*2] = static_cast<BYTE>(hex[random.value[i] & 15]);
        }
        DATA_BLOB input{static_cast<DWORD>(plaintext.value.size()), plaintext.value.data()};
        auto binding = context(); ProtectedBlob encrypted;
        if (!CryptProtectData(&input, L"Saveborne private profile key", &binding, nullptr, nullptr,
            CRYPTPROTECT_UI_FORBIDDEN, &encrypted.value)) return KeyStatus::protection_failed;
        Local descriptor;
        if (!private_descriptor(descriptor)) return KeyStatus::access_failed;
        SECURITY_ATTRIBUTES attributes{sizeof(attributes), descriptor.value, FALSE};
        const auto path = directory / L"profile-key.dpapi";
        Handle file{CreateFileW(path.c_str(), GENERIC_WRITE | READ_CONTROL, 0, &attributes, CREATE_NEW,
            FILE_ATTRIBUTE_HIDDEN | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH, nullptr)};
        if (file.value == INVALID_HANDLE_VALUE) return GetLastError() == ERROR_FILE_EXISTS ? KeyStatus::already_exists : KeyStatus::access_failed;
        if (!ordinary_file(file.value) || !private_file(file.value)) return KeyStatus::unsafe_path;
        DWORD written = 0;
        if (!WriteFile(file.value, encrypted.value.pbData, encrypted.value.cbData, &written, nullptr) ||
            written != encrypted.value.cbData || !FlushFileBuffers(file.value)) return KeyStatus::access_failed;
        std::copy_n(plaintext.value.begin()+16, 64, output.value_.begin());
        return KeyStatus::ok;
    } catch (...) { return KeyStatus::access_failed; }
}

KeyStatus load_profile_key(const std::filesystem::path& directory, ProfileKey& output) noexcept {
    SecureZeroMemory(output.value_.data(), output.value_.size());
    try {
        PinnedLocalDirectory guard;
        if (!guard.open(directory)) return KeyStatus::unsafe_path;
        Handle file{CreateFileW((directory / L"profile-key.dpapi").c_str(), GENERIC_READ | READ_CONTROL,
            FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr)};
        if (file.value == INVALID_HANDLE_VALUE) return GetLastError() == ERROR_FILE_NOT_FOUND ? KeyStatus::missing : KeyStatus::access_failed;
        if (!ordinary_file(file.value) || !private_file(file.value)) return KeyStatus::unsafe_path;
        LARGE_INTEGER size{};
        if (!GetFileSizeEx(file.value, &size) || size.QuadPart <= 0 || size.QuadPart > 16384) return KeyStatus::invalid_key_file;
        std::vector<BYTE> bytes(static_cast<std::size_t>(size.QuadPart)); DWORD read = 0;
        if (!ReadFile(file.value, bytes.data(), static_cast<DWORD>(bytes.size()), &read, nullptr) || read != bytes.size()) return KeyStatus::access_failed;
        DATA_BLOB input{read, bytes.data()}; auto binding = context(); ProtectedBlob plaintext;
        if (!CryptUnprotectData(&input, nullptr, &binding, nullptr, nullptr, CRYPTPROTECT_UI_FORBIDDEN, &plaintext.value)) return KeyStatus::invalid_key_file;
        if (plaintext.value.cbData != 80 || !std::equal(magic.begin(), magic.end(), plaintext.value.pbData)) return KeyStatus::invalid_key_file;
        const auto begin = plaintext.value.pbData + 16;
        if (!std::all_of(begin, begin+64, [](BYTE c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); })) return KeyStatus::invalid_key_file;
        std::copy_n(begin, 64, output.value_.begin());
        return KeyStatus::ok;
    } catch (...) { return KeyStatus::access_failed; }
}
}
