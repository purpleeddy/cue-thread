// Keep whisper.cpp's version-specific parameter structs inside one native library.
#include <whisper.h>
#include <cstring>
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

CT_EXPORT int ct_decode(whisper_context *ctx, const float *pcm, int count, const char *language,
                        char *output, int capacity) try {
    auto p = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    p.language = language;
    p.translate = false;
    p.no_context = true;
    p.no_timestamps = true;
    p.print_special = p.print_progress = p.print_realtime = p.print_timestamps = false;
    p.greedy.best_of = 1;
    p.temperature_inc = 0.0f;
    p.suppress_nst = true;
    if (whisper_full(ctx, p, pcm, count) != 0) return -1;

    std::string text;
    for (int i = 0; i < whisper_full_n_segments(ctx); ++i) {
        text += whisper_full_get_segment_text(ctx, i);
    }
    if (text.size() >= static_cast<size_t>(capacity)) return -1;
    std::memcpy(output, text.c_str(), text.size() + 1);
    return 0;
} catch (...) {
    return -1;
}
