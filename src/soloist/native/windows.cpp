// WASAPI process loopback includes only our owned Soloist PID and descendants.
// The optional EQ route attenuates only the managed PID's render session.
// The raw observer never changes levels. No route changes the default device.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "audio.h"
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <audiopolicy.h>
#include <string>
#include <audioclientactivationparams.h>
#include <wrl.h>
#include <wrl/implements.h>
#include <algorithm>
#include <cmath>
#include <vector>
using namespace Microsoft::WRL;
namespace {
void check(HRESULT result) { if (FAILED(result)) throw result; }
struct Handle {
    HANDLE value = CreateEvent(nullptr, FALSE, FALSE, nullptr);
    ~Handle() { if (value) CloseHandle(value); }
    Handle(const Handle &) = delete;
    Handle() = default;
};
struct Activation : RuntimeClass<RuntimeClassFlags<ClassicCom>, IActivateAudioInterfaceCompletionHandler, FtmBase> {
    Handle done;
    HRESULT result = E_PENDING;
    ComPtr<IAudioClient> client;
    STDMETHODIMP ActivateCompleted(IActivateAudioInterfaceAsyncOperation *operation) override {
        ComPtr<IUnknown> object;
        HRESULT activated = E_FAIL;
        result = operation->GetActivateResult(&activated, &object);
        if (SUCCEEDED(result)) result = activated;
        if (SUCCEEDED(result)) result = object.As(&client);
        SetEvent(done.value);
        return S_OK;
    }
};
// Friendly name is the device selector supported by Soloist.
// Shared-mode process loopback includes channel gain. Keep a quiet reference
// signal (-80 dB) because a muted session produces only zeros. Session gain
// and the Windows master slider are independent of these channel levels.
struct SessionLevels {
    static constexpr float scale = 0.0001f;
    ComPtr<IChannelAudioVolume> levels;
    ComPtr<IAudioSessionControl> session;
    std::vector<float> original, applied, current;
    ULONGLONG readyAt = 0;

    bool unchanged() {
        return levels && SUCCEEDED(levels->GetAllVolumes(UINT32(current.size()), current.data())) &&
               current == applied;
    }
    void restore() noexcept {
        if (unchanged()) levels->SetAllVolumes(UINT32(original.size()), original.data(), nullptr);
        levels.Reset();
        session.Reset();
    }
    ~SessionLevels() { restore(); }
    void attach(IAudioSessionControl* owner) {
        ComPtr<IChannelAudioVolume> volume;
        check(owner->QueryInterface(IID_PPV_ARGS(&volume)));
        UINT count=0;
        check(volume->GetChannelCount(&count));
        if (!count || count > 32) throw E_INVALIDARG;
        original.resize(count);
        current.resize(count);
        check(volume->GetAllVolumes(count, original.data()));
        applied = original;
        for (auto& level : applied) level *= scale;
        levels=volume;
        session=owner;
        check(levels->SetAllVolumes(count, applied.data(), nullptr));
        readyAt=GetTickCount64()+130; // Discard the gain ramp and old packets.
    }
    bool ready() {
        if (!session) return false;
        AudioSessionState status;
        if (FAILED(session->GetState(&status)) || status!=AudioSessionStateActive) {
            restore();
            return false;
        }
        if (!unchanged()) throw E_ABORT;
        return GetTickCount64() >= readyAt;
    }
};
struct Output {
    ComPtr<IMMDevice> cable, speakers;
    ComPtr<IAudioClient> client;
    ComPtr<IAudioRenderClient> sink;
    UINT32 capacity = 0;
    bool started = false;
    static std::wstring name(IMMDevice* device) {
        ComPtr<IPropertyStore> props;
        check(device->OpenPropertyStore(STGM_READ, &props));
        constexpr PROPERTYKEY friendly = {{0xa45c254e,0xdf1c,0x4efd,{0x80,0x20,0x67,0xd1,0x46,0xa8,0x50,0xe0}},14};
        PROPVARIANT value{};
        check(props->GetValue(friendly, &value));
        std::wstring text = value.vt == VT_LPWSTR ? value.pwszVal : L"";
        PropVariantClear(&value);
        return text;
    }
    void open(WAVEFORMATEX& format, bool direct=false) {
        ComPtr<IMMDeviceEnumerator> devices;
        check(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&devices)));
        check(devices->GetDefaultAudioEndpoint(eRender, eMultimedia, &speakers));
        if (name(speakers.Get()).find(L"VB-Audio Virtual Cable") != std::wstring::npos) throw E_INVALIDARG;
        if (direct) {
            cable=speakers;
        } else {
        ComPtr<IMMDeviceCollection> outputs;
        check(devices->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &outputs));
        UINT count = 0;
        check(outputs->GetCount(&count));
        for (UINT i = 0; i < count; ++i) {
            ComPtr<IMMDevice> device;
            check(outputs->Item(i, &device));
            if (name(device.Get()) == L"CABLE Input (VB-Audio Virtual Cable)") { cable = device; break; }
        }
        if (!cable) throw HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
        }
        check(speakers->Activate(__uuidof(IAudioClient),CLSCTX_ALL,nullptr,&client));
        check(client->Initialize(AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            1000000,0,&format,nullptr));
        check(client->GetBufferSize(&capacity));
        check(client->GetService(IID_PPV_ARGS(&sink)));
    }
    bool owns(DWORD target, SessionLevels* attenuate=nullptr) {
        ComPtr<IAudioSessionManager2> manager;
        check(cable->Activate(__uuidof(IAudioSessionManager2),CLSCTX_ALL,nullptr,&manager));
        ComPtr<IAudioSessionEnumerator> sessions;
        check(manager->GetSessionEnumerator(&sessions));
        int count=0;
        check(sessions->GetCount(&count));
        ComPtr<IAudioSessionControl> owned;
        for(int i=0;i<count;++i) {
            ComPtr<IAudioSessionControl> base;
            ComPtr<IAudioSessionControl2> session;
            DWORD pid=0;
            AudioSessionState status;
            if (SUCCEEDED(sessions->GetSession(i,&base)) && SUCCEEDED(base.As(&session))
                && session->GetProcessId(&pid)==S_OK && pid==target &&
                SUCCEEDED(base->GetState(&status)) && status==AudioSessionStateActive) {
                if (!attenuate) return true;
                if (owned) return false; // Multiple live sessions cannot be mixed safely.
                owned=base;
            }
        }
        if (!owned) return false;
        attenuate->attach(owned.Get());
        return true;
    }
    void write(const float* samples, UINT32 frames) {
        UINT32 used=0;
        check(client->GetCurrentPadding(&used));
        frames=std::min(frames,capacity-used);
        if (!frames) return;
        BYTE* dest=nullptr;
        check(sink->GetBuffer(frames,&dest));
        std::copy_n(samples,2*frames,reinterpret_cast<float*>(dest));
        check(sink->ReleaseBuffer(frames,0));
        if (!started && used+frames>=std::min(capacity,1440u)) {
            check(client->Start());
            started=true;
        }
    }
    void pause() {
        if (started) check(client->Stop());
        check(client->Reset());
        started=false;
    }
    ~Output(){ if (started) client->Stop(); }
};
WAVEFORMATEX stereo() {return {WAVE_FORMAT_IEEE_FLOAT,2,48000,384000,8,32,0};}
struct Capture {
    ComPtr<IAudioClient> client;
    ComPtr<IAudioCaptureClient> packets;
    Handle ready;
    ~Capture() { if (client) client->Stop(); }
};
}
extern "C" int spotirust_check_cable() {
    HRESULT com = CoInitializeEx(nullptr,COINIT_MULTITHREADED);
    if(FAILED(com))return 0;
    int ok=0;
    try{Output output;auto fmt=stereo();output.open(fmt);ok=1;}catch(...){}
    CoUninitialize();return ok;
}
extern "C" int spotifast_soloist_audio(uint32_t pid, void *context, Control control, Process process, Event event) {
    HRESULT com = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    if (FAILED(com)) return static_cast<int>(com);
    int result = 0;
    try {
        Capture capture;
        auto activation = Make<Activation>();
        if (!activation || !activation->done.value || !capture.ready.value) throw E_OUTOFMEMORY;
        AUDIOCLIENT_ACTIVATION_PARAMS parameters{};
        parameters.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
        parameters.ProcessLoopbackParams.TargetProcessId = pid;
        parameters.ProcessLoopbackParams.ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE;
        PROPVARIANT property{};
        property.vt = VT_BLOB;
        property.blob.cbSize = sizeof parameters;
        property.blob.pBlobData = reinterpret_cast<BYTE *>(&parameters);
        ComPtr<IActivateAudioInterfaceAsyncOperation> operation;
        check(ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, __uuidof(IAudioClient), &property, activation.Get(), &operation));
        const auto deadline = GetTickCount64() + 10000;
        while (WaitForSingleObject(activation->done.value, 50) != WAIT_OBJECT_0) {
            if ((control(context) & 1) || GetTickCount64() >= deadline) throw HRESULT_FROM_WIN32(ERROR_TIMEOUT);
        }
        check(activation->result);
        capture.client = activation->client;
        WAVEFORMATEX format{};
        format.wFormatTag = WAVE_FORMAT_IEEE_FLOAT;
        format.nChannels = 2;
        format.nSamplesPerSec = 48000;
        format.wBitsPerSample = 32;
        format.nBlockAlign = 8;
        format.nAvgBytesPerSec = 384000;
        check(capture.client->Initialize(AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            0, 0, &format, nullptr));
        check(capture.client->GetService(IID_PPV_ARGS(&capture.packets)));
        check(capture.client->SetEventHandle(capture.ready.value));
        const bool direct=(control(context)&8)!=0;
        const bool redirect=direct || (control(context)&4)!=0;
        SessionLevels attenuation;
        Output output;
        if (redirect) output.open(format,direct);
        bool playing = false, routed = false;
        ULONGLONG verify=0;
        bool onCable=false;
        std::vector<float> samples;
        samples.reserve(4800);
        while (!(control(context) & 1)) {
            bool wanted = (control(context) & 2) != 0;
            if (wanted != playing) {
                if (wanted) check(capture.client->Start());
                else {
                    if (redirect) {output.pause();attenuation.restore();onCable=false;verify=0;}
                    check(capture.client->Stop());
                    // Reset can succeed yet leave process loopback silent after
                    // Start on Windows. Drain pending packets without resetting
                    // the WASAPI client; event 2 still clears the Rust DSP/tap.
                    UINT32 pending = 0;
                    check(capture.packets->GetNextPacketSize(&pending));
                    while (pending) {
                        BYTE *data = nullptr;
                        UINT32 frames = 0;
                        DWORD flags = 0;
                        check(capture.packets->GetBuffer(&data, &frames, &flags, nullptr, nullptr));
                        check(capture.packets->ReleaseBuffer(frames));
                        check(capture.packets->GetNextPacketSize(&pending));
                    }
                    event(context, 2);
                }
                playing = wanted;
            }
            if (!playing) { Sleep(25); continue; }
            WaitForSingleObject(capture.ready.value, 50);
            UINT32 next = 0;
            check(capture.packets->GetNextPacketSize(&next));
            while (next && !(control(context) & 1)) {
                BYTE *data = nullptr;
                UINT32 frames = 0;
                DWORD flags = 0;
                check(capture.packets->GetBuffer(&data, &frames, &flags, nullptr, nullptr));
                // Bound allocations even if a driver reports an invalid packet.
                if (frames > 24000) { capture.packets->ReleaseBuffer(frames); throw E_UNEXPECTED; }
                samples.resize(static_cast<size_t>(frames) * 2);
                if ((flags & AUDCLNT_BUFFERFLAGS_SILENT) || !data) std::fill(samples.begin(), samples.end(), 0.f);
                else std::copy_n(reinterpret_cast<float *>(data), samples.size(), samples.begin());
                check(capture.packets->ReleaseBuffer(frames));
                if (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY) event(context, 2);
                if (direct) {
                    if (!attenuation.session && GetTickCount64()>=verify) {
                        output.owns(pid,&attenuation);
                        verify=GetTickCount64()+60;
                    }
                    onCable=attenuation.ready();
                    if (onCable) {
                        // Never amplify packets left from a route or level change.
                        for (auto& value : samples) {
                            if(!std::isfinite(value) || std::abs(value)>SessionLevels::scale*1.1f)
                                throw E_UNEXPECTED;
                            value/=SessionLevels::scale;
                        }
                    } else if (output.started) output.pause();
                } else if(redirect && GetTickCount64()>=verify){
                    onCable=output.owns(pid);
                    verify=GetTickCount64()+(onCable?350:40);
                    if(!onCable && output.started)output.pause();
                }
                if(redirect && !onCable){
                    check(capture.packets->GetNextPacketSize(&next));
                    continue;
                }
                if (!routed && std::any_of(samples.begin(), samples.end(), [](float x) { return x != 0.f; })) {
                    routed = true; event(context, 1);
                }
                if (control(context) & 2) {
                    process(context, samples.data(), samples.size(), 48000);
                    if (redirect) output.write(samples.data(),frames);
                }
                check(capture.packets->GetNextPacketSize(&next));
            }
        }
    } catch (HRESULT error) { result = static_cast<int>(error); }
      catch (...) { result = static_cast<int>(E_FAIL); }
    CoUninitialize();
    return result;
}
