#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.Graphics.Imaging.h>
#include <filesystem>
#include <fstream>
#include <iostream>

int wmain(int argc,wchar_t** argv){
    winrt::init_apartment(winrt::apartment_type::multi_threaded);
    if(argc==2){
        try{
            const auto file=winrt::Windows::Storage::StorageFile::GetFileFromPathAsync(argv[1]).get();
            const auto stream=file.OpenReadAsync().get();
            const auto decoder=winrt::Windows::Graphics::Imaging::BitmapDecoder::CreateAsync(stream).get();
            const auto bitmap=decoder.GetSoftwareBitmapAsync().get();
            std::cout<<"Native cached-image decode passed: "<<bitmap.PixelWidth()<<'x'<<bitmap.PixelHeight()<<". Read only; no UI or save access.\n";return 0;
        }catch(winrt::hresult_error const& error){std::cout<<"Native cached-image decode HRESULT "<<error.code().value<<'\n';return 1;}
    }
    const auto temp=std::filesystem::temp_directory_path();
    const auto root=temp/(L"saveborne-art-path-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));
    if(!std::filesystem::create_directory(root))return 2;
    struct Cleanup{std::filesystem::path root,temp;~Cleanup(){if(root.parent_path()==temp && root.filename().wstring().starts_with(L"saveborne-art-path-")){std::error_code error;std::filesystem::remove_all(root,error);}}}cleanup{root,temp};
    try{
        std::filesystem::create_directories(root/L"Catalog-v1"/L"Artwork");
        const auto actual=root/L"Catalog-v1"/L"Artwork"/L"fixture.png";
        {std::ofstream file(actual,std::ios::binary);file<<"synthetic path probe; not an image decode test";}
        auto mixed=root/L"Catalog-v1/Artwork"/L"fixture.png";
        std::int32_t raw_error=0;
        try{const auto file=winrt::Windows::Storage::StorageFile::GetFileFromPathAsync(mixed.wstring()).get();(void)file;}
        catch(winrt::hresult_error const& error){raw_error=error.code().value;}
        mixed.make_preferred();
        const auto file=winrt::Windows::Storage::StorageFile::GetFileFromPathAsync(mixed.wstring()).get();
        const auto stream=file.OpenReadAsync().get();
        if(stream.Size()==0)return 3;
        std::cout<<"Mixed-path HRESULT "<<raw_error<<"; normalized path opened and streamed successfully. No app, profile or save files opened.\n";
        return 0;
    }catch(winrt::hresult_error const& error){std::cout<<"Storage path probe HRESULT "<<error.code().value<<'\n';return 1;}
    catch(...){std::cout<<"Storage path probe failed.\n";return 1;}
}
