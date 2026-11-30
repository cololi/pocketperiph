#pragma once

#include "api/audio/audio_processing.h"
#include "api/audio/echo_canceller3_config.h"

namespace pocketperiph {
constexpr int frame_size = 480;
inline const webrtc::StreamConfig stream{48000, 1};

inline webrtc::AudioProcessing::Config config(bool ns, bool agc) {
    webrtc::AudioProcessing::Config settings;
    settings.high_pass_filter.enabled = true;
    settings.echo_canceller.enabled = true;
    settings.echo_canceller.mobile_mode = false;
    settings.noise_suppression.enabled = ns;
    settings.noise_suppression.level = decltype(settings.noise_suppression)::kHigh;
    settings.gain_controller2.enabled = agc;
    settings.gain_controller2.adaptive_digital.enabled = false;
    settings.gain_controller2.fixed_digital.gain_db = 0.0f;
    return settings;
}

std::unique_ptr<webrtc::EchoControlFactory> echo_factory(const webrtc::EchoCanceller3Config& settings);

inline webrtc::EchoCanceller3Config echo_settings() {
    webrtc::EchoCanceller3Config settings;
    settings.suppressor.nearend_tuning.mask_hf.enr_transparent = .5f;
    settings.suppressor.nearend_tuning.mask_hf.enr_suppress = 1.5f;
    return settings;
}

inline rtc::scoped_refptr<webrtc::AudioProcessing> create(bool ns, bool agc,
        const webrtc::EchoCanceller3Config& echo = echo_settings(), bool enabled = true) {
    auto settings = config(ns, agc);
    settings.echo_canceller.enabled = enabled;
    webrtc::AudioProcessingBuilder builder;
    if (enabled) builder.SetEchoControlFactory(echo_factory(echo));
    auto apm = builder.SetConfig(settings).Create();
    webrtc::ProcessingConfig layout;
    for (auto& direction : layout.streams) direction = stream;
    if (!apm || apm->Initialize(layout) != 0) return nullptr;
    return apm;
}

inline int render(webrtc::AudioProcessing& apm, int16_t* frame) {
    return apm.ProcessReverseStream(frame, stream, stream, frame);
}

inline int capture(webrtc::AudioProcessing& apm, int16_t* frame, int delay) {
    int status = apm.set_stream_delay_ms(delay);
    return status == 0 ? apm.ProcessStream(frame, stream, stream, frame) : status;
}
}
