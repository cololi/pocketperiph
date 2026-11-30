#include <jni.h>
#include <stdint.h>
#include <opus.h>

static void fail(JNIEnv *env, int error) {
    (*env)->ThrowNew(env, (*env)->FindClass(env, "java/lang/IllegalStateException"), opus_strerror(error));
}

JNIEXPORT jlong JNICALL Java_dev_pocketperiph_audio_OpusEncoder_create(JNIEnv *env, jobject self) {
    int error;
    OpusEncoder *encoder = opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &error);
    if (error == OPUS_OK) error = opus_encoder_ctl(encoder, OPUS_SET_BITRATE(32000));
    if (error == OPUS_OK) error = opus_encoder_ctl(encoder, OPUS_SET_COMPLEXITY(5));
    if (error == OPUS_OK) error = opus_encoder_ctl(encoder, OPUS_SET_INBAND_FEC(1));
    if (error == OPUS_OK) error = opus_encoder_ctl(encoder, OPUS_SET_PACKET_LOSS_PERC(5));
    if (error == OPUS_OK) error = opus_encoder_ctl(encoder, OPUS_SET_DTX(0));
    if (error != OPUS_OK) {
        if (encoder) opus_encoder_destroy(encoder);
        fail(env, error);
        return 0;
    }
    return (jlong)(intptr_t)encoder;
}

JNIEXPORT jbyteArray JNICALL Java_dev_pocketperiph_audio_OpusEncoder_packet(JNIEnv *env, jobject self, jlong handle, jshortArray input) {
    jshort samples[480];
    unsigned char packet[1275];
    (*env)->GetShortArrayRegion(env, input, 0, 480, samples);
    if ((*env)->ExceptionCheck(env)) return NULL;
    int size = opus_encode((OpusEncoder *)(intptr_t)handle, samples, 480, packet, sizeof(packet));
    if (size < 0) { fail(env, size); return NULL; }
    jbyteArray result = (*env)->NewByteArray(env, size);
    if (result) (*env)->SetByteArrayRegion(env, result, 0, size, (const jbyte *)packet);
    return result;
}

JNIEXPORT void JNICALL Java_dev_pocketperiph_audio_OpusEncoder_destroy(JNIEnv *env, jobject self, jlong handle) {
    opus_encoder_destroy((OpusEncoder *)(intptr_t)handle);
}

JNIEXPORT jlong JNICALL Java_dev_pocketperiph_audio_OpusDecoder_create(JNIEnv *env, jobject self) {
    int error;
    OpusDecoder *decoder = opus_decoder_create(48000, 1, &error);
    if (error != OPUS_OK) fail(env, error);
    return (jlong)(intptr_t)decoder;
}

JNIEXPORT jshortArray JNICALL Java_dev_pocketperiph_audio_OpusDecoder_unpack(JNIEnv *env, jobject self, jlong handle, jbyteArray input, jboolean fec) {
    OpusDecoder *decoder = (OpusDecoder *)(intptr_t)handle;
    jsize size = input ? (*env)->GetArrayLength(env, input) : 0;
    jbyte *packet = input ? (*env)->GetByteArrayElements(env, input, NULL) : NULL;
    if (input && !packet) return NULL;
    jshort samples[480];
    int count = opus_decode(decoder, (const unsigned char *)packet, size, samples, 480, fec);
    if (input) (*env)->ReleaseByteArrayElements(env, input, packet, JNI_ABORT);
    if (count != 480 && opus_decode(decoder, NULL, 0, samples, 480, 0) != 480) {
        opus_decoder_ctl(decoder, OPUS_RESET_STATE);
        for (int index = 0; index < 480; index++) samples[index] = 0;
    }
    jshortArray result = (*env)->NewShortArray(env, 480);
    if (result) (*env)->SetShortArrayRegion(env, result, 0, 480, samples);
    return result;
}

JNIEXPORT void JNICALL Java_dev_pocketperiph_audio_OpusDecoder_destroy(JNIEnv *env, jobject self, jlong handle) {
    opus_decoder_destroy((OpusDecoder *)(intptr_t)handle);
}
