#include "modules/audio_processing/aec3/echo_canceller3.h"

namespace pocketperiph {
namespace {
class EchoFactory final : public webrtc::EchoControlFactory {
public:
    explicit EchoFactory(const webrtc::EchoCanceller3Config& settings) : settings_(settings) {}

    std::unique_ptr<webrtc::EchoControl> Create(int rate, int render_channels, int capture_channels) override {
        return std::make_unique<webrtc::EchoCanceller3>(settings_, std::nullopt, rate,
                                                        render_channels, capture_channels);
    }

private:
    webrtc::EchoCanceller3Config settings_;
};
}

std::unique_ptr<webrtc::EchoControlFactory> echo_factory(const webrtc::EchoCanceller3Config& settings) {
    return std::make_unique<EchoFactory>(settings);
}
}
