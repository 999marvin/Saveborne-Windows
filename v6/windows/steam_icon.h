#pragma once
#include "steam_artwork.h"
#include <bcrypt.h>
#include <optional>

namespace saveborne {
// A persistent image resource for Steam's icon field. Steam creates shell links.
inline std::optional<std::filesystem::path> prepare_steam_icon(
    const std::filesystem::path& cache,const std::filesystem::path& source) noexcept {
    try {
        using Microsoft::WRL::ComPtr;
        PinnedLocalDirectory input_directory;
        steam_art_detail::Handle input;
        if(!input_directory.open(source.parent_path()) ||
           !open_relative_file(input_directory.leaf_handle(),source.filename(),GENERIC_READ,FILE_SHARE_READ,1,nullptr,input.value))return {};
        LARGE_INTEGER size{};
        if(!GetFileSizeEx(input.value,&size) || size.QuadPart<1 || size.QuadPart>8*1024*1024)return {};
        std::vector<std::uint8_t> bytes(static_cast<std::size_t>(size.QuadPart));
        DWORD count=0;
        if(!ReadFile(input.value,bytes.data(),static_cast<DWORD>(bytes.size()),&count,nullptr) || count!=bytes.size())return {};
        if(steam_art_detail::image_extension(bytes).empty())return {};
        std::array<std::uint8_t,32> hash{};
        if(BCryptHash(BCRYPT_SHA256_ALG_HANDLE,nullptr,0,bytes.data(),static_cast<ULONG>(bytes.size()),hash.data(),static_cast<ULONG>(hash.size()))<0)return {};
        std::wstring name;
        for(const auto byte:hash){name+=L"0123456789abcdef"[byte>>4];name+=L"0123456789abcdef"[byte&15];}
        name+=L".ico";
        ComPtr<IWICImagingFactory> factory;
        ComPtr<IWICStream> stream;
        ComPtr<IWICBitmapDecoder> decoder;
        ComPtr<IWICBitmapFrameDecode> frame;
        ComPtr<IWICBitmapScaler> scaler;
        ComPtr<IWICFormatConverter> converter;
        if(FAILED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&factory))) ||
           FAILED(factory->CreateStream(&stream)) ||
           FAILED(stream->InitializeFromMemory(bytes.data(),static_cast<DWORD>(bytes.size()))) ||
           FAILED(factory->CreateDecoderFromStream(stream.Get(),nullptr,WICDecodeMetadataCacheOnLoad,&decoder)) ||
           FAILED(decoder->GetFrame(0,&frame)))return {};
        UINT width=0,height=0;
        if(FAILED(frame->GetSize(&width,&height)) || !width || !height)return {};
        const auto longest=std::max(width,height);
        width=std::max(1u,static_cast<UINT>(static_cast<std::uint64_t>(width)*256/longest));
        height=std::max(1u,static_cast<UINT>(static_cast<std::uint64_t>(height)*256/longest));
        if(FAILED(factory->CreateBitmapScaler(&scaler)) ||
           FAILED(scaler->Initialize(frame.Get(),width,height,WICBitmapInterpolationModeFant)) ||
           FAILED(factory->CreateFormatConverter(&converter)) ||
           FAILED(converter->Initialize(scaler.Get(),GUID_WICPixelFormat32bppBGRA,WICBitmapDitherTypeNone,nullptr,0,WICBitmapPaletteTypeCustom)))return {};
        std::vector<BYTE> pixels(256*256*4,0);
        const auto offset=((256-height)/2*256+(256-width)/2)*4;
        if(FAILED(converter->CopyPixels(nullptr,256*4,static_cast<UINT>(pixels.size()-offset),pixels.data()+offset)))return {};
        ComPtr<IStream> encoded;
        ComPtr<IWICBitmapEncoder> encoder;
        ComPtr<IWICBitmapFrameEncode> output;
        if(FAILED(CreateStreamOnHGlobal(nullptr,TRUE,&encoded)) ||
           FAILED(factory->CreateEncoder(GUID_ContainerFormatPng,nullptr,&encoder)) ||
           FAILED(encoder->Initialize(encoded.Get(),WICBitmapEncoderNoCache)) ||
           FAILED(encoder->CreateNewFrame(&output,nullptr)) || FAILED(output->Initialize(nullptr)) ||
           FAILED(output->SetSize(256,256)))return {};
        auto format=GUID_WICPixelFormat32bppBGRA;
        if(FAILED(output->SetPixelFormat(&format)) || format!=GUID_WICPixelFormat32bppBGRA ||
           FAILED(output->WritePixels(256,256*4,static_cast<UINT>(pixels.size()),pixels.data())) ||
           FAILED(output->Commit()) || FAILED(encoder->Commit()))return {};
        STATSTG stat{};
        LARGE_INTEGER zero{};
        if(FAILED(encoded->Stat(&stat,STATFLAG_NONAME)) || stat.cbSize.QuadPart<1 || stat.cbSize.QuadPart>8*1024*1024 ||
           FAILED(encoded->Seek(zero,STREAM_SEEK_SET,nullptr)))return {};
        const auto png_size=static_cast<std::uint32_t>(stat.cbSize.QuadPart);
        std::vector<std::uint8_t> icon{0,0,1,0,1,0,0,0,0,0,1,0,32,0};
        for(unsigned shift=0;shift<32;shift+=8)icon.push_back(static_cast<std::uint8_t>(png_size>>shift));
        icon.insert(icon.end(),{22,0,0,0});
        icon.resize(22+png_size);
        ULONG read=0;
        if(FAILED(encoded->Read(icon.data()+22,png_size,&read)) || read!=png_size)return {};
        if(ensure_private_profile_directory(cache)!=KeyStatus::ok)return {};
        PinnedLocalDirectory destination;
        if(!destination.open(cache,true))return {};
        const auto existing_matches=[&]{
            steam_art_detail::Handle existing;
            if(!open_relative_file(destination.leaf_handle(),name,GENERIC_READ,FILE_SHARE_READ,1,nullptr,existing.value))return false;
            LARGE_INTEGER length{};
            if(!GetFileSizeEx(existing.value,&length) || length.QuadPart!=static_cast<LONGLONG>(icon.size()))return false;
            std::vector<std::uint8_t> saved(icon.size());
            DWORD copied=0;
            return ReadFile(existing.value,saved.data(),static_cast<DWORD>(saved.size()),&copied,nullptr) &&
                copied==saved.size() && saved==icon;
        };
        if(!existing_matches() && !steam_art_detail::publish_new(destination.leaf_handle(),name,icon) && !existing_matches())return {};
        return cache/name;
    }catch(...){return {};}
}
}
