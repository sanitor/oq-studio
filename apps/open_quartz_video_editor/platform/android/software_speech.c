#include <stdint.h>

#include "whisper.h"

typedef void (*segment_callback)(void *, int64_t, int64_t, const char *);

__attribute__((visibility("default"))) int oq_whisper_transcribe(
    const char *model, const float *samples, int length, const char *language, int threads,
    void *data, ggml_abort_callback abort, segment_callback segment) {
    struct whisper_context_params context_params = whisper_context_default_params();
    context_params.use_gpu = false;
    struct whisper_context *context = whisper_init_from_file_with_params(model, context_params);
    if (!context) return -100;

    struct whisper_full_params params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    params.n_threads = threads;
    params.language = language;
    params.print_realtime = false;
    params.print_progress = false;
    params.print_timestamps = false;
    params.abort_callback = abort;
    params.abort_callback_user_data = data;
    int result = whisper_full(context, params, samples, length);
    if (!result && !abort(data)) {
        int count = whisper_full_n_segments(context);
        for (int index = 0; index < count; ++index) {
            segment(data, whisper_full_get_segment_t0(context, index),
                whisper_full_get_segment_t1(context, index), whisper_full_get_segment_text(context, index));
        }
    }
    whisper_free(context);
    return result;
}
