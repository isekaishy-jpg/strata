/* refdec in.ext out.raw [fmt: native|f32|s16|s32] [seek_frame] [count]
   Decodes with the real miniaudio 0.11.26 (MSVC build) and writes the raw PCM.
   Prints: "format=<n> channels=<n> rate=<n> length=<n or -1> frames=<n>" where format is ma_format (1=u8 2=s16 3=s24 4=s32 5=f32). */
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#include "miniaudio.h"  /* miniaudio 0.11.26, next to this file */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc, char** argv) {
    ma_decoder d; ma_format f = ma_format_unknown; ma_uint64 seek = 0, maxn = (ma_uint64)-1, len, total = 0; ma_result r;
    if (argc < 3) return 2;
    if (argc > 3) { if (!strcmp(argv[3],"f32")) f = ma_format_f32; else if (!strcmp(argv[3],"s16")) f = ma_format_s16; else if (!strcmp(argv[3],"s32")) f = ma_format_s32; }
    if (argc > 4) seek = (ma_uint64)_strtoui64(argv[4], 0, 10);
    if (argc > 5) maxn = (ma_uint64)_strtoui64(argv[5], 0, 10);
    ma_decoder_config c = ma_decoder_config_init(f, 0, 0);
    r = ma_decoder_init_file(argv[1], &c, &d);
    if (r != MA_SUCCESS) { printf("init failed %d\n", r); return 1; }
    r = ma_decoder_get_length_in_pcm_frames(&d, &len);
    if (r != MA_SUCCESS) len = (ma_uint64)-1;
    if (seek) { r = ma_decoder_seek_to_pcm_frame(&d, seek); if (r != MA_SUCCESS) { printf("seek failed %d\n", r); return 1; } }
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
