/* refcv in out.raw fmt channels rate mixmode map seek count [skip]
   Decodes with the real miniaudio 0.11.26 ma_decoder with a full decoder config, so the data
   converter runs. Use "-" for "unset" in any position.
     fmt      u8 | s16 | s24 | s32 | f32
     channels, rate    integers (0 = the file's own)
     mixmode  0 rectangular, 1 simple
     map      comma separated ma_channel values for the output channel map
   seek count   as in ma_decoder_seek_to_pcm_frame / frames to write ("-" for all)
   skip     optional 10th argument: frames to skip with a NULL-output read before writing
   Prints "format=<n> channels=<n> rate=<n> length=<n or -1> frames=<n>" (ma_format 1..5).
   Build (MSVC, miniaudio.h on the include path):  cl /O1 /fp:precise /DMA_DR_MP3_NO_SIMD refcv.c */
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#include "miniaudio.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static int set(const char* s) { return s && strcmp(s, "-") != 0; }
int main(int argc, char** argv) {
    ma_decoder d; ma_format f = ma_format_unknown; ma_uint32 ch = 0, rate = 0; ma_uint64 seek = 0, maxn = (ma_uint64)-1, len, total = 0; ma_result r;
    ma_channel map[64]; int nmap = 0;
    ma_decoder_config c;
    ma_uint64 skip = 0;
    if (argc < 10) return 2;
    if (set(argv[3])) { if (!strcmp(argv[3],"u8")) f = ma_format_u8; else if (!strcmp(argv[3],"s16")) f = ma_format_s16; else if (!strcmp(argv[3],"s24")) f = ma_format_s24; else if (!strcmp(argv[3],"s32")) f = ma_format_s32; else f = ma_format_f32; }
    if (set(argv[4])) ch = (ma_uint32)atoi(argv[4]);
    if (set(argv[5])) rate = (ma_uint32)atoi(argv[5]);
    c = ma_decoder_config_init(f, ch, rate);
    if (set(argv[6])) c.channelMixMode = atoi(argv[6]) == 1 ? ma_channel_mix_mode_simple : ma_channel_mix_mode_rectangular;
    if (set(argv[7])) { char* s = argv[7]; while (*s) { map[nmap++] = (ma_channel)strtol(s, &s, 10); if (*s == ',') s++; } c.pChannelMap = map; }
    if (set(argv[8])) seek = (ma_uint64)_strtoui64(argv[8], 0, 10);
    if (argc > 10 && set(argv[10])) skip = (ma_uint64)_strtoui64(argv[10], 0, 10);
    if (set(argv[9])) maxn = (ma_uint64)_strtoui64(argv[9], 0, 10);
    r = ma_decoder_init_file(argv[1], &c, &d);
    if (r != MA_SUCCESS) { printf("init failed %d\n", r); return 1; }
    r = ma_decoder_get_length_in_pcm_frames(&d, &len);
    if (r != MA_SUCCESS) len = (ma_uint64)-1;
    if (seek) { r = ma_decoder_seek_to_pcm_frame(&d, seek); if (r != MA_SUCCESS) { printf("seek failed %d\n", r); return 1; } }
    if (skip) { ma_uint64 got = 0; ma_decoder_read_pcm_frames(&d, NULL, skip, &got); }
    FILE* o = fopen(argv[2], "wb");
    ma_uint32 bpf = ma_get_bytes_per_frame(d.outputFormat, d.outputChannels);
    unsigned char* buf = (unsigned char*)malloc(4096 * bpf);
    for (;;) {
        ma_uint64 want = 4096, got = 0;
        if (total + want > maxn) want = maxn - total;
        if (want == 0) break;
        ma_decoder_read_pcm_frames(&d, buf, want, &got);
        if (got == 0) break;
        fwrite(buf, bpf, (size_t)got, o); total += got;
    }
    fclose(o);
    printf("format=%d channels=%u rate=%u length=%lld frames=%llu\n", d.outputFormat, d.outputChannels, d.outputSampleRate, (long long)len, (unsigned long long)total);
    return 0;
}
