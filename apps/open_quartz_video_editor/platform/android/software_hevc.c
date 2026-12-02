#include <jni.h>
#include <stdint.h>
#include <stdlib.h>

#include "kvazaar.h"

typedef struct {
    const kvz_api *api;
    kvz_encoder *encoder;
    int width;
    int height;
} StudioHevc;

static void fail(JNIEnv *env, const char *message) {
    jclass io = (*env)->FindClass(env, "java/io/IOException");
    if (io) (*env)->ThrowNew(env, io, message);
}

static jbyteArray copy_chunks(JNIEnv *env, const kvz_api *api, kvz_data_chunk *chunks, uint32_t bytes) {
    if (bytes > INT32_MAX) {
        api->chunk_free(chunks);
        fail(env, "HEVC sample exceeds the Android buffer limit");
        return NULL;
    }
    jbyteArray result = (*env)->NewByteArray(env, (jsize)bytes);
    if (result) {
        jsize offset = 0;
        for (kvz_data_chunk *part = chunks; part; part = part->next) {
            (*env)->SetByteArrayRegion(env, result, offset, (jsize)part->len, (const jbyte *)part->data);
            offset += (jsize)part->len;
        }
    }
    api->chunk_free(chunks);
    return result;
}

JNIEXPORT jlong JNICALL Java_org_openquartz_studio_StudioHevcEncoder_open(
    JNIEnv *env, jclass type, jint width, jint height, jint fps, jint bitrate, jint profile) {
    (void)type;
    const kvz_api *api = kvz_api_get(10);
    if (!api || width <= 0 || width > 8192 || height <= 0 || height > 8192 ||
        width % 2 || height % 2 || fps <= 0 || bitrate <= 0 || (profile != 1 && profile != 2)) {
        fail(env, "Invalid Main10 software encoder configuration");
        return 0;
    }
    kvz_config *config = api->config_alloc();
    if (!config || !api->config_init(config) ||
        !api->config_parse(config, "preset", "ultrafast") ||
        !api->config_parse(config, "rc-algorithm", "lambda")) {
        if (config) api->config_destroy(config);
        fail(env, "Cannot configure the Main10 software encoder");
        return 0;
    }
    config->width = width;
    config->height = height;
    config->framerate = fps;
    config->framerate_num = fps;
    config->framerate_denom = 1;
    config->target_bitrate = bitrate;
    config->input_bitdepth = 10;
    config->intra_period = fps;
    config->gop_len = 0;
    config->owf = 0;
    config->threads = 2;
    config->vps_period = -1;
    config->bipred = 0;
    config->vui.colorprim = 9;
    config->vui.transfer = profile == 1 ? 16 : 18;
    config->vui.colormatrix = 9;
    StudioHevc *state = calloc(1, sizeof(*state));
    if (state) state->encoder = api->encoder_open(config);
    api->config_destroy(config);
    if (!state || !state->encoder) {
        free(state);
        fail(env, "Cannot start the Main10 software encoder");
        return 0;
    }
    state->api = api;
    state->width = width;
    state->height = height;
    return (jlong)(intptr_t)state;
}

JNIEXPORT jbyteArray JNICALL Java_org_openquartz_studio_StudioHevcEncoder_headers(
    JNIEnv *env, jclass type, jlong handle) {
    (void)type;
    StudioHevc *state = (StudioHevc *)(intptr_t)handle;
    kvz_data_chunk *chunks = NULL;
    uint32_t bytes = 0;
    if (!state->api->encoder_headers(state->encoder, &chunks, &bytes) || !bytes) {
        state->api->chunk_free(chunks);
        fail(env, "Cannot write Main10 HEVC parameter sets");
        return NULL;
    }
    return copy_chunks(env, state->api, chunks, bytes);
}

static void fill_picture(StudioHevc *state, kvz_picture *picture, const uint8_t *rgba) {
    for (int y = 0; y < state->height; y += 2) {
        for (int x = 0; x < state->width; x += 2) {
            uint32_t cb = 0, cr = 0;
            for (int row = 0; row < 2; row++) {
                for (int col = 0; col < 2; col++) {
                    const uint8_t *pixel = rgba + ((y + row) * state->width + x + col) * 4;
                    uint32_t word = (uint32_t)pixel[0] | (uint32_t)pixel[1] << 8 |
                        (uint32_t)pixel[2] << 16 | (uint32_t)pixel[3] << 24;
                    picture->y[(y + row) * picture->stride + x + col] = word & 1023;
                    cb += (word >> 10) & 1023;
                    cr += (word >> 20) & 1023;
                }
            }
            int index = y / 2 * (picture->stride / 2) + x / 2;
            picture->u[index] = (cb + 2) / 4;
            picture->v[index] = (cr + 2) / 4;
        }
    }
}

JNIEXPORT jbyteArray JNICALL Java_org_openquartz_studio_StudioHevcEncoder_encode(
    JNIEnv *env, jclass type, jlong handle, jobject rgba, jlong pts, jintArray flags) {
    (void)type;
    StudioHevc *state = (StudioHevc *)(intptr_t)handle;
    const uint8_t *data = (*env)->GetDirectBufferAddress(env, rgba);
    jlong bytes = (*env)->GetDirectBufferCapacity(env, rgba);
    if (!data || bytes != (jlong)state->width * state->height * 4) {
        fail(env, "Invalid packed HEVC frame");
        return NULL;
    }
    const kvz_api *api = state->api;
    kvz_picture *picture = api->picture_alloc(state->width, state->height);
    if (!picture) {
        fail(env, "Cannot allocate a Main10 picture");
        return NULL;
    }
    picture->pts = pts;
    fill_picture(state, picture, data);
    kvz_data_chunk *encoded = NULL;
    uint32_t size = 0;
    kvz_frame_info info = {0};
    int ok = api->encoder_encode(state->encoder, picture, &encoded, &size, NULL, NULL, &info);
    api->picture_free(picture);
    if (!ok || !size) {
        if (encoded) api->chunk_free(encoded);
        fail(env, "The low-latency Main10 encoder did not emit a frame");
        return NULL;
    }
    jint key = info.nal_unit_type >= 16 && info.nal_unit_type <= 23;
    (*env)->SetIntArrayRegion(env, flags, 0, 1, &key);
    return copy_chunks(env, api, encoded, size);
}

JNIEXPORT void JNICALL Java_org_openquartz_studio_StudioHevcEncoder_release(
    JNIEnv *env, jclass type, jlong handle) {
    (void)env; (void)type;
    StudioHevc *state = (StudioHevc *)(intptr_t)handle;
    if (state) {
        state->api->encoder_close(state->encoder);
        free(state);
    }
}
