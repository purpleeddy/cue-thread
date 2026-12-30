// Keep whisper.cpp's version-specific parameter structs inside one native library.
#include <whisper.h>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <string>

#ifdef _WIN32
#define CT_EXPORT extern "C" __declspec(dllexport)
#else
#define CT_EXPORT extern "C" __attribute__((visibility("default")))
#endif

CT_EXPORT whisper_context *ct_load(const char *path) try {
    whisper_log_set([](ggml_log_level, const char *, void *) {}, nullptr);
    return whisper_init_from_file_with_params(path, whisper_context_default_params());
} catch (...) {
    return nullptr;
}

CT_EXPORT void ct_free(whisper_context *ctx) {
    whisper_free(ctx);
}

// Reject only the token that started an invalid UTF-8 sequence. Keep one
// greedy decoder so the retry does not enlarge the attention cache.
struct Exclusion {
    int step;
    whisper_token token;
};

static bool locate(whisper_context *ctx, int offset, Exclusion &bad) {
    if (whisper_full_n_segments(ctx) != 1) return false;
    for (int i = 0; i < whisper_full_n_tokens(ctx, 0); ++i) {
        auto id = whisper_full_get_token_id(ctx, 0, i);
        if (id < 0 || id >= whisper_token_eot(ctx) || id >= whisper_n_vocab(ctx)) return false;
        auto size = static_cast<int>(std::strlen(whisper_token_to_str(ctx, id)));
        if (offset < size) {
            bad = {i, id};
            return true;
        }
        offset -= size;
    }
    return false;
}

static int decode(whisper_context *ctx, const float *pcm, int count, const char *language,
                  char *output, int capacity, bool preview, int invalid = -1) try {
    if (!ctx || !pcm || count <= 0 || !output || capacity <= 0) return -1;
    // The spectrogram reflects samples 1 through N_FFT/2 before checking
    // the minimum duration. A partial final packet can be shorter.
    if (count <= WHISPER_N_FFT / 2) {
        output[0] = '\0';
        return 0;
    }
    auto p = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    // The worker inherits the process limit. hardware_concurrency() can
    // still count the whole host, even when only one core is available.
    if (auto limit = std::getenv("CUETHREAD_WHISPER_THREADS");
        limit && *limit >= '1' && *limit <= '3' && !limit[1] && p.n_threads > *limit - '0') {
        p.n_threads = *limit - '0';
    }
    // Shorten padding only on the Small previews we measured. 1024 frames
    // cover 20.48 seconds, including all the speech in this window.
    if (preview && count >= 5 * WHISPER_SAMPLE_RATE && count <= 12 * WHISPER_SAMPLE_RATE &&
        std::strcmp(whisper_model_type_readable(ctx), "small") == 0) {
        p.audio_ctx = 1024;
    }
    p.language = language && std::strcmp(language, "auto") == 0 ? "en+ko" : language;
    p.translate = false;
    p.no_context = true;
    p.no_timestamps = true;
    p.print_special = p.print_progress = p.print_realtime = p.print_timestamps = false;
    p.greedy.best_of = 1;
    p.temperature_inc = 0.0f;
    p.suppress_nst = true;
    Exclusion bad;
    if (invalid >= 0) {
        if (!locate(ctx, invalid, bad)) return -1;
        p.logits_filter_callback_user_data = &bad;
        p.logits_filter_callback = [](whisper_context *, whisper_state *, const whisper_token_data *,
                                      int step, float *logits, void *user) {
            auto &exclude = *static_cast<const Exclusion *>(user);
            if (step == exclude.step) logits[exclude.token] = -std::numeric_limits<float>::infinity();
        };
    }
    if (whisper_full(ctx, p, pcm, count) != 0) return -1;

    std::string text;
    for (int i = 0; i < whisper_full_n_segments(ctx); ++i) {
        text += whisper_full_get_segment_text(ctx, i);
    }
    if (text.size() >= static_cast<size_t>(capacity)) return -1;
    std::memcpy(output, text.c_str(), text.size() + 1);
    return p.audio_ctx == 0 ? 0 : 1;
} catch (...) {
    return -1;
}

CT_EXPORT int ct_decode(whisper_context *ctx, const float *pcm, int count, const char *language,
                        char *output, int capacity) {
    return decode(ctx, pcm, count, language, output, capacity, false);
}

CT_EXPORT int ct_retry(whisper_context *ctx, const float *pcm, int count, const char *language,
                       char *output, int capacity, int invalid) {
    if (invalid < 0) return -1;
    return decode(ctx, pcm, count, language, output, capacity, false, invalid);
}

// 1 marks a provisional result that must be decoded again on finalization.
CT_EXPORT int ct_preview(whisper_context *ctx, const float *pcm, int count, const char *language,
                         char *output, int capacity) {
    return decode(ctx, pcm, count, language, output, capacity, true);
}
