/* refdsp <script.f32> <out.f32>
   Replays a script of gainer / panner / fader calls with the real miniaudio 0.11.26 and writes every
   sample it produced as little-endian float32. tests/audio_dsp.str replays the same script with the
   Strata port and compares bit for bit. gen_dsp.py writes the script (dsp_c_script.f32) and runs this.

   Build (scalar miniaudio, MSVC; see gen_dsp.py):
       cl /nologo /O1 /fp:precise /DMA_NO_SSE2 /I<dir of miniaudio.h> /Fe:refdsp.exe refdsp.c

   Script: floats. [nscenarios] then per scenario [kind, channels, param, nops] and the ops.
     kind 0 gainer (param = smooth time in frames)
        ops: 0 n = process n frames   1 g = set_gain   2 g0..g(ch-1) = set_gains   3 m = master volume
             4 n = process n frames with null buffers
     kind 1 panner (param unused; initial mode balance, pan 0)
        ops: 0 n = process   1 pan = set_pan   2 mode = set_mode (0 balance, 1 pan)
     kind 2 fader (param unused)
        ops: 0 n = process (then the current volume is written)   1 beg end len offset = set_fade_ex
   Input sample j of a scenario (counted across process calls): ((j*37 + 11) % 200 - 100) / 128.0f. */
#define MA_ASSERT(c) ((void)0)
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_DECODING
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_ENGINE
#include <stdint.h>
#include "miniaudio.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static float* script; static long pos;
static float next(void) { return script[pos++]; }

static float input_sample(long j) { return (float)(((j * 37 + 11) % 200) - 100) / 128.0f; }

int main(int argc, char** argv)
{
    FILE* f; long n; long sc, nsc;
    FILE* o;
    if (argc < 3) return 1;
    f = fopen(argv[1], "rb");
    if (!f) return 2;
    fseek(f, 0, SEEK_END); n = ftell(f); fseek(f, 0, SEEK_SET);
    script = (float*)malloc((size_t)n);
    if (fread(script, 1, (size_t)n, f) != (size_t)n) return 3;
    fclose(f);
    o = fopen(argv[2], "wb");
    nsc = (long)next();
    for (sc = 0; sc < nsc; sc += 1) {
        int kind = (int)next(); int ch = (int)next(); int param = (int)next(); long nops = (long)next(); long op;
        long j = 0;
        ma_gainer g; ma_panner p; ma_fader fd;
        if (kind == 0) {
            ma_gainer_config c = ma_gainer_config_init((ma_uint32)ch, (ma_uint32)param);
            if (ma_gainer_init(&c, NULL, &g) != MA_SUCCESS) return 4;
        } else if (kind == 1) {
            ma_panner_config c = ma_panner_config_init(ma_format_f32, (ma_uint32)ch);
            ma_panner_init(&c, &p);
        } else {
            ma_fader_config c = ma_fader_config_init(ma_format_f32, (ma_uint32)ch, 48000);
            ma_fader_init(&c, &fd);
        }
        for (op = 0; op < nops; op += 1) {
            int code = (int)next();
            if (code == 0 || (kind == 0 && code == 4)) {
                long frames = (long)next(); long i;
                float* in = (float*)malloc((size_t)(frames * ch + 1) * 4);
                float* out = (float*)malloc((size_t)(frames * ch + 1) * 4);
                for (i = 0; i < frames * ch; i += 1) { in[i] = input_sample(j + i); }
                j += frames * ch;
                if (kind == 0) {
                    if (code == 4) {
                        ma_gainer_process_pcm_frames(&g, NULL, NULL, (ma_uint64)frames);
                    } else {
                        ma_gainer_process_pcm_frames(&g, out, in, (ma_uint64)frames);
                        fwrite(out, 4, (size_t)(frames * ch), o);
                    }
                } else if (kind == 1) {
                    ma_panner_process_pcm_frames(&p, out, in, (ma_uint64)frames);
                    fwrite(out, 4, (size_t)(frames * ch), o);
                } else {
                    float v;
                    ma_fader_process_pcm_frames(&fd, out, in, (ma_uint64)frames);
                    fwrite(out, 4, (size_t)(frames * ch), o);
                    v = ma_fader_get_current_volume(&fd);
                    fwrite(&v, 4, 1, o);
                }
                free(in); free(out);
            } else if (kind == 0) {
                if (code == 1) { ma_gainer_set_gain(&g, next()); }
                else if (code == 2) {
                    float gains[64]; int i;
                    for (i = 0; i < ch; i += 1) gains[i] = next();
                    ma_gainer_set_gains(&g, gains);
                } else if (code == 3) { ma_gainer_set_master_volume(&g, next()); }
            } else if (kind == 1) {
                if (code == 1) { ma_panner_set_pan(&p, next()); }
                else if (code == 2) { ma_panner_set_mode(&p, ((int)next()) == 0 ? ma_pan_mode_balance : ma_pan_mode_pan); }
            } else {
                if (code == 1) {
                    float beg = next(); float end = next(); float len = next(); float off = next();
                    ma_fader_set_fade_ex(&fd, beg, end, (ma_uint64)len, (ma_int64)off);
                }
            }
        }
    }
    fclose(o);
    return 0;
}
