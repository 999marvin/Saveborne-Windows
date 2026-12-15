#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "steam_artwork.h"
#include "steam_icon.h"
#include <shellapi.h>
#include "profile_jobs.h"
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <iostream>
#include <fstream>
#include <source_location>
namespace fs=std::filesystem;
using namespace winrt::Windows::Data::Json;
void require(bool condition,std::source_location where=std::source_location::current()){if(!condition){std::cerr<<"Steam artwork assertion line "<<where.line()<<", Windows status "<<GetLastError()<<".\n";throw std::runtime_error("Artwork fixture");}}
std::string read(const fs::path& path){std::ifstream input(path,std::ios::binary);return {std::istreambuf_iterator<char>(input),{}};}
void image(const fs::path& path,UINT width=2,UINT height=2){using Microsoft::WRL::ComPtr;ComPtr<IWICImagingFactory> factory;ComPtr<IWICStream> stream;ComPtr<IWICBitmapEncoder> encoder;ComPtr<IWICBitmapFrameEncode> frame;require(SUCCEEDED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&factory))));require(SUCCEEDED(factory->CreateStream(&stream)));require(SUCCEEDED(stream->InitializeFromFilename(path.c_str(),GENERIC_WRITE)));require(SUCCEEDED(factory->CreateEncoder(GUID_ContainerFormatPng,nullptr,&encoder)));require(SUCCEEDED(encoder->Initialize(stream.Get(),WICBitmapEncoderNoCache)));require(SUCCEEDED(encoder->CreateNewFrame(&frame,nullptr)));require(SUCCEEDED(frame->Initialize(nullptr)));require(SUCCEEDED(frame->SetSize(width,height)));auto format=GUID_WICPixelFormat32bppBGRA;require(SUCCEEDED(frame->SetPixelFormat(&format)));std::array<BYTE,16> pixels{0,255,255,255,0,255,255,255,0,255,255,255,0,255,255,255};require(SUCCEEDED(frame->WritePixels(height,width*4,static_cast<UINT>(pixels.size()),pixels.data())));require(SUCCEEDED(frame->Commit()));require(SUCCEEDED(encoder->Commit()));}
int work(int argc,wchar_t** argv){
    winrt::init_apartment(winrt::apartment_type::multi_threaded);struct Apartment{~Apartment(){winrt::clear_factory_cache();winrt::uninit_apartment();}}apartment;
    if(argc>1 && std::wstring_view(argv[1])==L"--convert-icon"){
        if(argc!=4)return ERROR_INVALID_PARAMETER;
        const auto icon=saveborne::prepare_steam_icon(argv[3],argv[2]);
        if(!icon){std::cerr<<"Image could not be converted; source was kept.\n";return ERROR_INVALID_DATA;}
        HICON extracted=nullptr;
        const auto count=ExtractIconExW(icon->c_str(),0,nullptr,&extracted,1);
        if(count!=1 || !extracted){if(extracted)DestroyIcon(extracted);return ERROR_INVALID_DATA;}
        DestroyIcon(extracted);
        std::wcout<<icon->filename().c_str()<<L"\n";
        return 0;
    }
    if(argc==7 && std::wstring_view(argv[1])==L"--cache-live"){JsonObject target;target.Insert(L"id",JsonValue::CreateStringValue(argv[3]));target.Insert(L"name",JsonValue::CreateStringValue(argv[4]));target.Insert(L"platform",JsonValue::CreateStringValue(argv[5]));target.Insert(L"title_id",JsonValue::CreateStringValue(argv[6]));JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"steam_assets"));request.Insert(L"target",target);const auto result=saveborne::profile_media(argv[2],winrt::to_string(request.Stringify()));if(result.code){std::wcout<<L"Artwork cache status "<<result.code<<L"; no Steam/save/key writes.\n";return static_cast<int>(result.code);}const auto cached=JsonObject::Parse(result.json);std::wcout<<L"Artwork cache: "<<cached.GetNamedString(L"status").c_str()<<L", assets "<<cached.GetNamedArray(L"assets").Size()<<L", missing "<<cached.GetNamedNumber(L"missing")<<L". No Steam/save/key writes.\n";return 0;}
    const auto root=fs::temp_directory_path()/(L"saveborne-steam-art-fixture-"+std::to_wstring(GetCurrentProcessId())+L"-"+std::to_wstring(GetTickCount64()));require(fs::create_directory(root));require(fs::create_directory(root/L"config"));const auto source=root/L"image.png",grid=root/L"config"/L"grid";image(source);const auto original=read(source);const auto allowed=[](void*){return true;};const auto denied=[](void*){return false;};const std::uint32_t id=2147483649u;
    const auto cache=root/L"SteamIcons";
    for(const bool portrait:{false,true}){
        const auto shaped_source=root/(portrait?L"portrait.png":L"wide.png");
        image(shaped_source,portrait?1u:2u,portrait?2u:1u);
        const auto shaped_icon=saveborne::prepare_steam_icon(cache,shaped_source);
        require(shaped_icon.has_value());
        Microsoft::WRL::ComPtr<IWICImagingFactory> factory;
        Microsoft::WRL::ComPtr<IWICBitmapDecoder> decoder;
        Microsoft::WRL::ComPtr<IWICBitmapFrameDecode> frame;
        Microsoft::WRL::ComPtr<IWICFormatConverter> converter;
        require(SUCCEEDED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&factory))));
        require(SUCCEEDED(factory->CreateDecoderFromFilename(shaped_icon->c_str(),nullptr,GENERIC_READ,WICDecodeMetadataCacheOnLoad,&decoder)));
        require(SUCCEEDED(decoder->GetFrame(0,&frame)) && SUCCEEDED(factory->CreateFormatConverter(&converter)));
        require(SUCCEEDED(converter->Initialize(frame.Get(),GUID_WICPixelFormat32bppBGRA,WICBitmapDitherTypeNone,nullptr,0,WICBitmapPaletteTypeCustom)));
        BYTE corner[4]{},center[4]{};WICRect first{0,0,1,1},middle{128,128,1,1};
        require(SUCCEEDED(converter->CopyPixels(&first,4,4,corner)) && SUCCEEDED(converter->CopyPixels(&middle,4,4,center)));
        require(corner[3]==0 && center[3]==255);
    }
    const auto icon=saveborne::prepare_steam_icon(cache,source);
    require(icon.has_value());
    const auto icon_bytes=read(*icon);
    require(icon_bytes.size()>22 && icon_bytes.substr(0,6)==std::string("\0\0\1\0\1\0",6));
    HICON extracted=nullptr;
    require(ExtractIconExW(icon->c_str(),0,nullptr,&extracted,1)==1 && extracted);
    DestroyIcon(extracted);
    require(saveborne::prepare_steam_icon(cache,source)==icon);
    require(read(source)==original && read(*icon)==icon_bytes);
    {std::ofstream changed(*icon,std::ios::binary|std::ios::trunc);changed<<"foreign cache entry";}
    require(!saveborne::prepare_steam_icon(cache,source));
    require(read(*icon)=="foreign cache entry");
    std::vector<saveborne::SteamArtSource> sources;for(const auto* role:{L"hero",L"portrait",L"wide",L"logo",L"icon"})sources.push_back({role,source});auto result=saveborne::install_steam_artwork(grid,id,sources,allowed,nullptr);require(result.copied==5 && result.failed==0 && result.preserved==0);for(const auto* suffix:{L"_hero.png",L"p.png",L".png",L"_logo.png",L"_icon.png"})require(read(grid/(std::to_wstring(id)+suffix))==original);require(read(grid/(std::to_wstring(id)+L".json")).find("BottomLeft")!=std::string::npos);require(read(source)==original);
    {std::ofstream custom(grid/(std::to_wstring(id)+L"_hero.png"),std::ios::binary|std::ios::trunc);custom<<"synthetic user art; preserve";}result=saveborne::install_steam_artwork(grid,id,sources,allowed,nullptr);require(result.preserved==5 && result.copied==0 && result.failed==0);require(read(grid/(std::to_wstring(id)+L"_hero.png"))=="synthetic user art; preserve");
    const auto invalid=root/L"invalid.png";{std::ofstream output(invalid);output<<"not an image";}result=saveborne::install_steam_artwork(grid,id+1,{{L"hero",invalid}},allowed,nullptr);require(result.failed==1 && !fs::exists(grid/(std::to_wstring(id+1)+L"_hero.png")));const auto linked=root/L"linked.png";fs::create_hard_link(source,linked);result=saveborne::install_steam_artwork(grid,id+1,{{L"hero",linked}},allowed,nullptr);require(result.failed==1);require(read(source)==original);
    result=saveborne::install_steam_artwork(root/L"held",id,sources,denied,nullptr);require(result.failed==5 && !fs::exists(root/L"held"));require(fs::canonical(root)==fs::canonical(fs::temp_directory_path())/root.filename());fs::remove_all(root);std::cout<<"Steam artwork: five roles, user-art preservation, invalid/hard-link refusal and closed-client guard passed; synthetic fixtures only.\n";return 0;
}
int wmain(int argc,wchar_t** argv){try{return work(argc,argv);}catch(...){std::cerr<<"Artwork fixture failed; no private bytes logged.\n";return 1;}}
