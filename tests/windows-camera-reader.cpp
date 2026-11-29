#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <wrl.h>

#include <array>
#include <chrono>
#include <cstring>
#include <iostream>
#include <thread>
#include <vector>

using Microsoft::WRL::ComPtr;
using namespace std::chrono_literals;

namespace {
constexpr GUID slot_four{0x38bbb7f1, 0x2418, 0x4e01, {0x91, 0x51, 0xc2, 0x73, 0x63, 0x10, 0x89, 4}};
constexpr wchar_t name[] = L"\\\\.\\pipe\\Camora.VirtualCamera.38bbb7f1.4";
constexpr UINT32 test_width = 640;
constexpr UINT32 test_height = 360;
constexpr UINT32 test_fps = 60;
constexpr DWORD frame_size = test_width * test_height * 3 / 2;
constexpr BYTE expected = 78;

struct FrameHeader {
    UINT32 magic;
    UINT32 width;
    UINT32 height;
    UINT32 fps;
};
constexpr FrameHeader test_header{0x31465643u, test_width, test_height, test_fps};

#define CHECK(expression) do { const auto result = (expression); if (FAILED(result)) { \
    std::cerr << #expression << " returned 0x" << std::hex << result << "\n"; return 1; \
} } while (false)

int read_frames(HMODULE library) {
    const HANDLE pipe = CreateNamedPipeW(name, PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1, frame_size + sizeof(FrameHeader), 0, 0, nullptr);
    if (pipe == INVALID_HANDLE_VALUE) return 1;

    std::jthread writer([&](std::stop_token stop) {
        std::vector<BYTE> payload(sizeof(FrameHeader) + frame_size, expected);
        std::memcpy(payload.data(), &test_header, sizeof(FrameHeader));
        while (!stop.stop_requested()) {
            if (!ConnectNamedPipe(pipe, nullptr)) {
                const DWORD err = GetLastError();
                if (err != ERROR_PIPE_CONNECTED) {
                    std::this_thread::sleep_for(1ms);
                    continue;
                }
            }
            DWORD offset = 0;
            while (!stop.stop_requested()) {
                if (offset < payload.size()) {
                    DWORD count = 0;
                    if (!WriteFile(pipe, payload.data() + offset,
                                   static_cast<DWORD>(payload.size() - offset), &count, nullptr)) {
                        if (GetLastError() == ERROR_NO_DATA || GetLastError() == ERROR_PIPE_NOT_CONNECTED) {
                            std::this_thread::sleep_for(1ms);
                            continue;
                        }
                        break;
                    }
                    offset += count;
                } else {
                    // Probe once or wait for client disconnect; probe a zero-byte write to detect close.
                    DWORD count = 0;
                    if (!WriteFile(pipe, payload.data(), 0, &count, nullptr)) {
                        break;
                    }
                    std::this_thread::sleep_for(2ms);
                }
            }
            DisconnectNamedPipe(pipe);
        }
    });

    using GetFactory = HRESULT (WINAPI*)(REFCLSID, REFIID, void**);
    const auto symbol = GetProcAddress(library, "DllGetClassObject");
    if (!symbol) return 1;
    GetFactory factory_entry{};
    std::memcpy(&factory_entry, &symbol, sizeof(factory_entry));
    ComPtr<IClassFactory> factory;
    CHECK(factory_entry(slot_four, IID_PPV_ARGS(&factory)));
    ComPtr<IMFActivate> activate;
    CHECK(factory->CreateInstance(nullptr, IID_PPV_ARGS(&activate)));
    ComPtr<IMFMediaSource> source;
    CHECK(activate->ActivateObject(IID_PPV_ARGS(&source)));
    ComPtr<IMFSourceReader> reader;
    CHECK(MFCreateSourceReaderFromMediaSource(source.Get(), nullptr, &reader));

    ComPtr<IMFMediaType> media_type;
    CHECK(reader->GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), &media_type));
    UINT32 actual_width = 0, actual_height = 0;
    CHECK(MFGetAttributeSize(media_type.Get(), MF_MT_FRAME_SIZE, &actual_width, &actual_height));
    if (actual_width != test_width || actual_height != test_height) {
        std::cerr << "Expected " << test_width << "x" << test_height << ", got "
                  << actual_width << "x" << actual_height << "\n";
        reader.Reset();
        activate->ShutdownObject();
        writer.request_stop();
        writer.join();
        CloseHandle(pipe);
        return 1;
    }

    bool received = false;
    for (int i = 0; i < 20; ++i) {
        DWORD stream_index = 0, flags = 0;
        LONGLONG timestamp = 0;
        ComPtr<IMFSample> sample;
        const HRESULT result = reader->ReadSample(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), 0,
            &stream_index, &flags, &timestamp, &sample);
        if (FAILED(result)) {
            std::cerr << "ReadSample returned 0x" << std::hex << result << "\n";
            break;
        }
        ComPtr<IMFMediaBuffer> buffer;
        if (!sample || FAILED(sample->GetBufferByIndex(0, &buffer))) continue;
        BYTE* bytes = nullptr;
        DWORD length = 0;
        if (FAILED(buffer->Lock(&bytes, nullptr, &length))) continue;
        received = length == frame_size && bytes[0] == expected && bytes[frame_size - 1] == expected;
        buffer->Unlock();
        if (received) break;
    }
    reader.Reset();
    activate->ShutdownObject();
    writer.request_stop();
    writer.join();
    CloseHandle(pipe);
    if (!received) {
        std::cerr << "Media Foundation did not receive the expected NV12 frame\n";
        return 1;
    }
    std::cout << "Media Foundation received a " << test_width << "x" << test_height
              << " NV12 frame through the Camora camera provider.\n";
    return 0;
}
}

int wmain(int argc, wchar_t** argv) {
    if (argc != 2) return 1;
    CHECK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    CHECK(MFStartup(MF_VERSION));
    const HMODULE library = LoadLibraryW(argv[1]);
    const int result = library ? read_frames(library) : 1;
    if (library) FreeLibrary(library);
    MFShutdown();
    CoUninitialize();
    return result;
}
