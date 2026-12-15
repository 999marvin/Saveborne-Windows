#include "snapshot_core.h"
#include "location_inventory.h"
#include "profile_jobs.h"
#include <Windows.h>
#include <shlobj.h>

#include <iostream>
#include <string_view>
#include <vector>

int wmain(int argc, wchar_t** argv) {
    if(argc==6 && std::wstring_view(argv[1])==L"--drive-recovery-download") {
        const auto result=saveborne::read_drive_recovery(argv[2],argv[3],argv[4],argv[5]);
        if(result.code){std::wcout<<L"Read-only download status "<<result.code<<L", reason "<<result.catalog_code<<L". Provider details are not logged.\n";return static_cast<int>(result.code);}
        const auto snapshot=std::filesystem::path(result.json)/argv[5];auto checksum=snapshot;checksum+=L".sha256";
        const auto encrypted=snapshot.wstring(),hash=checksum.wstring();SaveborneSnapshotInfo info{};
        const auto code=saveborne_inspect_snapshot(encrypted.data(),encrypted.size(),hash.data(),hash.size(),&info);
        std::wcout<<(code?L"Private backup downloaded; verification failed.\n":L"Private backup downloaded; checksum and encrypted structure verified. No saves or cloud objects changed.\n");return static_cast<int>(code);
    }
    if(argc==5 && std::wstring_view(argv[1])==L"--drive-recovery-list") {
        const auto result=saveborne::read_drive_recovery(argv[2],argv[3],argv[4],L"");
        if(result.code==0)std::wcout<<L"Read-only Drive listing completed. No cloud objects changed.\n";
        else std::wcout<<L"Drive listing status "<<result.code<<L". Provider details are not logged.\n";
        return static_cast<int>(result.code);
    }
    if((argc==5 || argc==6) && std::wstring_view(argv[1])==L"--profile-recovery") {
        const auto quote=[](std::wstring const& value) {
            const auto size=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,value.data(),static_cast<int>(value.size()),nullptr,0,nullptr,nullptr);
            if(size<=0)return std::string("\"\"");std::string bytes(size,'\0');WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,value.data(),static_cast<int>(value.size()),bytes.data(),size,nullptr,nullptr);
            std::string out="\"";for(const auto c:bytes){if(c=='\\'||c=='\"')out+='\\';out+=c;}return out+'\"';
        };
        const auto folder=[](REFKNOWNFOLDERID id){PWSTR path=nullptr;if(FAILED(SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY,nullptr,&path)))return std::wstring{};std::wstring result(path);CoTaskMemFree(path);return result;};
        const auto request=std::string("{\"action\":\"preview\",\"snapshot\":")+quote(argv[3])+",\"checksum\":"+quote(argv[4])+(argc==6?",\"original_settings\":"+quote(argv[5]):"")+",\"scan\":{\"locations\":{\"documents\":"+quote(folder(FOLDERID_Documents))+",\"roaming\":"+quote(folder(FOLDERID_RoamingAppData))+",\"local\":"+quote(folder(FOLDERID_LocalAppData))+"}}}";
        const auto result=saveborne::recover_profile_snapshot(argv[2],request);
        if(result.code==0)std::wcout<<result.json<<L'\n';else std::wcout<<L"Recovery preview status "<<result.code<<L"; no save files changed.\n";
        return static_cast<int>(result.code);
    }
    if (argc == 2 && std::wstring_view(argv[1]) == L"--location-roots") {
        try {
            const auto installed = saveborne::installed_application_roots();
            const auto volumes = saveborne::local_volume_roots();
            std::wcout << L"Application inventory roots: " << installed.size()
                       << L"\nLocal storage roots: " << volumes.size() << L'\n';
            return 0;
        } catch (const std::exception&) {
            std::wcerr << L"Windows location inventory could not be completed.\n";
            return 6;
        }
    }
    if (argc != 3) {
        std::wcerr << L"Usage: saveborne-inspect <snapshot.enc> <snapshot.enc.sha256>\n";
        std::wcerr << L"       saveborne-inspect --config <config.json>\n";
        return 64;
    }

    const std::wstring_view encrypted(argv[1]);
    const std::wstring_view checksum(argv[2]);
    if (encrypted == L"--config" || encrypted == L"--cemu") {
        std::vector<wchar_t> text(1'048'576);
        const auto reader = encrypted == L"--cemu" ? saveborne_discover_cemu : saveborne_configured_targets;
        const auto status = reader(
            checksum.data(), checksum.size(), text.data(), text.size());
        if (status != 0) {
            std::wcerr << L"Configuration check failed (status " << status << L").\n";
            return static_cast<int>(status);
        }
        std::wcout << L"Save-target metadata parsed successfully.\n";
        return 0;
    }
    SaveborneSnapshotInfo result{};
    const auto status = saveborne_inspect_snapshot(encrypted.data(), encrypted.size(),
                                                checksum.data(), checksum.size(), &result);
    if (status != 0) {
        std::wcerr << L"Snapshot check failed (status " << status << L").\n";
        return static_cast<int>(status);
    }

    std::wcout << L"Checksum and encrypted file structure verified.\n"
               << L"Encrypted bytes: " << result.encrypted_bytes << L'\n'
               << L"Payload bytes: " << result.payload_bytes << L'\n'
               << L"Frames: " << result.frame_count << L'\n'
               << L"Envelope version: " << result.envelope_version << L'\n';
    return 0;
}
