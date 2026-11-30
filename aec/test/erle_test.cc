#include "../../android/app/src/main/cpp/aec_processor.h"
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <numeric>
#include <random>
#include <stdexcept>
#include <string_view>
#include <vector>

namespace {
constexpr int rate = 48000;
constexpr int frame_size = pocketperiph::frame_size;
constexpr int duration = 30 * rate;
constexpr int delay = 60 * rate / 1000;
constexpr double tau = 6.283185307179586;

class Speech {
public:
    explicit Speech(unsigned seed) : random(seed) {}
    double sample(double time, double cadence) {
        double signal = white(random);
        for (double& stage : lowpass) {
            stage += 0.42 * (signal - stage);
            signal = stage;
        }
        bass += 0.025 * (signal - bass);
        double envelope = 0.7 + 0.3 * std::sin(tau * time * cadence);
        double phrase = std::clamp((2.6 - std::fmod(time, 3.0)) * 12, 0.0, 1.0);
        return 30000 * std::tanh(4.0 * (signal - bass)) * envelope * phrase;
    }
private:
    std::mt19937 random;
    std::uniform_real_distribution<double> white{-1, 1};
    std::array<double, 4> lowpass{};
    double bass = 0;
};

int16_t pcm(double sample) {
    return static_cast<int16_t>(std::lround(std::clamp(sample, -32768.0, 32767.0)));
}

constexpr int warmup = 10 * rate;
constexpr double active_power = 32768.0 * 32768.0 * 1e-4;

struct Signals {
    std::vector<int16_t> render;
    std::vector<double> echo, near, noise;
    std::vector<int> active;
};

double dot(const double* first, const double* second) {
    return std::inner_product(first, first + frame_size, second, 0.0);
}

Signals synthesize() {
    Speech remote(801), local(215);
    std::mt19937 random(450);
    std::uniform_real_distribution<double> white(-1, 1);
    std::vector<std::pair<int, double>> taps{{delay, 0.5}};
    for (int offset = 127; offset < rate / 5; offset += 173) {
        taps.emplace_back(delay + offset, 0.12 * white(random) * std::pow(0.001, offset / (0.2 * rate)));
    }
    Signals signals{std::vector<int16_t>(duration), std::vector<double>(duration),
                    std::vector<double>(duration), std::vector<double>(duration), {}};
    for (int start = 0; start < duration; start += frame_size) {
        for (int index = 0; index < frame_size; ++index) {
            int pos = start + index;
            double time = static_cast<double>(pos) / rate;
            signals.render[pos] = pcm(remote.sample(time, 3.7));
            for (auto [lag, gain] : taps) {
                if (pos >= lag) signals.echo[pos] += gain * signals.render[pos - lag];
            }
            if (start >= warmup) signals.near[pos] = local.sample(time + 0.83, 4.3);
            signals.noise[pos] = 32.768 * std::sqrt(3.0) * white(random);
        }
    }
    return signals;
}

std::vector<double> process(const Signals& signals, double gain, bool enabled,
                            const webrtc::EchoCanceller3Config& echo_settings, bool mode_one = false) {
    auto apm = pocketperiph::create(mode_one, mode_one, echo_settings, enabled);
    if (!apm) throw std::runtime_error("APM initialization failed");
    std::vector<double> output(duration);
    std::array<int16_t, frame_size> render, capture;
    for (int start = 0; start < duration; start += frame_size) {
        std::copy_n(signals.render.data() + start, frame_size, render.begin());
        for (int index = 0; index < frame_size; ++index) {
            int pos = start + index;
            capture[index] = pcm(signals.echo[pos] + gain * signals.near[pos] + signals.noise[pos]);
        }
        if (pocketperiph::render(*apm, render.data()) != 0 ||
            pocketperiph::capture(*apm, capture.data(), 60) != 0) {
            throw std::runtime_error("APM frame processing failed");
        }
        std::copy(capture.begin(), capture.end(), output.begin() + start);
    }
    return output;
}

template<typename Sample>
double energy(const std::vector<Sample>& samples, int start = warmup) {
    return std::inner_product(samples.begin() + start, samples.end(), samples.begin() + start, 0.0);
}

bool mode_one_erle(Signals& signals, const webrtc::EchoCanceller3Config& settings) {
    double scale = 32768 * std::pow(10., -12. / 20.) / std::sqrt(energy(signals.render, 0) / duration);
    for (auto& sample : signals.render) sample = pcm(sample * scale);
    constexpr int reflection = rate / 3;
    for (int pos = delay; pos < duration; ++pos) {
        double linear = 0.5 * signals.render[pos - delay];
        signals.echo[pos] = 4000 * std::tanh(linear / 4000);
        if (pos >= delay + reflection) signals.echo[pos] += 0.11 * signals.render[pos - delay - reflection];
    }
    auto output = process(signals, 0, true, settings, true);
    double erle = 10 * std::log10(energy(signals.echo) / energy(output));
    double render_dbfs = 10 * std::log10(energy(signals.render, 0) / duration / (32768. * 32768.));
    std::printf("Mode-1 nonlinear echo (render %.2f dBFS): ERLE %.2f dB (minimum 25 dB)\n", render_dbfs, erle);
    return std::isfinite(erle) && erle >= 25;
}

constexpr int max_lag = 2 * frame_size;

int latency(const Signals& signals, const std::vector<double>& output) {
    double best = -1;
    int lag = 0;
    for (int offset = 0; offset <= max_lag; ++offset) {
        double cross = 0, energy = 0;
        for (int start : signals.active) {
            for (int index = start; index < start + frame_size; index += 31) {
                double sample = output[index + offset];
                cross += signals.near[index] * sample;
                energy += sample * sample;
            }
        }
        double score = energy > 0 ? cross * cross / energy : 0;
        if (score > best) { best = score; lag = offset; }
    }
    return lag;
}

bool double_talk(Signals& signals, int ratio, const webrtc::EchoCanceller3Config& echo_settings) {
    auto select = [&](double gain) {
        signals.active.clear();
        double echo_energy = 0, near_energy = 0;
        for (int start = warmup; start + frame_size + max_lag <= duration; start += frame_size) {
            const double* echo = signals.echo.data() + start;
            const double* near = signals.near.data() + start;
            double echo_block = dot(echo, echo), near_block = dot(near, near);
            if (std::min(echo_block, gain * gain * near_block) <= frame_size * active_power) continue;
            signals.active.push_back(start);
            echo_energy += echo_block;
            near_energy += near_block;
        }
        if (signals.active.empty()) throw std::runtime_error("No active double-talk frames");
        return std::sqrt(std::pow(10., ratio / 10.) * echo_energy / near_energy);
    };
    double gain = select(1);
    for (int attempt = 0; attempt < 10; ++attempt) {
        double calibrated = select(gain);
        if (std::abs(calibrated / gain - 1) < 0.001) break;
        if (attempt == 9) throw std::runtime_error("Near/echo calibration failed");
        gain = calibrated;
    }
    auto output = process(signals, gain, true, echo_settings);
    int lag = latency(signals, output);
    double clean = 0, projected = 0, residual_echo = 0;
    for (int start : signals.active) {
        const double* near = signals.near.data() + start;
        const double* echo = signals.echo.data() + start;
        const double* aligned = output.data() + start + lag;
        double near_power = dot(near, near), near_output = dot(near, aligned);
        clean += gain * gain * near_power;
        projected += near_output * near_output / near_power;
        double shared = dot(near, echo) / near_power;
        double echo_output = dot(echo, aligned) - shared * near_output;
        residual_echo += echo_output * echo_output / (dot(echo, echo) - shared * shared * near_power);
    }
    double attenuation = 10 * std::log10(clean / projected);
    double residual_dbfs = 10 * std::log10(residual_echo / (signals.active.size() * frame_size * 32768.0 * 32768.0));
    std::printf("Double-talk %+d dB: near attenuation %.2f dB, correlated residual echo %.2f dBFS, "
                "lag %d samples, %zu active frames (%s)\n", ratio, attenuation, residual_dbfs, lag,
                signals.active.size(), ratio < 0 ? "diagnostic attenuation" :
                ratio == 0 ? "attenuation must be <9 dB" : "attenuation must be <6 dB");
    const double stock_residual_dbfs = ratio == 6 ? -37.57 : ratio == 0 ? -45.32 : -59.92;
    const double ceiling = stock_residual_dbfs + 6;
    if (!std::isfinite(residual_dbfs) || residual_dbfs > ceiling) {
        std::printf("Correlated residual exceeds stock +6 dB limit (%.2f dBFS)\n", ceiling);
        return false;
    }
    return std::isfinite(attenuation) && (ratio < 0 || attenuation < (ratio == 0 ? 9 : 6));
}
}

int main(int argc, char** argv) {
    bool disabled = argc == 2 && std::string_view(argv[1]) == "--no-aec";
    auto settings = pocketperiph::echo_settings();
    if (argc == 3 && std::string_view(argv[1]) == "--config") {
        std::string_view name(argv[2]);
        if (name == "stock" || name == "detector") settings = webrtc::EchoCanceller3Config{};
        else if (name != "tuned" && name != "combined") return 2;
        if (name == "detector" || name == "combined") {
            settings.suppressor.dominant_nearend_detection.enr_threshold = 1.f;
        }
    } else if (argc != 1 && !disabled) return 2;
    auto signals = synthesize();
    auto output = process(signals, 0, !disabled, settings);
    double erle = 10 * std::log10(energy(signals.echo) / energy(output));
    std::printf("Single-talk ERLE%s: %.2f dB (minimum 25 dB)\n", disabled ? " (--no-aec)" : "", erle);
    if (!std::isfinite(erle)) return 1;
    if (erle < 25) return 3;
    if (disabled) return 0;
    bool passed = true;
    for (int ratio : {6, 0, -6}) if (!double_talk(signals, ratio, settings)) passed = false;
    if (!mode_one_erle(signals, settings)) passed = false;
    return passed ? 0 : 1;
}
