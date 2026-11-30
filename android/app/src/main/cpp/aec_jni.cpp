#include <jni.h>
#include <cmath>
#include <limits>
#include "aec_processor.h"

namespace {
using Handle = rtc::scoped_refptr<webrtc::AudioProcessing>;
Handle& handle(jlong address) { return *reinterpret_cast<Handle*>(address); }
constexpr jint absent = std::numeric_limits<jint>::min();
}

extern "C" JNIEXPORT jlong JNICALL
Java_dev_pocketperiph_audio_WebRtcEchoCanceller_create(JNIEnv*, jobject) {
    auto apm = pocketperiph::create(true, true);
    return apm ? reinterpret_cast<jlong>(new Handle(std::move(apm))) : 0;
}

extern "C" JNIEXPORT void JNICALL
Java_dev_pocketperiph_audio_WebRtcEchoCanceller_destroy(JNIEnv*, jobject, jlong address) {
    delete &handle(address);
}

extern "C" JNIEXPORT jint JNICALL
Java_dev_pocketperiph_audio_WebRtcEchoCanceller_process(JNIEnv* env, jobject, jlong address,
                                                        jshortArray samples, jint delay) {
    jshort frame[pocketperiph::frame_size];
    env->GetShortArrayRegion(samples, 0, pocketperiph::frame_size, frame);
    if (env->ExceptionCheck()) return -1;
    auto& apm = *handle(address);
    if (delay < 0) return pocketperiph::render(apm, frame);
    int status = pocketperiph::capture(apm, frame, delay);
    if (status == 0) env->SetShortArrayRegion(samples, 0, pocketperiph::frame_size, frame);
    return status;
}

extern "C" JNIEXPORT void JNICALL
Java_dev_pocketperiph_audio_WebRtcEchoCanceller_apply(JNIEnv*, jobject, jlong address,
                                                      jboolean ns, jboolean agc) {
    handle(address)->ApplyConfig(pocketperiph::config(ns, agc));
}

extern "C" JNIEXPORT jint JNICALL
Java_dev_pocketperiph_audio_WebRtcEchoCanceller_stat(JNIEnv*, jobject, jlong address, jboolean erle) {
    auto stats = handle(address)->GetStatistics();
    if (!erle) return stats.delay_ms.value_or(absent);
    auto db = stats.echo_return_loss_enhancement;
    return db && std::isfinite(*db) ? static_cast<jint>(std::lround(*db * 100)) : absent;
}
