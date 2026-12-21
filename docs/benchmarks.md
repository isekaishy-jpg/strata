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
| sum_i64 | 237.0 | 206.3 | 180.0 | 182.4 | 117.5 | 98.2 | 116.7 | 164.1 | 14,874 |
| dot_f64 | 296.8 | 331.5 | 305.8 | 303.2 | 289.0 | 288.5 | 286.2 | 287.6 | 14,337 |
| fib | 134.4 | 157.6 | 124.9 | 126.8 | 92.9 | 90.0 | 86.5 | 91.8 | 6,973 |
| sieve | 208.7 | 216.7 | 185.2 | 189.5 | 173.2 | 166.7 | 174.3 | 163.4 | 9,506 |
| matmul | 112.8 | 119.3 | 113.2 | 111.4 | 105.5 | 104.2 | 107.8 | 102.2 | 9,787 |
| count | 142.8 | 160.2 | 154.5 | 154.6 | 145.3 | 27.6 | 144.0 | 108.1 | 6,146 |
| count_random | 144.0 | 161.0 | 152.8 | 154.0 | 142.6 | 27.5 | 140.9 | 106.7 | 10,178 |
| particles | 62.0 | 59.4 | 54.1 | 53.8 | 44.2 | 67.0 | 43.2 | 44.2 | 7,754 |
| collatz | 319.3 | 336.3 | 318.7 | 323.9 | 213.5 | 206.0 | 200.8 | 212.5 | 19,767 |
| bubble | 54.4 | 33.5 | 31.8 | 32.0 | 31.2 | 33.0 | 23.8 | 23.7 | 4,223 |
| call_two_floats | 1.33 | 1.26 | 1.21 | 1.22 | 1.24 | 1.21 | 1.18 | 1.25 | 140.9 |
| call_three_floats | 1.1 | 1.4 | 1.33 | 1.37 | 1.57 | 1.34 | 1.34 | 1.25 | 172.8 |
| record_equal | 1.59 | 1.46 | 1.4 | 1.42 | 1.38 | 1.39 | 1.21 | 0.883 | 105.9 |
| fields_equal | 1.32 | 1.2 | 1.15 | 1.14 | 1.39 | 1.38 | 1.19 | 1.16 | 118.7 |
| find_1024 | 42.5 | 43.2 | 41.6 | 42.0 | 7.29 | 7.31 | 6.04 | 6.03 | 1,233 |
| count_word |  |  | 45.7 | 33.6 | 30.4 | 16.6 | 31.3 | 73.9 | 21,610 |
| hash_word |  |  | 45.1 | 44.9 | 45.1 | 45.6 | 45.7 | 45.1 | 23,204 |
| find_word |  |  | 39.4 | 30.9 | 31.3 | 26.7 | 23.9 | 23.5 | 20,731 |
| same_word |  |  | 52.6 | 52.4 | 70.6 | 53.7 | 39.8 | 39.0 | 70,175 |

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
| sqrt | 0.435 | 0.385 | 0.454 | 0.415 | 3.17 |
| abs | ~0 | ~0 | ~0 | ~0 | 0.445 |
| floor | 1.47 | 1.37 | ~0 | ~0 | 1.72 |
| ceil | 1.47 | 1.36 | ~0 | ~0 | 1.89 |
| round | 6.43 | 6.53 | ~0 | ~0 | 14.5 |
| trunc | 0.946 | 0.992 | ~0 | ~0 | 6.2 |
| sin | 15.6 | 16.1 | 14.9 | 6.22 | 8.1 |
| cos | 15.4 | 15.9 | 14.6 | 6.09 | 7.86 |
| tan | 29.0 | 30.4 | 27.8 | 12.2 | 9.63 |
| exp | 5.48 | 5.71 | 5.32 | 2.92 | 3.56 |
| exp2 | 7.3 | 7.58 | 7.22 | 2.36 | 40.5 |
| expm1 | 26.6 | 28.3 | 25.4 | 5.88 | 6.52 |
| ln | 22.7 | 24.1 | 23.5 | 3.55 | 3.95 |
| log2 | 26.0 | 27.2 | 25.2 | 6.17 | 7.51 |
| log10 | 26.1 | 27.3 | 24.8 | 7.46 | 4.22 |
| log1p | 25.2 | 26.5 | 24.8 | 9.17 | 6.45 |
| atan | 59.4 | 63.1 | 53.7 | 13.8 | 6.11 |
| asin | 88.6 | 93.8 | 82.5 | 9.93 | 10.4 |
| acos | 103.1 | 109.0 | 97.1 | 9.16 | 10.3 |
| sinh | 44.2 | 46.7 | 39.5 | 11.9 | 12.4 |
| cosh | 41.2 | 44.1 | 36.6 | 11.4 | 12.3 |
| tanh | 48.5 | 51.1 | 43.7 | 10.9 | 7.08 |
| cbrt | 41.8 | 44.5 | 36.6 | 7.03 | 41.6 |
| fast_sin | 10.6 | 11.1 | 10.2 | 10.3 | 8.27 |
| fast_cos | 10.7 | 11.0 | 10.2 | 10.0 | 8.12 |
| fast_exp | 4.34 | 4.33 | 3.76 |  |  |
| fast_ln | 9.71 | 9.94 | 9.13 |  |  |
| fast_atan | 10.0 | 10.2 | 7.05 | 6.95 | 6.02 |
| pow | 45.0 | 47.6 | 41.5 | 16.4 | 23.8 |
| atan2 | 71.9 | 75.3 | 62.5 | 18.1 | 16.5 |
| hypot | 38.4 | 39.5 | 27.3 | 3.18 | 4.26 |
| fmod | 12.8 | 12.5 | 11.6 | 11.6 | 7.12 |
| min | ~0 | ~0 | ~0 | 0.24 | 5.75 |
| max | ~0 | ~0 | ~0 | 0.238 | 5.6 |
| fast_pow | 29.5 | 31.4 | 28.1 |  |  |
| fast_atan2 | 21.9 | 22.9 | 14.6 |  |  |
| fma | 22.9 | 24.4 | ~0 | ~0 | 3.04 |
| lerp | 2.33 | 2.37 | 2.51 | 3.39 | -0.064 |
| sqrt_f32 | ~0 | ~0 | ~0 | ~0 | 0.661 |
| floor_f32 | 1.67 | 1.66 | ~0 | ~0 | 1.73 |
| sin_f32 | 16.4 | 16.9 | 15.5 | 3.5 | 8.47 |
| cos_f32 | 16.0 | 16.5 | 15.2 | 3.3 | 7.72 |
| exp_f32 | 6.43 | 6.81 | 6.17 | 2.24 | 2.79 |
| ln_f32 | 23.1 | 24.6 | 24.1 | 3.41 | 2.95 |
| tanh_f32 | 49.3 | 52.2 | 45.9 | 5.71 | 10.9 |
| atan_f32 | 60.8 | 64.6 | 56.0 | 12.4 | 5.41 |
| fast_sin_f32 | 8.5 | 8.65 | 8.62 |  |  |
| fast_cos_f32 | 8.24 | 8.73 | 8.76 |  |  |
| fast_exp_f32 | 5.69 | 5.85 | 5.77 |  |  |
| fast_ln_f32 | 8.35 | 8.73 | 8.6 |  |  |
| pow_f32 | 45.4 | 47.9 | 43.0 | 13.2 | 8.03 |
| atan2_f32 | 73.0 | 76.6 | 66.0 | 17.5 | 12.1 |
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
| synth_benchmark ms | 6,504 | 4,538 |
| synth_benchmark code | 315,426 | 311,826 |
| openpbr_bench ms | 500.4 | 391.6 |
| openpbr_bench code | 71,458 | 72,754 |
| instrument_bench ms | 5,915 | 4,893 |
| instrument_bench code | 626,226 | 621,298 |
| kit_bench ms | 485.8 | 416.5 |
| kit_bench code | 350,466 | 347,778 |
| camera_bench ms | 136.5 | 113.8 |
| camera_bench code | 42,610 | 44,930 |
| text_layout_bench ms | 484.0 | 471.9 |
| text_layout_bench code | 100,802 | 100,482 |
| anim_bench ms | 564.1 | 563.4 |
| anim_bench code | 61,650 | 61,362 |
| physics_bench ms | 33.3 | 34.0 |
| physics_bench code | 97,170 | 100,498 |
| nav_bench ms | 156.4 | 159.0 |
| nav_bench code | 124,018 | 126,466 |
| self_full_compiler ms | 27.3 | 27.7 |
| self_full_compiler code | 24,946 | 24,626 |

## build

A program of a million lines: seconds to check and to build, peak memory, bytes of code.

| | 1.8.1 |
|---|---:|
| check s | 8.28 |
| build s | 27.6 |
| build peak MB | 2,956 |
| code | 17,017,954 |
