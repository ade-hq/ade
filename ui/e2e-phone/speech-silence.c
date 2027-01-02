/* Stands in for M1 in the paired phone tests. The real speech helper
 * loads this library from the pack and encodes its silent samples as PCM. */
#include <stdint.h>

struct TtsConfig;
struct GenerationConfig;

struct Audio {
    const float *samples;
    int32_t count;
    int32_t rate;
};

typedef int32_t (*ProgressCallback)(const float *, int32_t, float, void *);

static const int engine;
enum { RATE = 16000, COUNT = 2 * RATE };
static const float silence[COUNT];
static const struct Audio audio = {silence, COUNT, RATE};

const void *SherpaOnnxCreateOfflineTts(const struct TtsConfig *config)
{
    (void)config;
    return &engine;
}

void SherpaOnnxDestroyOfflineTts(const void *tts)
{
    (void)tts;
}

const struct Audio *SherpaOnnxOfflineTtsGenerateWithConfig(
    const void *tts, const char *text, const struct GenerationConfig *config,
    ProgressCallback callback, void *arg)
{
    (void)tts;
    (void)text;
    (void)config;
    (void)callback;
    (void)arg;
    return &audio;
}

void SherpaOnnxDestroyOfflineTtsGeneratedAudio(const struct Audio *generated)
{
    (void)generated;
}
