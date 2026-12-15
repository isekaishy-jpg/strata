/* refenc in.raw out.wav <u8|s16|s24|s32|f32> <channels> <rate> <chunk_frames>
   Encodes raw PCM with the real miniaudio 0.11.26 ma_encoder (WAV backend), writing
   `chunk_frames` frames per ma_encoder_write_pcm_frames call.
   Build (MSVC):  cl /nologo /O1 /I<dir with miniaudio.h> refenc.c  */
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_DECODING
#define MA_NO_GENERATION
#include "miniaudio.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc, char** argv) {
    ma_format f; ma_uint32 ch, rate; ma_uint64 chunk, total, off = 0;
    ma_encoder enc; ma_encoder_config cfg; unsigned char* data; long size; FILE* fp;
    if (argc < 7) return 2;
    if (!strcmp(argv[3], "u8")) f = ma_format_u8; else if (!strcmp(argv[3], "s16")) f = ma_format_s16;
    else if (!strcmp(argv[3], "s24")) f = ma_format_s24; else if (!strcmp(argv[3], "s32")) f = ma_format_s32;
    else f = ma_format_f32;
    ch = (ma_uint32)atoi(argv[4]); rate = (ma_uint32)atoi(argv[5]); chunk = (ma_uint64)_strtoui64(argv[6], 0, 10);
    fp = fopen(argv[1], "rb"); fseek(fp, 0, SEEK_END); size = ftell(fp); fseek(fp, 0, SEEK_SET);
    data = (unsigned char*)malloc(size ? size : 1); fread(data, 1, size, fp); fclose(fp);
    total = (ma_uint64)size / ma_get_bytes_per_frame(f, ch);
    cfg = ma_encoder_config_init(ma_encoding_format_wav, f, ch, rate);
    if (ma_encoder_init_file(argv[2], &cfg, &enc) != MA_SUCCESS) { printf("init failed\n"); return 1; }
    while (off < total) {
        ma_uint64 n = chunk; ma_uint64 w = 0;
        if (off + n > total) n = total - off;
        ma_encoder_write_pcm_frames(&enc, data + off * ma_get_bytes_per_frame(f, ch), n, &w);
        off += n;
    }
    ma_encoder_uninit(&enc);
    printf("frames=%llu\n", (unsigned long long)total);
    return 0;
}
