#pragma once
#include "profile_key.h"
#include <objbase.h>
#include <wincodec.h>
#include <wrl/client.h>
#include <array>
#include <span>
#include <string>
#include <algorithm>
namespace saveborne {
struct SteamArtSource{std::wstring kind;std::filesystem::path path;};
struct SteamArtworkResult{unsigned copied=0,preserved=0,failed=0;};
namespace steam_art_detail {
struct Handle{HANDLE value=INVALID_HANDLE_VALUE;~Handle(){if(value!=INVALID_HANDLE_VALUE)CloseHandle(value);}};
inline bool publish_new(HANDLE directory,const std::filesystem::path& leaf,std::span<const std::uint8_t> bytes){
    GUID id{};wchar_t text[40]{};if(FAILED(CoCreateGuid(&id)) || !StringFromGUID2(id,text,40))return false;Handle staged;if(create_private_staging_file(directory,L"art-"+std::wstring(text)+L".pending",staged.value)!=KeyStatus::ok)return false;
    DWORD written=0;if(!WriteFile(staged.value,bytes.data(),static_cast<DWORD>(bytes.size()),&written,nullptr) || written!=bytes.size() || !FlushFileBuffers(staged.value))return false;LARGE_INTEGER zero{};if(!SetFilePointerEx(staged.value,zero,nullptr,FILE_BEGIN))return false;
    std::array<std::uint8_t,65536> buffer{};std::size_t offset=0;while(offset<bytes.size()){DWORD count=0;const auto expected=static_cast<DWORD>((std::min)(buffer.size(),bytes.size()-offset));if(!ReadFile(staged.value,buffer.data(),expected,&count,nullptr) || count!=expected || !std::equal(buffer.begin(),buffer.begin()+count,bytes.begin()+offset))return false;offset+=count;}
    return rename_relative_no_replace(staged.value,directory,leaf);
}
inline std::wstring image_extension(std::vector<std::uint8_t>& bytes){
    if(bytes.empty() || bytes.size()>8*1024*1024)return {};Microsoft::WRL::ComPtr<IWICImagingFactory> factory;Microsoft::WRL::ComPtr<IWICStream> stream;Microsoft::WRL::ComPtr<IWICBitmapDecoder> decoder;Microsoft::WRL::ComPtr<IWICBitmapFrameDecode> frame;
    if(FAILED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&factory))) || FAILED(factory->CreateStream(&stream)) || FAILED(stream->InitializeFromMemory(bytes.data(),static_cast<DWORD>(bytes.size()))) || FAILED(factory->CreateDecoderFromStream(stream.Get(),nullptr,WICDecodeMetadataCacheOnLoad,&decoder)) || FAILED(decoder->GetFrame(0,&frame)))return {};
    UINT width=0,height=0;GUID format{};if(FAILED(frame->GetSize(&width,&height)) || !width || !height || width>8192 || height>8192 || static_cast<std::uint64_t>(width)*height>32*1024*1024 || FAILED(decoder->GetContainerFormat(&format)))return {};return format==GUID_ContainerFormatPng?L"png":format==GUID_ContainerFormatJpeg?L"jpg":L"";
}
}
// Caller holds the selected account's config/file leases, and supplies a fresh
// Steam-closed check between assets. All writes are create-only; originals stay.
inline SteamArtworkResult install_steam_artwork(const std::filesystem::path& grid,std::uint32_t app_id,const std::vector<SteamArtSource>& sources,bool(*allowed)(void*),void* context)noexcept{
    SteamArtworkResult result;
    try{
        if(!app_id || sources.size()>5 || !allowed || !allowed(context)){result.failed=static_cast<unsigned>(sources.size());return result;}
        const auto attributes=GetFileAttributesW(grid.c_str());if(attributes==INVALID_FILE_ATTRIBUTES){const auto error=GetLastError();if((error!=ERROR_FILE_NOT_FOUND && error!=ERROR_PATH_NOT_FOUND) || ensure_private_profile_directory(grid)!=KeyStatus::ok){result.failed=static_cast<unsigned>(sources.size());return result;}}
        PinnedLocalDirectory directory;if(!directory.open(grid,true)){result.failed=static_cast<unsigned>(sources.size());return result;}const auto prefix=std::to_wstring(app_id);
        for(const auto& source:sources){
            if(!allowed(context)){++result.failed;continue;}
            const auto suffix=source.kind==L"hero"?L"_hero":source.kind==L"portrait"?L"p":source.kind==L"wide"?L"":source.kind==L"logo"?L"_logo":source.kind==L"icon"?L"_icon":nullptr;if(!suffix){++result.failed;continue;}const auto stem=prefix+suffix;bool present=false;
            for(const auto* extension:{L".png",L".jpg",L".jpeg",L".webp",L".ico"})if(GetFileAttributesW((grid/(stem+extension)).c_str())!=INVALID_FILE_ATTRIBUTES){present=true;break;}if(present){++result.preserved;continue;}
            PinnedLocalDirectory input_directory;steam_art_detail::Handle input;if(!input_directory.open(source.path.parent_path()) || !open_relative_file(input_directory.leaf_handle(),source.path.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,input.value)){++result.failed;continue;}LARGE_INTEGER size{};if(!GetFileSizeEx(input.value,&size) || size.QuadPart<1 || size.QuadPart>8*1024*1024){++result.failed;continue;}std::vector<std::uint8_t> bytes(static_cast<std::size_t>(size.QuadPart));DWORD count=0;if(!ReadFile(input.value,bytes.data(),static_cast<DWORD>(bytes.size()),&count,nullptr) || count!=bytes.size()){++result.failed;continue;}
            const auto extension=steam_art_detail::image_extension(bytes);if(extension.empty()){++result.failed;continue;}
            if(!allowed(context) || !steam_art_detail::publish_new(directory.leaf_handle(),stem+L"."+extension,bytes)){++result.failed;continue;}++result.copied;
            if(source.kind==L"logo" && GetFileAttributesW((grid/(prefix+L".json")).c_str())==INVALID_FILE_ATTRIBUTES){const std::string position=R"({"nVersion":1,"logoPosition":{"pinnedPosition":"BottomLeft","nWidthPct":50,"nHeightPct":50}})";if(!steam_art_detail::publish_new(directory.leaf_handle(),prefix+L".json",{reinterpret_cast<const std::uint8_t*>(position.data()),position.size()}))++result.failed;}
        }
    }catch(...){++result.failed;}return result;
}
}
