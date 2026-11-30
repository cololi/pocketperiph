#pragma once

#include "api/audio/audio_processing.h"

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
    settings.gain_controller2.adaptive_digital.enabled = agc;
    return settings;
}

inline rtc::scoped_refptr<webrtc::AudioProcessing> create(bool ns, bool agc) {
    auto apm = webrtc::AudioProcessingBuilder().SetConfig(config(ns, agc)).Create();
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
