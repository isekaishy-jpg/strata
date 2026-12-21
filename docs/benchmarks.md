# Benchmarks

Strata beside itself, one version to a column, and beside other languages doing the same work. Written by
`python -I tools/measure.py --table` from `tests/measure/results.jsonl`: record a version with
`python -I tools/measure.py --record "<version>"`, then write this again. Each value is the best of
several runs; how each is measured is said at the top of `tools/measure.py`.

Machine: Intel(R) Core(TM) i5-9600K CPU @ 3.70GHz, 6 threads, Windows 10.0.19045.

## kernels

Milliseconds; nanoseconds a call or an item for `call_*`, `*_equal` and `find_1024`.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | rust | rust v3 | c | zig | python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| sum_i64 | 237.0 | 206.3 | 180.0 | 188.1 | 129.7 | 121.8 | 126.5 | 176.6 | 15,012 |
| dot_f64 | 296.8 | 331.5 | 305.8 | 317.5 | 296.7 | 297.9 | 312.8 | 292.6 | 13,784 |
| fib | 134.4 | 157.6 | 124.9 | 128.8 | 93.9 | 93.0 | 89.0 | 94.0 | 6,726 |
| sieve | 208.7 | 216.7 | 185.2 | 196.2 | 181.0 | 185.0 | 186.3 | 177.9 | 9,222 |
| matmul | 112.8 | 119.3 | 113.2 | 110.1 | 104.8 | 109.7 | 111.0 | 104.2 | 9,244 |
| count | 142.8 | 160.2 | 154.5 | 158.3 | 147.4 | 28.7 | 147.3 | 110.7 | 5,804 |
| count_random | 144.0 | 161.0 | 152.8 | 158.3 | 147.0 | 29.6 | 147.8 | 110.7 | 9,409 |
| particles | 62.0 | 59.4 | 54.1 | 56.2 | 46.1 | 69.7 | 45.3 | 45.5 | 7,213 |
| collatz | 319.3 | 336.3 | 318.7 | 209.6 | 223.1 | 215.5 | 207.7 | 215.8 | 19,689 |
| bubble | 54.4 | 33.5 | 31.8 | 33.2 | 32.3 | 34.9 | 24.8 | 24.2 | 4,137 |
| call_two_floats | 1.33 | 1.26 | 1.21 | 1.23 | 1.26 | 1.28 | 1.25 | 1.27 | 153.5 |
| call_three_floats | 1.1 | 1.4 | 1.33 | 1.37 | 1.6 | 1.38 | 1.37 | 1.3 | 173.9 |
| record_equal | 1.59 | 1.46 | 1.4 | 1.46 | 1.44 | 1.44 | 1.23 | 0.922 | 74.9 |
| fields_equal | 1.32 | 1.2 | 1.15 | 1.19 | 1.45 | 1.46 | 1.23 | 1.21 | 115.1 |
| find_1024 | 42.5 | 43.2 | 41.6 | 42.8 | 7.62 | 7.68 | 6.29 | 6.3 | 1,173 |
| count_word |  |  | 45.7 | 34.6 | 31.4 | 16.9 | 34.7 | 75.3 | 22,388 |
| hash_word |  |  | 45.1 | 46.8 | 46.8 | 46.9 | 48.8 | 46.9 | 25,030 |
| find_word |  |  | 39.4 | 31.8 | 31.6 | 27.8 | 25.1 | 24.6 | 22,522 |
| same_word |  |  | 52.6 | 54.6 | 71.9 | 54.9 | 41.5 | 40.8 | 73,135 |

## layouts

Nanoseconds a particle or a sphere.

| | 1.8.1 | 1.8.2 | 1.8.4 | by hand |
|---|---:|---:|---:|---:|
| particle_3_in | 1.24 | 1.12 | 1.05 | 0.618 |
| particle_4_in | 1.6 | 1.46 | 1.38 | 0.496 |
| particle_block8_in | 1.34 | 1.34 | 1.26 | 0.315 |
| particle_slices_in | 1.98 | 1.75 | 1.65 | 0.294 |
| particle_3_out | 2 | 2.18 | 1.95 | 1.86 |
| particle_4_out | 2.69 | 2.91 | 2.63 | 2.54 |
| particle_block8_out | 1.9 | 2.06 | 1.85 | 1.47 |
| particle_slices_out | 2.15 | 1.99 | 1.81 | 1.27 |
| cull_one_in | 10.5 | 11.2 | 10.6 | 1 |
| cull_block8_in | 21.2 | 23.0 | 21.7 | 0.621 |
| cull_one_out | 11.7 | 12.1 | 11.5 | 1.19 |
| cull_block8_out | 21.8 | 23.5 | 22.0 | 0.952 |

## math

Nanoseconds a call. `ucrtbase` is the C runtime's function of the same name. ~0: written in place as instructions, too small to measure.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | ucrtbase |
|---|---:|---:|---:|---:|---:|
| sqrt | 0.435 | 0.385 | 0.454 | 0.462 | 3.27 |
| abs | ~0 | ~0 | ~0 | ~0 | 0.476 |
| floor | 1.47 | 1.37 | ~0 | ~0 | 1.78 |
| ceil | 1.47 | 1.36 | ~0 | ~0 | 1.99 |
| round | 6.43 | 6.53 | ~0 | ~0 | 15.1 |
| trunc | 0.946 | 0.992 | ~0 | ~0 | 6.38 |
| sin | 15.6 | 16.1 | 14.9 | 6.47 | 8.43 |
| cos | 15.4 | 15.9 | 14.6 | 6.32 | 8.25 |
| tan | 29.0 | 30.4 | 27.8 | 12.8 | 10.2 |
| exp | 5.48 | 5.71 | 5.32 | 2.98 | 3.59 |
| exp2 | 7.3 | 7.58 | 7.22 | 2.38 | 41.6 |
| expm1 | 26.6 | 28.3 | 25.4 | 6.03 | 6.4 |
| ln | 22.7 | 24.1 | 23.5 | 3.56 | 3.97 |
| log2 | 26.0 | 27.2 | 25.2 | 5.92 | 7.61 |
| log10 | 26.1 | 27.3 | 24.8 | 7.21 | 4.25 |
| log1p | 25.2 | 26.5 | 24.8 | 9.03 | 6.46 |
| atan | 59.4 | 63.1 | 53.7 | 13.6 | 6.17 |
| asin | 88.6 | 93.8 | 82.5 | 9.99 | 10.8 |
| acos | 103.1 | 109.0 | 97.1 | 9.75 | 10.7 |
| sinh | 44.2 | 46.7 | 39.5 | 12.2 | 12.3 |
| cosh | 41.2 | 44.1 | 36.6 | 11.2 | 11.8 |
| tanh | 48.5 | 51.1 | 43.7 | 10.8 | 7.04 |
| cbrt | 41.8 | 44.5 | 36.6 | 6.82 | 42.3 |
| fast_sin | 10.6 | 11.1 | 10.2 | 10.5 | 8.4 |
| fast_cos | 10.7 | 11.0 | 10.2 | 10.5 | 8.43 |
| fast_exp | 4.34 | 4.33 | 3.76 |  |  |
| fast_ln | 9.71 | 9.94 | 9.13 |  |  |
| fast_atan | 10.0 | 10.2 | 7.05 | 7.14 | 6.33 |
| pow | 45.0 | 47.6 | 41.5 | 16.7 | 24.9 |
| atan2 | 71.9 | 75.3 | 62.5 | 19.2 | 17.0 |
| hypot | 38.4 | 39.5 | 27.3 | 3.23 | 4.39 |
| fmod | 12.8 | 12.5 | 11.6 | 11.9 | 7.45 |
| min | ~0 | ~0 | ~0 | ~0 | 5.59 |
| max | ~0 | ~0 | ~0 | ~0 | 5.9 |
| fast_pow | 29.5 | 31.4 | 28.1 |  |  |
| fast_atan2 | 21.9 | 22.9 | 14.6 |  |  |
| fma | 22.9 | 24.4 | ~0 | ~0 | 3.07 |
| lerp | 2.33 | 2.37 | 2.51 | 3.44 | -0.025 |
| sqrt_f32 | ~0 | ~0 | ~0 | ~0 | 0.665 |
| floor_f32 | 1.67 | 1.66 | ~0 | ~0 | 1.75 |
| sin_f32 | 16.4 | 16.9 | 15.5 | 3.62 | 8.43 |
| cos_f32 | 16.0 | 16.5 | 15.2 | 3.3 | 7.91 |
| exp_f32 | 6.43 | 6.81 | 6.17 | 2.29 | 2.84 |
| ln_f32 | 23.1 | 24.6 | 24.1 | 3.4 | 2.88 |
| tanh_f32 | 49.3 | 52.2 | 45.9 | 5.59 | 10.4 |
| atan_f32 | 60.8 | 64.6 | 56.0 | 12.1 | 5.29 |
| fast_sin_f32 | 8.5 | 8.65 | 8.62 |  |  |
| fast_cos_f32 | 8.24 | 8.73 | 8.76 |  |  |
| fast_exp_f32 | 5.69 | 5.85 | 5.77 |  |  |
| fast_ln_f32 | 8.35 | 8.73 | 8.6 |  |  |
| pow_f32 | 45.4 | 47.9 | 43.0 | 12.8 | 7.83 |
| atan2_f32 | 73.0 | 76.6 | 66.0 | 17.5 | 12.5 |
| fast_pow_f32 | 30.6 | 32.2 | 29.4 |  |  |
| fast_atan2_f32 | 22.9 | 24.0 | 15.1 |  |  |

## size

Bytes of code (`.text`), and milliseconds to build.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 |
|---|---:|---:|---:|---:|
| hello code | 3,170 | 3,202 | 4,482 | 4,418 |
| hello build ms | 57.0 | 62.4 | 77.7 | 76.1 |
| hashmap code | 7,362 | 6,786 | 7,938 | 7,874 |
| hashmap build ms | 78.0 | 83.9 | 95.4 | 93.1 |
| vec_and_sort code | 5,506 | 5,330 | 6,610 | 6,546 |
| vec_and_sort build ms | 67.9 | 72.9 | 82.3 | 83.6 |
| self_full_compiler code | 24,290 | 23,362 | 24,946 | 24,626 |
| self_full_compiler build ms | 174.3 | 189.4 | 226.7 | 230.7 |
| http_server code | 8,994 | 8,194 | 9,538 | 9,474 |
| http_server build ms | 86.2 | 99.1 | 107.7 | 103.6 |
| physics_bench code | 103,282 | 100,386 | 97,170 | 100,498 |
| physics_bench build ms | 318.8 | 343.6 | 369.0 | 406.3 |
| text_layout_bench code | 97,042 | 99,106 | 100,802 | 100,482 |
| text_layout_bench build ms | 588.3 | 655.1 | 655.6 | 687.6 |
| openpbr_bench code | 74,546 | 73,762 | 71,458 | 72,754 |
| openpbr_bench build ms | 282.9 | 311.0 | 332.9 | 357.6 |
| ui_showcase code | 234,546 | 228,786 | 225,394 | 225,650 |
| ui_showcase build ms | 856.6 | 975.0 | 969.8 | 1,079 |
| instrument_bench code | 642,146 | 636,130 | 626,226 | 621,298 |
| instrument_bench build ms | 1,419 | 1,582 | 1,705 | 1,745 |

## programs

Milliseconds to run, best of five, and bytes of code (`.text`).

| | 1.8.4 | 1.8.5 |
|---|---:|---:|
| synth_benchmark ms | 6,504 | 4,482 |
| synth_benchmark code | 315,426 | 310,802 |
| openpbr_bench ms | 500.4 | 380.6 |
| openpbr_bench code | 71,458 | 73,154 |
| instrument_bench ms | 5,915 | 4,830 |
| instrument_bench code | 626,226 | 619,698 |
| kit_bench ms | 485.8 | 403.9 |
| kit_bench code | 350,466 | 346,050 |
| camera_bench ms | 136.5 | 110.3 |
| camera_bench code | 42,610 | 43,266 |
| text_layout_bench ms | 484.0 | 473.5 |
| text_layout_bench code | 100,802 | 100,482 |
| anim_bench ms | 564.1 | 551.5 |
| anim_bench code | 61,650 | 61,490 |
| physics_bench ms | 33.3 | 30.9 |
| physics_bench code | 97,170 | 97,810 |
| nav_bench ms | 156.4 | 162.0 |
| nav_bench code | 124,018 | 124,098 |
| self_full_compiler ms | 27.3 | 14.0 |
| self_full_compiler code | 24,946 | 24,626 |

## build

A program of a million lines: seconds to check and to build, peak memory, bytes of code.

| | 1.8.1 |
|---|---:|
| check s | 8.28 |
| build s | 27.6 |
| build peak MB | 2,956 |
| code | 17,017,954 |
