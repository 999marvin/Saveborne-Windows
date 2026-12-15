// Read-only package-table inspection. Never invokes Windows Installer actions.
#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <msi.h>
#include <msiquery.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <set>
#include <source_location>
#include <stdexcept>
#include <string>
#include <vector>
struct MsiHandle{MSIHANDLE value{};~MsiHandle(){if(value)MsiCloseHandle(value);}};
void require(bool ok,std::source_location location=std::source_location::current()){if(!ok){std::cerr<<"Package inspection line "<<location.line()<<".\n";throw std::runtime_error("Package safety inspection failed");}}
std::vector<std::vector<std::wstring>> rows(MSIHANDLE db,const wchar_t* sql){
    MsiHandle view;require(MsiDatabaseOpenViewW(db,sql,&view.value)==ERROR_SUCCESS);require(MsiViewExecute(view.value,0)==ERROR_SUCCESS);
    std::vector<std::vector<std::wstring>> output;
    for(;;){MsiHandle record;const auto code=MsiViewFetch(view.value,&record.value);if(code==ERROR_NO_MORE_ITEMS)break;require(code==ERROR_SUCCESS);std::vector<std::wstring> values;
        for(UINT column=1;column<=MsiRecordGetFieldCount(record.value);++column){DWORD count=0;const auto size=MsiRecordGetStringW(record.value,column,nullptr,&count);require(size==ERROR_MORE_DATA || size==ERROR_SUCCESS);std::wstring text(static_cast<std::size_t>(count)+1,L'\0');DWORD capacity=count+1;require(MsiRecordGetStringW(record.value,column,text.data(),&capacity)==ERROR_SUCCESS);text.resize(capacity);values.push_back(std::move(text));}output.push_back(std::move(values));
    }return output;
}
int wmain(int argc,wchar_t** argv){
    if(argc!=3)return 2;
    try{
        std::map<std::wstring,std::uintmax_t> expected;std::ifstream manifest{std::filesystem::path(argv[2])};require(manifest.good());std::string line;std::getline(manifest,line);require(line=="relative_path\tsha256\tbytes");
        while(std::getline(manifest,line)){const auto first=line.find('\t'),second=line.find('\t',first+1);require(first!=std::string::npos && second!=std::string::npos && second-first==65);const std::string path=line.substr(0,first);require(path.find("..") == std::string::npos && path.find('\\')==std::string::npos && !path.starts_with('/'));const std::wstring name(path.begin(),path.end());require(expected.emplace(name,std::stoull(line.substr(second+1))).second);}
        // MSIDBOPEN_READONLY is zero; nullptr avoids the TCHAR macro's ANSI type.
        require(!expected.empty());MsiHandle db;require(MsiOpenDatabaseW(argv[1],nullptr,&db.value)==ERROR_SUCCESS);
        std::map<std::wstring,std::wstring> properties;for(const auto& row:rows(db.value,L"SELECT `Property`,`Value` FROM `Property`"))properties[row[0]]=row[1];
        require(properties[L"ProductName"]==L"Saveborne Preview" && properties[L"MSIRESTARTMANAGERCONTROL"]==L"DisableShutdown" && properties[L"REBOOT"]==L"ReallySuppress");require(!properties.contains(L"ALLUSERS") || properties[L"ALLUSERS"].empty());require(!properties.contains(L"DISABLEROLLBACK"));
        std::map<std::wstring,std::pair<std::wstring,std::wstring>> directories;for(const auto& row:rows(db.value,L"SELECT `Directory`,`Directory_Parent`,`DefaultDir` FROM `Directory`"))directories[row[0]]={row[1],row[2]};
        require(directories[L"INSTALLFOLDER"].first==L"ProgramsFolder" && directories[L"ProgramsFolder"].first==L"LocalAppDataFolder" && directories[L"AssetsFolder"].first==L"INSTALLFOLDER" && directories[L"SaveborneMenuFolder"].first==L"ProgramMenuFolder");
        std::map<std::wstring,std::wstring> components;for(const auto& row:rows(db.value,L"SELECT `Component`,`Directory_` FROM `Component`"))components[row[0]]=row[1];
        std::set<std::wstring> found;
        for(const auto& row:rows(db.value,L"SELECT `Component_`,`FileName`,`FileSize` FROM `File`")){auto name=row[1];const auto separator=name.find('|');if(separator!=std::wstring::npos)name.erase(0,separator+1);const auto& directory=components.at(row[0]);require(directory==L"INSTALLFOLDER" || directory==L"AssetsFolder");if(directory==L"AssetsFolder")name=L"assets/"+name;const auto match=expected.find(name);require(match!=expected.end() && match->second==std::stoull(row[2]) && found.insert(name).second);}
        require(found.size()==expected.size());
        for(const auto& row:rows(db.value,L"SELECT `Root`,`Key` FROM `Registry`"))require(row[0]==L"1" && (row[1]==L"Software\\Saveborne\\Installer" || row[1].starts_with(L"Software\\Saveborne\\Installer\\")));
        for(const auto& row:rows(db.value,L"SELECT `FileName`,`DirProperty`,`InstallMode` FROM `RemoveFile`"))require(row[0].empty() && row[2]==L"2" && (row[1]==L"SaveborneMenuFolder" || row[1]==L"INSTALLFOLDER" || row[1]==L"AssetsFolder" || row[1]==L"ProgramsFolder"));
        require(rows(db.value,L"SELECT `Name` FROM `_Tables` WHERE `Name`='CustomAction'").empty());
        require(rows(db.value,L"SELECT `Name` FROM `_Tables` WHERE `Name`='RemoveRegistry'").empty());
        std::map<std::wstring,int> sequence;for(const auto& row:rows(db.value,L"SELECT `Action`,`Sequence` FROM `InstallExecuteSequence`"))sequence[row[0]]=std::stoi(row[1]);
        require(sequence.at(L"InstallInitialize")<sequence.at(L"RemoveExistingProducts") && sequence.at(L"RemoveExistingProducts")<sequence.at(L"InstallFinalize"));
        const auto shortcuts=rows(db.value,L"SELECT `Directory_`,`Target`,`Arguments` FROM `Shortcut`");require(shortcuts.size()==1 && shortcuts[0][0]==L"SaveborneMenuFolder" && shortcuts[0][1]==L"[INSTALLFOLDER]Saveborne.exe" && shortcuts[0][2].empty());
        std::cout<<"Read-only MSI inspection passed: "<<found.size()<<" explicit files, per-user paths, owned HKCU registration, transactional upgrade and no custom actions. No installation executed.\n";return 0;
    }catch(const std::exception&){std::cerr<<"MSI table/payload inspection failed. No installation was attempted.\n";return 1;}
}
