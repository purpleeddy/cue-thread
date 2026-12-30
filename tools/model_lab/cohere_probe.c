#include "c-api.h"
#include <stddef.h>
#include <string.h>

const SherpaOnnxOfflineRecognizer *probe_create(
    const char *encoder, const char *decoder, const char *tokens, int threads) {
    SherpaOnnxOfflineRecognizerConfig cfg = {0};
    cfg.feat_config.sample_rate = 16000;
    cfg.feat_config.feature_dim = 80;
    cfg.model_config.provider = "cpu";
    cfg.model_config.num_threads = threads;
    cfg.model_config.tokens = tokens;
    cfg.model_config.cohere_transcribe.encoder = encoder;
    cfg.model_config.cohere_transcribe.decoder = decoder;
    cfg.model_config.cohere_transcribe.language = "auto";
    cfg.decoding_method = "greedy_search";
    return SherpaOnnxCreateOfflineRecognizer(&cfg);
}

int probe_decode(const SherpaOnnxOfflineRecognizer *model, const float *pcm,
                 int count, char *out, size_t capacity) {
    const SherpaOnnxOfflineStream *stream = SherpaOnnxCreateOfflineStream(model);
    if (!stream) return -1;
    SherpaOnnxAcceptWaveformOffline(stream, 16000, pcm, count);
    SherpaOnnxDecodeOfflineStream(model, stream);
    const SherpaOnnxOfflineRecognizerResult *r = SherpaOnnxGetOfflineStreamResult(stream);
    int ok = r && r->text && strlen(r->text) < capacity;
    if (ok) memcpy(out, r->text, strlen(r->text) + 1);
    if (r) SherpaOnnxDestroyOfflineRecognizerResult(r);
    SherpaOnnxDestroyOfflineStream(stream);
    return ok ? 0 : -1;
}

void probe_release(const SherpaOnnxOfflineRecognizer *model) {
    SherpaOnnxDestroyOfflineRecognizer(model);
}
