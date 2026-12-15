#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "native_notifications.h"
#include <objbase.h>
#include <xmllite.h>
#include <shlwapi.h>
#include <iostream>
#include <stdexcept>
#include <vector>
void require(bool value){if(!value)throw std::runtime_error("Notification content fixture failed");}
std::wstring title(const std::wstring& xml){
    auto encoded=std::wstring(1,0xfeff)+xml;
    IStream* stream=SHCreateMemStream(reinterpret_cast<const BYTE*>(encoded.data()),static_cast<UINT>(encoded.size()*sizeof(wchar_t)));require(stream!=nullptr);
    struct Stream{IStream* value;~Stream(){value->Release();}} source{stream};
    IXmlReader* reader=nullptr;require(SUCCEEDED(CreateXmlReader(__uuidof(IXmlReader),reinterpret_cast<void**>(&reader),nullptr)));
    struct Reader{IXmlReader* value;~Reader(){value->Release();}} parser{reader};
    require(SUCCEEDED(reader->SetProperty(XmlReaderProperty_DtdProcessing,DtdProcessing_Prohibit)));require(SUCCEEDED(reader->SetInput(stream)));
    std::wstring first;unsigned texts=0;bool capture=false;XmlNodeType kind;HRESULT status;
    while((status=reader->Read(&kind))==S_OK){
        if(kind==XmlNodeType_Element || kind==XmlNodeType_EndElement){const wchar_t* name=nullptr;UINT length=0;require(SUCCEEDED(reader->GetLocalName(&name,&length)));const std::wstring_view local(name,length);require(local!=L"actions" && local!=L"action");if(local==L"text"){if(kind==XmlNodeType_Element)capture=++texts==1;else capture=false;}}
        else if(capture && (kind==XmlNodeType_Text || kind==XmlNodeType_Whitespace)){const wchar_t* value=nullptr;UINT length=0;require(SUCCEEDED(reader->GetValue(&value,&length)));first.append(value,length);}
    }
    require(status==S_FALSE && texts==3);return first;
}
int main(){try{
    const auto apartment=CoInitializeEx(nullptr,COINIT_MULTITHREADED);require(SUCCEEDED(apartment));struct Com{~Com(){CoUninitialize();}} com;
    const std::wstring game=L"Paper & <actions><action content=\"run\"/></actions> 'edition'";
    for(const auto notice:{saveborne::NativeNotice::checking,saveborne::NativeNotice::saving,saveborne::NativeNotice::transferring,saveborne::NativeNotice::verifying,saveborne::NativeNotice::complete,saveborne::NativeNotice::review}){
        const auto xml=saveborne::notice_xml(notice,0,game);require(title(xml)==game);require(xml.find(L"<actions>")==std::wstring::npos);
        if(notice==saveborne::NativeNotice::saving || notice==saveborne::NativeNotice::transferring)require(xml.find(L"{progressValueString}")!=std::wstring::npos && xml.find(L"{progressText}")==std::wstring::npos);
    }
    const auto abnormal=saveborne::notice_xml(saveborne::NativeNotice::review,141,game);
    const auto kept=saveborne::launch_dashboard_status(7,141,true);
    require(kept.severity==1 && kept.text.find(L"Nothing was uploaded")!=std::wstring::npos);
    require(abnormal.find(kept.text)!=std::wstring::npos && abnormal.find(L"Backup history")!=std::wstring::npos);
    const auto stale=saveborne::notice_xml(saveborne::NativeNotice::review,130,game);
    require(title(stale)==game && stale.find(L"Synchronize now")!=std::wstring::npos);
    require(stale.find(L"not started")==std::wstring::npos);
    const auto held=saveborne::launch_dashboard_status(6,130,true);
    require(held.severity==1 && held.text==saveborne::launch_status_text(7,130));
    require(saveborne::launch_status_text(6,111).find(L"recovery")!=std::wstring::npos);
    const auto quota=saveborne::notice_xml(saveborne::NativeNotice::review,140,game);
    require(title(quota)==game && quota.find(L"Google storage is full")!=std::wstring::npos);
    require(quota.find(L"Reconnect")==std::wstring::npos);
    const auto first=saveborne::notice_xml(saveborne::NativeNotice::review,128,game);
    require(title(first)==game && first.find(L"Recover cloud save")!=std::wstring::npos);
    for(const unsigned code:{126u,127u}){
        const auto xml=saveborne::notice_xml(saveborne::NativeNotice::review,code,game);
        require(title(xml)==game && xml.find(saveborne::launch_status_text(6,code))!=std::wstring::npos);
        require(xml.find(L"Reconnect")!=std::wstring::npos);
    }
    require(title(saveborne::notice_xml(saveborne::NativeNotice::test,0,game))==L"Saveborne");
    require(title(saveborne::notice_xml(saveborne::NativeNotice::checking,0,L"\r\n\t "))==L"Saveborne");
    require(saveborne::notice_game_name(L"A\nB")==L"A B");const auto long_name=std::wstring(159,L'x')+L"\U0001F3AE";require(saveborne::notice_game_name(long_name).size()==159);
    require(title(saveborne::notice_xml(saveborne::NativeNotice::checking,0,L"Game\ufffe\uffff"))==L"Game  ");
    std::cout<<"Notification content fixture passed; no notification manager or window created.\n";return 0;
}catch(...){std::cerr<<"Notification content fixture failed.\n";return 1;}}
