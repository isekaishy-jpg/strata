/* refres mode in.ext out.raw [arg [decoded_format [decoded_channels [decoded_rate]]]]
   Runs the real miniaudio 0.11.26 resource manager (MSVC build) and writes the raw PCM it hands out.
   Pages are 100 ms (MA_RESOURCE_MANAGER_PAGE_SIZE_IN_MILLISECONDS is overridden below), so a short
   test file spans several pages. Modes (flags are MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_*):
     dec      DECODE             the whole file decoded into memory (a flat buffer when the length is known)
     decp     DECODE|UNKNOWN_LENGTH   decoded into a list of pages
     enc      (none)             the file held encoded, decoded as it is read
     str      STREAM             streamed in two pages by the job thread
     strloop  STREAM + looping   arg = frames to read (crosses page boundaries and the end)
     strseek  STREAM + seek      arg = frame to seek to; reads the rest
     decloop  DECODE + looping   arg = frames to read
   decoded_format, decoded_channels and decoded_rate are ma_resource_manager_config.decodedFormat (an ma_format
   number, 2 = s16), decodedChannels and decodedSampleRate; 0 keeps the file's own.
   Prints: "format=<n> channels=<n> rate=<n> length=<n or -1> frames=<n>" (format as ma_format).
   Built with:  cl /nologo /O1 /fp:precise /DMA_DR_MP3_NO_SIMD /Fe:refres.exe refres.c   (miniaudio.h next to this file) */
#define MA_RESOURCE_MANAGER_PAGE_SIZE_IN_MILLISECONDS 100
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#include "miniaudio.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static ma_uint64 read_frames(ma_data_source* ds, unsigned char* out, ma_uint32 bpf, ma_uint64 want, ma_uint64 cap)
{
    ma_uint64 total = 0;
    int stalls = 0;
    while (total < want && total < cap) {
        ma_uint64 n = want - total, got = 0;
        ma_result r;
        if (n > 997) n = 997;   /* an odd size, so reads straddle page boundaries */
        r = ma_data_source_read_pcm_frames(ds, out + total * bpf, n, &got);
        total += got;
        if (r == MA_AT_END) break;
        if (got == 0 && r == MA_BUSY) { Sleep(1); if (++stalls > 20000) { printf("stalled\n"); break; } continue; }
        if (r != MA_SUCCESS && r != MA_BUSY) { printf("read failed %d\n", r); break; }
    }
    return total;
}

int main(int argc, char** argv)
{
    ma_resource_manager rm;
    ma_resource_manager_data_source src;
    ma_resource_manager_config cfg;
    ma_result r;
    ma_uint32 flags = 0;
    ma_format format;
    ma_uint32 channels, rate, bpf;
    ma_uint64 length = (ma_uint64)-1, total, cap = 1 << 22, want = (ma_uint64)-1, arg = 0;
    int loop = 0, seek = 0;
    unsigned char* buf;
    FILE* o;

    if (argc < 4) return 2;
    if (argc > 4) arg = (ma_uint64)_strtoui64(argv[4], 0, 10);
    if (!strcmp(argv[1], "dec"))      flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_DECODE;
    else if (!strcmp(argv[1], "decp")) flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_DECODE | MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_UNKNOWN_LENGTH;
    else if (!strcmp(argv[1], "enc")) flags = 0;
    else if (!strcmp(argv[1], "str")) flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_STREAM;
    else if (!strcmp(argv[1], "strloop")) { flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_STREAM; loop = 1; want = arg; }
    else if (!strcmp(argv[1], "strseek")) { flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_STREAM; seek = 1; }
    else if (!strcmp(argv[1], "decloop")) { flags = MA_RESOURCE_MANAGER_DATA_SOURCE_FLAG_DECODE; loop = 1; want = arg; }
    else return 2;

    cfg = ma_resource_manager_config_init();
    cfg.jobThreadCount = 1;
    if (argc > 5) cfg.decodedFormat = (ma_format)atoi(argv[5]);
    if (argc > 6) cfg.decodedChannels = (ma_uint32)atoi(argv[6]);
    if (argc > 7) cfg.decodedSampleRate = (ma_uint32)atoi(argv[7]);
    r = ma_resource_manager_init(&cfg, &rm);
    if (r != MA_SUCCESS) { printf("rm init failed %d\n", r); return 1; }
    r = ma_resource_manager_data_source_init(&rm, argv[2], flags, NULL, &src);
    if (r != MA_SUCCESS) { printf("init failed %d\n", r); return 1; }
    if (loop) ma_data_source_set_looping(&src, MA_TRUE);

    /* A stream is ready when the job thread has decoded its pages. */
    { int spins = 0; while (ma_resource_manager_data_source_result(&src) == MA_BUSY && spins++ < 20000) Sleep(1); }
    r = ma_resource_manager_data_source_get_data_format(&src, &format, &channels, &rate, NULL, 0);
    if (r != MA_SUCCESS) { printf("format failed %d\n", r); return 1; }
    if (ma_data_source_get_length_in_pcm_frames(&src, &length) != MA_SUCCESS) length = (ma_uint64)-1;
    bpf = ma_get_bytes_per_frame(format, channels);
    if (seek) {
        r = ma_data_source_seek_to_pcm_frame(&src, arg);
        if (r != MA_SUCCESS) { printf("seek failed %d\n", r); return 1; }
    }
    buf = (unsigned char*)malloc((size_t)(cap * bpf));
    total = read_frames(&src, buf, bpf, want, cap);
    o = fopen(argv[3], "wb");
    fwrite(buf, bpf, (size_t)total, o);
    fclose(o);
    printf("format=%d channels=%u rate=%u length=%lld frames=%llu\n", format, channels, rate, (long long)length, (unsigned long long)total);
    ma_resource_manager_data_source_uninit(&src);
    ma_resource_manager_uninit(&rm);
    return 0;
}
