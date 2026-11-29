#define NOMINMAX
#include <windows.h>
#include <dshow.h>
#include <ks.h>
#include <ksmedia.h>
#include <ksproxy.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfvirtualcamera.h>
#include <wrl.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <mutex>
#include <new>
#include <thread>
#include <vector>

using Microsoft::WRL::ChainInterfaces;
using Microsoft::WRL::ClassicCom;
using Microsoft::WRL::ComPtr;
using Microsoft::WRL::FtmBase;
using Microsoft::WRL::Make;
using Microsoft::WRL::RuntimeClass;
using Microsoft::WRL::RuntimeClassFlags;

namespace {
constexpr UINT32 default_width = 1280;
constexpr UINT32 default_height = 720;
constexpr UINT32 default_fps = 30;
constexpr UINT32 header_magic = 0x31465643; // 'C','V','F','1'
constexpr int slots = 4;
constexpr GUID base_clsid{0x38bbb7f1, 0x2418, 0x4e01, {0x91, 0x51, 0xc2, 0x73, 0x63, 0x10, 0x89, 0}};
constexpr wchar_t pipe_prefix[] = L"\\\\.\\pipe\\Camora.VirtualCamera.38bbb7f1.";

struct FrameHeader {
    UINT32 magic;
    UINT32 width;
    UINT32 height;
    UINT32 fps;
};
static_assert(sizeof(FrameHeader) == 16);

#define RETURN_IF_FAILED(expression) do { const HRESULT result = (expression); if (FAILED(result)) return result; } while (false)

GUID camera_clsid(int slot) {
    GUID clsid = base_clsid;
    clsid.Data4[7] = static_cast<unsigned char>(slot);
    return clsid;
}

bool valid_format(UINT32 width, UINT32 height, UINT32 fps) {
    return width >= 16 && width <= 7680 && (width % 2) == 0 &&
           height >= 16 && height <= 4320 && (height % 2) == 0 &&
           fps >= 1 && fps <= 120;
}

void black(std::vector<BYTE>& frame, DWORD luma_size) {
    if (frame.size() < luma_size) return;
    std::fill_n(frame.begin(), luma_size, BYTE{16});
    std::fill(frame.begin() + luma_size, frame.end(), BYTE{128});
}

class FrameReader {
    HANDLE pipe_ = INVALID_HANDLE_VALUE;
    std::array<wchar_t, std::size(pipe_prefix) + 1> name_{};
    UINT32 width_ = default_width;
    UINT32 height_ = default_height;
    UINT32 fps_ = default_fps;
    DWORD luma_size_ = default_width * default_height;
    DWORD frame_size_ = luma_size_ * 3 / 2;
    std::vector<BYTE> next_;
    std::vector<BYTE> latest_;
    std::array<BYTE, sizeof(FrameHeader)> header_buf_{};
    DWORD header_filled_ = 0;
    DWORD filled_ = 0;
    std::chrono::steady_clock::time_point last_frame_{};

    HANDLE open_pipe(bool retry_busy) const {
        HANDLE handle = CreateFileW(name_.data(), GENERIC_READ, 0, nullptr, OPEN_EXISTING,
                                    SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, nullptr);
        if (handle == INVALID_HANDLE_VALUE && retry_busy && GetLastError() == ERROR_PIPE_BUSY) {
            if (WaitNamedPipeW(name_.data(), 50)) {
                handle = CreateFileW(name_.data(), GENERIC_READ, 0, nullptr, OPEN_EXISTING,
                                     SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, nullptr);
            }
        }
        return handle;
    }

public:
    FrameReader() = default;
    ~FrameReader() { disconnect(); }

    void setup(int slot) { swprintf_s(name_.data(), name_.size(), L"%ls%d", pipe_prefix, slot); }

    void probe_format(UINT32& width, UINT32& height, UINT32& fps) const {
        width = default_width;
        height = default_height;
        fps = default_fps;
        const HANDLE probe = open_pipe(true);
        if (probe == INVALID_HANDLE_VALUE) return;

        std::array<BYTE, sizeof(FrameHeader)> bytes{};
        DWORD received = 0;
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(200);
        while (received < sizeof(FrameHeader) && std::chrono::steady_clock::now() < deadline) {
            DWORD available = 0;
            if (!PeekNamedPipe(probe, nullptr, 0, nullptr, &available, nullptr)) break;
            if (!available) {
                std::this_thread::sleep_for(std::chrono::milliseconds(2));
                continue;
            }
            DWORD count = 0;
            const DWORD want = std::min(available, static_cast<DWORD>(sizeof(FrameHeader)) - received);
            if (!ReadFile(probe, bytes.data() + received, want, &count, nullptr) || !count) break;
            received += count;
        }
        CloseHandle(probe);

        if (received == sizeof(FrameHeader)) {
            FrameHeader header{};
            std::memcpy(&header, bytes.data(), sizeof(header));
            if (header.magic == header_magic && valid_format(header.width, header.height, header.fps)) {
                width = header.width;
                height = header.height;
                fps = header.fps;
            }
        }
    }

    void configure(UINT32 width, UINT32 height, UINT32 fps) {
        width_ = width;
        height_ = height;
        fps_ = fps;
        luma_size_ = width_ * height_;
        frame_size_ = luma_size_ * 3 / 2;
        next_.assign(frame_size_, 0);
        latest_.resize(frame_size_);
        black(latest_, luma_size_);
    }

    void disconnect() {
        if (pipe_ != INVALID_HANDLE_VALUE) {
            CloseHandle(pipe_);
            pipe_ = INVALID_HANDLE_VALUE;
        }
        header_filled_ = 0;
        filled_ = 0;
        black(latest_, luma_size_);
    }

    const BYTE* latest() {
        using namespace std::chrono;
        if (pipe_ == INVALID_HANDLE_VALUE) {
            pipe_ = open_pipe(false);
            if (pipe_ != INVALID_HANDLE_VALUE) {
                header_filled_ = 0;
                filled_ = 0;
            }
        }
        if (pipe_ != INVALID_HANDLE_VALUE) {
            const auto budget = std::clamp<int>(static_cast<int>(500 / fps_), 4, 15);
            const auto deadline = steady_clock::now() + milliseconds(budget);
            do {
                DWORD available = 0;
                if (!PeekNamedPipe(pipe_, nullptr, 0, nullptr, &available, nullptr)) {
                    disconnect();
                    break;
                }
                if (!available) {
                    if ((header_filled_ == 0 || header_filled_ == sizeof(FrameHeader)) && filled_ == 0) break;
                    std::this_thread::sleep_for(milliseconds(1));
                    continue;
                }
                if (header_filled_ < sizeof(FrameHeader)) {
                    DWORD count = 0;
                    const DWORD want = std::min(available, static_cast<DWORD>(sizeof(FrameHeader)) - header_filled_);
                    if (!ReadFile(pipe_, header_buf_.data() + header_filled_, want, &count, nullptr) || !count) {
                        disconnect();
                        break;
                    }
                    header_filled_ += count;
                    if (header_filled_ == sizeof(FrameHeader)) {
                        FrameHeader header{};
                        std::memcpy(&header, header_buf_.data(), sizeof(header));
                        if (header.magic != header_magic || header.width != width_ ||
                            header.height != height_ || header.fps != fps_) {
                            disconnect();
                            break;
                        }
                    }
                    continue;
                }
                DWORD count = 0;
                if (!ReadFile(pipe_, next_.data() + filled_,
                              std::min(available, frame_size_ - filled_), &count, nullptr) || !count) {
                    disconnect();
                    break;
                }
                filled_ += count;
                if (filled_ == frame_size_) {
                    latest_.swap(next_);
                    filled_ = 0;
                    last_frame_ = steady_clock::now();
                    break;
                }
            } while (steady_clock::now() < deadline);
        }
        if (steady_clock::now() - last_frame_ > seconds(2)) black(latest_, luma_size_);
        return latest_.data();
    }
};

class Stream final : public RuntimeClass<RuntimeClassFlags<ClassicCom>,
    ChainInterfaces<IMFMediaStream2, IMFMediaStream, IMFMediaEventGenerator>, FtmBase> {
    ComPtr<IMFMediaEventQueue> events_;
    ComPtr<IMFStreamDescriptor> descriptor_;
    ComPtr<IMFMediaSource> parent_;
    FrameReader input_;
    std::mutex mutex_;
    bool shutdown_ = false;
    MF_STREAM_STATE state_ = MF_STREAM_STATE_STOPPED;
    UINT32 width_ = default_width;
    UINT32 height_ = default_height;
    UINT32 fps_ = default_fps;
    DWORD frame_size_ = default_width * default_height * 3 / 2;
    LONGLONG sample_duration_ = 10'000'000 / default_fps;
    std::chrono::steady_clock::time_point next_frame_{};
    LONGLONG last_sample_ = 0;

public:
    HRESULT initialize(int slot) {
        input_.setup(slot);
        input_.probe_format(width_, height_, fps_);
        frame_size_ = width_ * height_ * 3 / 2;
        sample_duration_ = 10'000'000 / fps_;
        input_.configure(width_, height_, fps_);
        RETURN_IF_FAILED(MFCreateEventQueue(&events_));
        ComPtr<IMFMediaType> type;
        RETURN_IF_FAILED(MFCreateMediaType(&type));
        RETURN_IF_FAILED(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
        RETURN_IF_FAILED(type->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12));
        RETURN_IF_FAILED(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, width_, height_));
        RETURN_IF_FAILED(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps_, 1));
        RETURN_IF_FAILED(MFSetAttributeRatio(type.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1));
        RETURN_IF_FAILED(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
        RETURN_IF_FAILED(type->SetUINT32(MF_MT_ALL_SAMPLES_INDEPENDENT, TRUE));
        RETURN_IF_FAILED(type->SetUINT32(MF_MT_FIXED_SIZE_SAMPLES, TRUE));
        RETURN_IF_FAILED(type->SetUINT32(MF_MT_SAMPLE_SIZE, frame_size_));
        RETURN_IF_FAILED(type->SetUINT32(MF_MT_DEFAULT_STRIDE, width_));
        IMFMediaType* formats[] = {type.Get()};
        RETURN_IF_FAILED(MFCreateStreamDescriptor(0, 1, formats, &descriptor_));
        RETURN_IF_FAILED(descriptor_->SetUINT32(MF_DEVICESTREAM_STREAM_ID, 0));
        RETURN_IF_FAILED(descriptor_->SetGUID(MF_DEVICESTREAM_STREAM_CATEGORY, PINNAME_VIDEO_CAPTURE));
        RETURN_IF_FAILED(descriptor_->SetUINT32(MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, 1));
        RETURN_IF_FAILED(descriptor_->SetUINT32(MF_DEVICESTREAM_FRAMESERVER_SHARED, TRUE));
        ComPtr<IMFMediaTypeHandler> handler;
        RETURN_IF_FAILED(descriptor_->GetMediaTypeHandler(&handler));
        RETURN_IF_FAILED(handler->SetCurrentMediaType(type.Get()));
        return S_OK;
    }

    void set_parent(IMFMediaSource* parent) { parent_ = parent; }

    HRESULT start(LONGLONG now) {
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        state_ = MF_STREAM_STATE_RUNNING;
        next_frame_ = std::chrono::steady_clock::now();
        last_sample_ = now - sample_duration_;
        PROPVARIANT start{};
        start.vt = VT_I8;
        start.hVal.QuadPart = now;
        return events_->QueueEventParamVar(MEStreamStarted, GUID_NULL, S_OK, &start);
    }

    HRESULT stop() {
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        state_ = MF_STREAM_STATE_STOPPED;
        input_.disconnect();
        return events_->QueueEventParamVar(MEStreamStopped, GUID_NULL, S_OK, nullptr);
    }

    void shutdown() {
        std::scoped_lock lock(mutex_);
        shutdown_ = true;
        input_.disconnect();
        if (events_) events_->Shutdown();
        parent_.Reset();
    }

    STDMETHODIMP GetEvent(DWORD flags, IMFMediaEvent** event) override {
        return events_->GetEvent(flags, event);
    }
    STDMETHODIMP BeginGetEvent(IMFAsyncCallback* callback, IUnknown* state) override {
        return events_->BeginGetEvent(callback, state);
    }
    STDMETHODIMP EndGetEvent(IMFAsyncResult* result, IMFMediaEvent** event) override {
        return events_->EndGetEvent(result, event);
    }
    STDMETHODIMP QueueEvent(MediaEventType type, REFGUID extended, HRESULT status, const PROPVARIANT* event_value) override {
        return events_->QueueEventParamVar(type, extended, status, event_value);
    }
    STDMETHODIMP GetMediaSource(IMFMediaSource** source) override {
        std::scoped_lock lock(mutex_);
        return shutdown_ ? MF_E_SHUTDOWN : parent_.CopyTo(source);
    }
    STDMETHODIMP GetStreamDescriptor(IMFStreamDescriptor** descriptor) override {
        return descriptor_.CopyTo(descriptor);
    }
    STDMETHODIMP SetStreamState(MF_STREAM_STATE state) override {
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        if (state != MF_STREAM_STATE_RUNNING && state != MF_STREAM_STATE_STOPPED && state != MF_STREAM_STATE_PAUSED) return E_INVALIDARG;
        state_ = state;
        return S_OK;
    }
    STDMETHODIMP GetStreamState(MF_STREAM_STATE* state) override {
        if (!state) return E_POINTER;
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        *state = state_;
        return S_OK;
    }

    STDMETHODIMP RequestSample(IUnknown* token) override {
        using namespace std::chrono;
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        if (state_ != MF_STREAM_STATE_RUNNING) return MF_E_INVALIDREQUEST;
        std::this_thread::sleep_until(next_frame_);
        next_frame_ = steady_clock::now() + nanoseconds(1'000'000'000 / fps_);
        ComPtr<IMFMediaBuffer> buffer;
        RETURN_IF_FAILED(MFCreate2DMediaBuffer(width_, height_, MFVideoFormat_NV12.Data1, FALSE, &buffer));
        ComPtr<IMF2DBuffer> pixels;
        RETURN_IF_FAILED(buffer.As(&pixels));
        RETURN_IF_FAILED(pixels->ContiguousCopyFrom(input_.latest(), frame_size_));
        RETURN_IF_FAILED(buffer->SetCurrentLength(frame_size_));

        ComPtr<IMFSample> sample;
        RETURN_IF_FAILED(MFCreateSample(&sample));
        RETURN_IF_FAILED(sample->AddBuffer(buffer.Get()));
        last_sample_ = std::max(MFGetSystemTime(), last_sample_ + sample_duration_);
        RETURN_IF_FAILED(sample->SetSampleTime(last_sample_));
        RETURN_IF_FAILED(sample->SetSampleDuration(sample_duration_));
        if (token) RETURN_IF_FAILED(sample->SetUnknown(MFSampleExtension_Token, token));
        return events_->QueueEventParamUnk(MEMediaSample, GUID_NULL, S_OK, sample.Get());
    }
};

class Source final : public RuntimeClass<RuntimeClassFlags<ClassicCom>,
    ChainInterfaces<IMFMediaSourceEx, IMFMediaSource, IMFMediaEventGenerator>, IMFGetService, IKsControl, FtmBase> {
    ComPtr<IMFMediaEventQueue> events_;
    ComPtr<IMFAttributes> attributes_;
    ComPtr<IMFPresentationDescriptor> descriptor_;
    ComPtr<Stream> stream_;
    std::mutex mutex_;
    bool shutdown_ = false;
    bool announced_ = false;

public:
    HRESULT initialize(int slot) {
        RETURN_IF_FAILED(MFCreateEventQueue(&events_));
        RETURN_IF_FAILED(MFCreateAttributes(&attributes_, 1));
        RETURN_IF_FAILED(attributes_->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID));
        stream_ = Make<Stream>();
        if (!stream_) return E_OUTOFMEMORY;
        RETURN_IF_FAILED(stream_->initialize(slot));
        ComPtr<IMFStreamDescriptor> stream_descriptor;
        RETURN_IF_FAILED(stream_->GetStreamDescriptor(&stream_descriptor));
        IMFStreamDescriptor* descriptors[] = {stream_descriptor.Get()};
        RETURN_IF_FAILED(MFCreatePresentationDescriptor(1, descriptors, &descriptor_));
        RETURN_IF_FAILED(descriptor_->SelectStream(0));
        stream_->set_parent(this);
        return S_OK;
    }

    STDMETHODIMP GetEvent(DWORD flags, IMFMediaEvent** event) override { return events_->GetEvent(flags, event); }
    STDMETHODIMP BeginGetEvent(IMFAsyncCallback* callback, IUnknown* state) override { return events_->BeginGetEvent(callback, state); }
    STDMETHODIMP EndGetEvent(IMFAsyncResult* result, IMFMediaEvent** event) override { return events_->EndGetEvent(result, event); }
    STDMETHODIMP QueueEvent(MediaEventType type, REFGUID extended, HRESULT status, const PROPVARIANT* event_value) override {
        return events_->QueueEventParamVar(type, extended, status, event_value);
    }
    STDMETHODIMP GetCharacteristics(DWORD* characteristics) override {
        if (!characteristics) return E_POINTER;
        *characteristics = MFMEDIASOURCE_IS_LIVE;
        return S_OK;
    }
    STDMETHODIMP CreatePresentationDescriptor(IMFPresentationDescriptor** descriptor) override {
        std::scoped_lock lock(mutex_);
        return shutdown_ ? MF_E_SHUTDOWN : descriptor_->Clone(descriptor);
    }
    STDMETHODIMP Start(IMFPresentationDescriptor* descriptor, const GUID* format, const PROPVARIANT* position) override {
        if (!descriptor || !position) return E_POINTER;
        if (format && *format != GUID_NULL) return MF_E_UNSUPPORTED_TIME_FORMAT;
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        BOOL selected = FALSE;
        ComPtr<IMFStreamDescriptor> requested;
        RETURN_IF_FAILED(descriptor->GetStreamDescriptorByIndex(0, &selected, &requested));
        if (!selected) return MF_E_INVALIDREQUEST;
        RETURN_IF_FAILED(events_->QueueEventParamUnk(announced_ ? MEUpdatedStream : MENewStream, GUID_NULL, S_OK, static_cast<IMFMediaStream*>(stream_.Get())));
        announced_ = true;
        const auto now = MFGetSystemTime();
        RETURN_IF_FAILED(stream_->start(now));
        PROPVARIANT start{};
        start.vt = VT_I8;
        start.hVal.QuadPart = now;
        return events_->QueueEventParamVar(MESourceStarted, GUID_NULL, S_OK, &start);
    }
    STDMETHODIMP Stop() override {
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        RETURN_IF_FAILED(stream_->stop());
        return events_->QueueEventParamVar(MESourceStopped, GUID_NULL, S_OK, nullptr);
    }
    STDMETHODIMP Pause() override { return MF_E_INVALID_STATE_TRANSITION; }
    STDMETHODIMP Shutdown() override {
        std::scoped_lock lock(mutex_);
        if (shutdown_) return MF_E_SHUTDOWN;
        shutdown_ = true;
        stream_->shutdown();
        return events_->Shutdown();
    }
    STDMETHODIMP GetSourceAttributes(IMFAttributes** attributes) override { return attributes_.CopyTo(attributes); }
    STDMETHODIMP GetStreamAttributes(DWORD id, IMFAttributes** attributes) override {
        if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
        ComPtr<IMFStreamDescriptor> descriptor;
        RETURN_IF_FAILED(stream_->GetStreamDescriptor(&descriptor));
        return descriptor.CopyTo(attributes);
    }
    STDMETHODIMP SetD3DManager(IUnknown*) override { return S_OK; }
    STDMETHODIMP GetService(REFGUID, REFIID, void** object) override {
        if (!object) return E_POINTER;
        *object = nullptr;
        return MF_E_UNSUPPORTED_SERVICE;
    }
    STDMETHODIMP KsProperty(PKSPROPERTY, ULONG, void*, ULONG, ULONG* bytes) override { return unsupported_control(bytes); }
    STDMETHODIMP KsMethod(PKSMETHOD, ULONG, void*, ULONG, ULONG* bytes) override { return unsupported_control(bytes); }
    STDMETHODIMP KsEvent(PKSEVENT, ULONG, void*, ULONG, ULONG* bytes) override { return unsupported_control(bytes); }

private:
    static HRESULT unsupported_control(ULONG* bytes) {
        if (bytes) *bytes = 0;
        return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
    }
};

class Activate final : public RuntimeClass<RuntimeClassFlags<ClassicCom>,
    ChainInterfaces<IMFActivate, IMFAttributes>, FtmBase> {
    ComPtr<IMFAttributes> attributes_;
    ComPtr<Source> source_;
    std::mutex mutex_;
    int slot_ = 0;

public:
    ~Activate() { if (source_) source_->Shutdown(); }

    HRESULT initialize(int slot) {
        slot_ = slot;
        return MFCreateAttributes(&attributes_, 8);
    }

    STDMETHODIMP ActivateObject(REFIID iid, void** object) override {
        std::scoped_lock lock(mutex_);
        if (!source_) {
            auto source = Make<Source>();
            if (!source) return E_OUTOFMEMORY;
            RETURN_IF_FAILED(source->initialize(slot_));
            source_ = std::move(source);
        }
        return source_.CopyTo(iid, object);
    }
    STDMETHODIMP ShutdownObject() override {
        std::scoped_lock lock(mutex_);
        if (source_) source_->Shutdown();
        source_.Reset();
        return S_OK;
    }
    STDMETHODIMP DetachObject() override {
        std::scoped_lock lock(mutex_);
        source_.Reset();
        return S_OK;
    }

#define CAMORA_ATTRIBUTE(name, args, values) STDMETHODIMP name args override { return attributes_->name values; }
    CAMORA_ATTRIBUTE(GetItem, (REFGUID k, PROPVARIANT* v), (k, v))
    CAMORA_ATTRIBUTE(GetItemType, (REFGUID k, MF_ATTRIBUTE_TYPE* t), (k, t))
    CAMORA_ATTRIBUTE(CompareItem, (REFGUID k, REFPROPVARIANT v, BOOL* r), (k, v, r))
    CAMORA_ATTRIBUTE(Compare, (IMFAttributes* a, MF_ATTRIBUTES_MATCH_TYPE t, BOOL* r), (a, t, r))
    CAMORA_ATTRIBUTE(GetUINT32, (REFGUID k, UINT32* v), (k, v))
    CAMORA_ATTRIBUTE(GetUINT64, (REFGUID k, UINT64* v), (k, v))
    CAMORA_ATTRIBUTE(GetDouble, (REFGUID k, double* v), (k, v))
    CAMORA_ATTRIBUTE(GetGUID, (REFGUID k, GUID* v), (k, v))
    CAMORA_ATTRIBUTE(GetStringLength, (REFGUID k, UINT32* n), (k, n))
    CAMORA_ATTRIBUTE(GetString, (REFGUID k, LPWSTR v, UINT32 n, UINT32* m), (k, v, n, m))
    CAMORA_ATTRIBUTE(GetAllocatedString, (REFGUID k, LPWSTR* v, UINT32* n), (k, v, n))
    CAMORA_ATTRIBUTE(GetBlobSize, (REFGUID k, UINT32* n), (k, n))
    CAMORA_ATTRIBUTE(GetBlob, (REFGUID k, UINT8* v, UINT32 n, UINT32* m), (k, v, n, m))
    CAMORA_ATTRIBUTE(GetAllocatedBlob, (REFGUID k, UINT8** v, UINT32* n), (k, v, n))
    CAMORA_ATTRIBUTE(GetUnknown, (REFGUID k, REFIID i, void** v), (k, i, v))
    CAMORA_ATTRIBUTE(SetItem, (REFGUID k, REFPROPVARIANT v), (k, v))
    CAMORA_ATTRIBUTE(DeleteItem, (REFGUID k), (k))
    CAMORA_ATTRIBUTE(DeleteAllItems, (), ())
    CAMORA_ATTRIBUTE(SetUINT32, (REFGUID k, UINT32 v), (k, v))
    CAMORA_ATTRIBUTE(SetUINT64, (REFGUID k, UINT64 v), (k, v))
    CAMORA_ATTRIBUTE(SetDouble, (REFGUID k, double v), (k, v))
    CAMORA_ATTRIBUTE(SetGUID, (REFGUID k, REFGUID v), (k, v))
    CAMORA_ATTRIBUTE(SetString, (REFGUID k, LPCWSTR v), (k, v))
    CAMORA_ATTRIBUTE(SetBlob, (REFGUID k, const UINT8* v, UINT32 n), (k, v, n))
    CAMORA_ATTRIBUTE(SetUnknown, (REFGUID k, IUnknown* v), (k, v))
    CAMORA_ATTRIBUTE(LockStore, (), ())
    CAMORA_ATTRIBUTE(UnlockStore, (), ())
    CAMORA_ATTRIBUTE(GetCount, (UINT32* n), (n))
    CAMORA_ATTRIBUTE(GetItemByIndex, (UINT32 n, GUID* k, PROPVARIANT* v), (n, k, v))
    CAMORA_ATTRIBUTE(CopyAllItems, (IMFAttributes* a), (a))
#undef CAMORA_ATTRIBUTE
};

class Factory final : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IClassFactory> {
    int slot_;

public:
    explicit Factory(int slot) : slot_(slot) {}
    STDMETHODIMP CreateInstance(IUnknown* outer, REFIID iid, void** object) override {
        if (!object) return E_POINTER;
        *object = nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        auto activate = Make<Activate>();
        if (!activate) return E_OUTOFMEMORY;
        RETURN_IF_FAILED(activate->initialize(slot_));
        return activate.CopyTo(iid, object);
    }
    STDMETHODIMP LockServer(BOOL) override { return S_OK; }
};

using CreateCamera = decltype(&MFCreateVirtualCamera);

struct Registration {
    HMODULE sensor;
    IMFVirtualCamera* camera;
};

} // namespace

STDAPI DllGetClassObject(REFCLSID clsid, REFIID iid, void** object) {
    if (!object) return E_POINTER;
    *object = nullptr;
    for (int slot = 1; slot <= slots; ++slot) {
        if (clsid != camera_clsid(slot)) continue;
        auto factory = Make<Factory>(slot);
        return factory ? factory.CopyTo(iid, object) : E_OUTOFMEMORY;
    }
    return CLASS_E_CLASSNOTAVAILABLE;
}

STDAPI DllCanUnloadNow() { return S_FALSE; }

// The caller starts and stops the registration on the same dedicated MTA thread.
extern "C" HRESULT WINAPI CamoraStartVirtualCamera(int slot, LPCWSTR name, void** camera) {
    if (!camera || !name) return E_POINTER;
    *camera = nullptr;
    if (slot < 1 || slot > slots) return E_INVALIDARG;
    const HMODULE sensor = LoadLibraryExW(L"mfsensorgroup.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!sensor) return HRESULT_FROM_WIN32(GetLastError());
    const auto address = GetProcAddress(sensor, "MFCreateVirtualCamera");
    if (!address) {
        FreeLibrary(sensor);
        return HRESULT_FROM_WIN32(ERROR_PROC_NOT_FOUND);
    }
    CreateCamera create = nullptr;
    static_assert(sizeof(create) == sizeof(address));
    std::memcpy(&create, &address, sizeof(create));
    const HRESULT initialized = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    if (FAILED(initialized)) {
        FreeLibrary(sensor);
        return initialized;
    }
    const HRESULT started = MFStartup(MF_VERSION);
    if (FAILED(started)) {
        CoUninitialize();
        FreeLibrary(sensor);
        return started;
    }
    wchar_t clsid[40]{};
    StringFromGUID2(camera_clsid(slot), clsid, static_cast<int>(std::size(clsid)));
    ComPtr<IMFVirtualCamera> instance;
    HRESULT result = create(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_Session,
                            MFVirtualCameraAccess_CurrentUser, name, clsid, nullptr, 0, &instance);
    if (SUCCEEDED(result)) result = instance->Start(nullptr);
    if (SUCCEEDED(result)) {
        auto registration = new (std::nothrow) Registration{sensor, instance.Get()};
        if (registration) {
            instance.Detach();
            *camera = registration;
            return S_OK;
        }
        result = E_OUTOFMEMORY;
    }
    if (FAILED(result)) {
        if (instance) instance->Shutdown();
        instance.Reset();
        MFShutdown();
        CoUninitialize();
        FreeLibrary(sensor);
    }
    return result;
}

extern "C" void WINAPI CamoraStopVirtualCamera(void* handle) {
    if (!handle) return;
    auto registration = static_cast<Registration*>(handle);
    registration->camera->Stop();
    registration->camera->Shutdown();
    registration->camera->Release();
    MFShutdown();
    CoUninitialize();
    FreeLibrary(registration->sensor);
    delete registration;
}
