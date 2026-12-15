#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <MddBootstrap.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Windows.ApplicationModel.Activation.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.Storage.FileProperties.h>
#include "windows_fs_safety.h"
#include "profile_jobs.h"
#include <winrt/Windows.Data.Json.h>
#include <algorithm>
#include <iostream>
#include <string>
#include <string_view>
using namespace winrt;
static int outcome=1;
struct ArtworkProbe : Microsoft::UI::Xaml::ApplicationT<ArtworkProbe> {
    std::wstring path,target_id;
    ArtworkProbe(std::wstring value,std::wstring target):path(std::move(value)),target_id(std::move(target)){}
    void OnLaunched(Microsoft::UI::Xaml::LaunchActivatedEventArgs const&){run();}
    fire_and_forget run(){
        const auto lifetime=get_strong();int stage=1;
        try{
            double crop_x=.5,crop_y=.5;
            if(path.starts_with(L"profile:")){
                const auto profile=std::filesystem::path(path.substr(8));
                using namespace Windows::Data::Json;JsonObject target;target.Insert(L"id",JsonValue::CreateStringValue(target_id));target.Insert(L"name",JsonValue::CreateStringValue(L"Artwork diagnostic"));JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"cached"));request.Insert(L"target",target);
                const auto result=saveborne::profile_media(profile,to_string(request.Stringify()));
                if(result.code){std::cout<<"Offline artwork metadata status "<<result.code<<'\n';Exit();co_return;}
                const auto value=Windows::Data::Json::JsonObject::Parse(result.json);
                path=value.GetNamedString(L"path");crop_x=value.GetNamedNumber(L"crop_x");crop_y=value.GetNamedNumber(L"crop_y");
                std::cout<<"Offline artwork path length "<<path.size()<<"; crop "<<crop_x<<','<<crop_y<<". No path or credentials logged.\n";
            }
            std::cout<<"Mixed separators present: "<<(path.find(L'/')!=std::wstring::npos?"yes":"no")<<". Normalizing before WinRT.\n";
            auto preferred=std::filesystem::path(path);path=preferred.make_preferred().wstring();
            saveborne::PinnedLocalDirectory pin;
            if(!pin.open(std::filesystem::path(path).parent_path()))throw_hresult(E_ACCESSDENIED);
            const auto file=co_await Windows::Storage::StorageFile::GetFileFromPathAsync(path);
            stage=2;const auto properties=co_await file.GetBasicPropertiesAsync();
            if(properties.Size()>16*1024*1024)throw_hresult(E_INVALIDARG);
            stage=3;const auto stream=co_await file.OpenReadAsync();
            Microsoft::UI::Xaml::Media::Imaging::BitmapImage bitmap;
            stage=4;bitmap.DecodePixelWidth(640);
            stage=5;co_await bitmap.SetSourceAsync(stream);
            stage=6;Microsoft::UI::Xaml::Controls::Image image;image.Source(bitmap);
            if(bitmap.PixelWidth()<=0 || bitmap.PixelHeight()<=0)throw_hresult(E_FAIL);
            const auto scale=std::max(400.0/bitmap.PixelWidth(),225.0/bitmap.PixelHeight());
            stage=7;image.Width(bitmap.PixelWidth()*scale);image.Height(bitmap.PixelHeight()*scale);
            Microsoft::UI::Xaml::Media::TranslateTransform transform;
            transform.X((400.0-image.Width())*crop_x);transform.Y((225.0-image.Height())*crop_y);image.RenderTransform(transform);
            std::cout<<"WinUI bitmap loading and layout passed: "<<bitmap.PixelWidth()<<'x'<<bitmap.PixelHeight()<<". No visible window or save access.\n";outcome=0;
        }catch(hresult_error const& error){std::cout<<"WinUI artwork stage "<<stage<<" HRESULT "<<error.code().value<<'\n';}
        catch(...){std::cout<<"WinUI artwork stage "<<stage<<" failed.\n";}
        Exit();
    }
};
int wmain(int argc,wchar_t** argv){
    if(argc<2 || argc>3 || (std::wstring_view(argv[1]).starts_with(L"profile:") && argc!=3))return 2;
    try{
        init_apartment(apartment_type::single_threaded);const PACKAGE_VERSION minimum{};
        check_hresult(MddBootstrapInitialize2(0x00010008,L"",minimum,MddBootstrapInitializeOptions_None));
        Microsoft::UI::Xaml::Application::Start([&](auto const&){make<ArtworkProbe>(argv[1],argc==3?argv[2]:L"");});
        MddBootstrapShutdown();return outcome;
    }catch(hresult_error const& error){std::cout<<"WinUI artwork setup HRESULT "<<error.code().value<<'\n';return 1;}
}
