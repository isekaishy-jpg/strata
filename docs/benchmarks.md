# Benchmarks

Strata beside itself, one version to a column, and beside other languages doing the same work. Written by
`python -I tools/measure.py --table` from `tests/measure/results.jsonl`: record a version with
`python -I tools/measure.py --record "<version>"`, then write this again. Each value is the best of
several runs; how each is measured is said at the top of `tools/measure.py`.

Machine: Intel(R) Core(TM) i5-9600K CPU @ 3.70GHz, 6 threads, Windows 10.0.19045.

## kernels

Milliseconds; nanoseconds a call or an item for `call_*`, `*_equal` and `find_1024`.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | 1.9.0 | rust | rust v3 | c | zig | python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| sum_i64 | 273.1 | 206.3 | 180.0 | 188.1 | 197.8 | 142.2 | 103.5 | 122.9 | 188.1 | 17,042 |
| dot_f64 | 343.9 | 331.5 | 305.8 | 317.5 | 314.6 | 292.8 | 289.8 | 288.6 | 291.5 | 14,289 |
| fib | 211.2 | 157.6 | 124.9 | 128.8 | 130.9 | 93.1 | 91.3 | 85.5 | 97.2 | 7,179 |
| sieve | 234.0 | 216.7 | 185.2 | 196.2 | 207.2 | 191.1 | 176.7 | 173.2 | 189.7 | 9,563 |
| matmul | 127.5 | 119.3 | 113.2 | 110.1 | 112.8 | 103.0 | 102.1 | 108.1 | 100.2 | 9,453 |
| count | 160.4 | 160.2 | 154.5 | 158.3 | 159.3 | 146.7 | 28.1 | 143.7 | 110.5 | 6,075 |
| count_random | 1,095 | 161.0 | 152.8 | 158.3 | 158.0 | 146.9 | 28.1 | 143.6 | 113.0 | 9,213 |
| particles | 69.1 | 59.4 | 54.1 | 56.2 | 56.1 | 45.6 | 67.8 | 44.5 | 46.2 | 7,256 |
| collatz | 499.1 | 336.3 | 318.7 | 209.6 | 209.4 | 218.6 | 207.7 | 201.0 | 215.9 | 19,087 |
| bubble | 51.3 | 33.5 | 31.8 | 33.2 | 33.3 | 32.0 | 33.5 | 23.1 | 24.2 | 3,991 |
| call_two_floats | 1.44 | 1.26 | 1.21 | 1.23 | 1.23 | 1.26 | 1.23 | 1.19 | 1.32 | 140.4 |
| call_three_floats | 2.14 | 1.4 | 1.33 | 1.37 | 1.38 | 1.61 | 1.34 | 1.34 | 1.31 | 161.2 |
| record_equal | 19.9 | 1.46 | 1.4 | 1.46 | 1.46 | 1.44 | 1.41 | 1.19 | 0.919 | 72.9 |
| fields_equal | 4.33 | 1.2 | 1.15 | 1.19 | 1.19 | 1.46 | 1.41 | 1.18 | 1.21 | 115.8 |
| find_1024 | 47.7 | 43.2 | 41.6 | 42.8 | 42.8 | 7.68 | 7.42 | 6.04 | 6.28 | 1,125 |
| count_word |  |  | 45.7 | 34.6 | 34.5 | 31.8 | 16.1 | 31.5 | 75.8 | 21,541 |
| hash_word |  |  | 45.1 | 46.8 | 46.6 | 46.7 | 46.0 | 46.0 | 46.7 | 23,233 |
| find_word |  |  | 39.4 | 31.8 | 31.9 | 31.9 | 27.2 | 24.0 | 24.7 | 20,658 |
| same_word |  |  | 52.6 | 54.6 | 54.7 | 72.2 | 54.5 | 39.8 | 40.8 | 66,688 |

## layouts

Nanoseconds a particle or a sphere.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | 1.9.0 | by hand |
|---|---:|---:|---:|---:|---:|---:|
| particle_3_in | 1.37 | 1.12 | 1.05 | 1.05 | 1.05 | 0.627 |
| particle_4_in | 1.78 | 1.46 | 1.38 | 1.38 | 1.37 | 0.497 |
| particle_block8_in | 1.7 | 1.34 | 1.26 | 1.27 | 1.26 | 0.279 |
| particle_slices_in | 2.14 | 1.75 | 1.65 | 1.64 | 1.66 | 0.287 |
| particle_3_out | 2.28 | 2.18 | 1.95 | 1.96 | 1.96 | 1.88 |
| particle_4_out | 3.04 | 2.91 | 2.63 | 2.64 | 2.64 | 2.35 |
| particle_block8_out | 2.23 | 2.06 | 1.85 | 1.86 | 1.86 | 1.49 |
| particle_slices_out | 2.45 | 1.99 | 1.81 | 1.81 | 1.82 | 1.57 |
| cull_one_in | 13.6 | 11.2 | 10.6 | 10.7 | 10.7 | 1.04 |
| cull_block8_in | 28.5 | 23.0 | 21.7 | 21.7 | 21.7 | 0.683 |
| cull_one_out | 14.8 | 12.1 | 11.5 | 11.4 | 11.4 | 1.25 |
| cull_block8_out | 28.8 | 23.5 | 22.0 | 22.1 | 22.4 | 0.984 |
| particle_3_arr_in |  |  |  | 0.734 | 0.737 |  |
| particle_4_arr_in |  |  |  | 0.494 | 0.496 |  |
| particle_block8_arr_in |  |  |  | 0.239 | 0.243 |  |
| particle_3_arr_out |  |  |  | 1.87 | 1.88 |  |
| particle_4_arr_out |  |  |  | 2.37 | 2.42 |  |
| particle_block8_arr_out |  |  |  | 1.48 | 1.48 |  |
| cull_block8_arr_in |  |  |  | 3.75 | 3.82 |  |
| cull_block8_mask_in |  |  |  | 1.49 | 1.5 |  |
| cull_block8_arr_out |  |  |  | 3.82 | 3.83 |  |
| cull_block8_mask_out |  |  |  | 1.53 | 1.54 |  |
| cull_kit_one_in |  |  |  |  | 2.32 |  |
| cull_kit_block8_in |  |  |  |  | 1.08 |  |
| cull_kit_list8_in |  |  |  |  | 1.72 |  |
| cull_kit_box8_in |  |  |  |  | 1.73 |  |
| cull_kit_one_out |  |  |  |  | 2.37 |  |
| cull_kit_block8_out |  |  |  |  | 1.24 |  |
| cull_kit_list8_out |  |  |  |  | 2.56 |  |
| cull_kit_box8_out |  |  |  |  | 2 |  |

## math

Nanoseconds a call. `ucrtbase` is the C runtime's function of the same name. ~0: written in place as instructions, too small to measure.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | 1.9.0 | ucrtbase |
|---|---:|---:|---:|---:|---:|---:|
| sqrt | 0.453 | 0.385 | 0.454 | 0.462 | 0.454 | 3.18 |
| abs | 0.453 | ~0 | ~0 | ~0 | ~0 | 0.455 |
| floor | 4.41 | 1.37 | ~0 | ~0 | ~0 | 1.73 |
| ceil | 4.6 | 1.36 | ~0 | ~0 | ~0 | 1.93 |
| round | 8.46 | 6.53 | ~0 | ~0 | ~0 | 14.9 |
| trunc | 3.08 | 0.992 | ~0 | ~0 | ~0 | 6.47 |
| sin | 28.4 | 16.1 | 14.9 | 6.47 | 6.41 | 8.45 |
| cos | 27.3 | 15.9 | 14.6 | 6.32 | 6.31 | 8.17 |
| tan | 51.7 | 30.4 | 27.8 | 12.8 | 12.6 | 10.2 |
| exp | 14.3 | 5.71 | 5.32 | 2.98 | 3.05 | 3.6 |
| exp2 | 14.5 | 7.58 | 7.22 | 2.38 | 2.39 | 41.4 |
| expm1 | 42.4 | 28.3 | 25.4 | 6.03 | 6 | 6.4 |
| ln | 33.0 | 24.1 | 23.5 | 3.56 | 3.57 | 3.95 |
| log2 | 49.0 | 27.2 | 25.2 | 5.92 | 5.9 | 7.57 |
| log10 | 49.0 | 27.3 | 24.8 | 7.21 | 7.23 | 4.28 |
| log1p | 44.7 | 26.5 | 24.8 | 9.03 | 9.05 | 6.45 |
| atan | 84.6 | 63.1 | 53.7 | 13.6 | 13.6 | 6.15 |
| asin | 121.4 | 93.8 | 82.5 | 9.99 | 9.95 | 10.6 |
| acos | 143.3 | 109.0 | 97.1 | 9.75 | 9.63 | 10.4 |
| sinh | 68.8 | 46.7 | 39.5 | 12.2 | 12.0 | 12.3 |
| cosh | 61.6 | 44.1 | 36.6 | 11.2 | 11.1 | 12.3 |
| tanh | 70.0 | 51.1 | 43.7 | 10.8 | 10.7 | 7.11 |
| cbrt | 54.2 | 44.5 | 36.6 | 6.82 | 6.67 | 41.4 |
| fast_sin | 16.9 | 11.1 | 10.2 | 10.5 |  |  |
| fast_cos | 16.1 | 11.0 | 10.2 | 10.5 |  |  |
| fast_exp | 8.25 | 4.33 | 3.76 |  |  |  |
| fast_ln | 16.2 | 9.94 | 9.13 |  |  |  |
| fast_atan | 15.9 | 10.2 | 7.05 | 7.14 | 7.07 | 6.22 |
| pow | 80.9 | 47.6 | 41.5 | 16.7 | 16.5 | 24.4 |
| atan2 | 102.9 | 75.3 | 62.5 | 19.2 | 18.9 | 16.8 |
| hypot | 55.6 | 39.5 | 27.3 | 3.23 | 3.25 | 4.26 |
| fmod | 14.5 | 12.5 | 11.6 | 11.9 | 11.9 | 7.54 |
| min | 3.67 | ~0 | ~0 | ~0 | ~0 | 5.87 |
| max | 3.71 | ~0 | ~0 | ~0 | ~0 | 5.88 |
| fast_pow | 41.3 | 31.4 | 28.1 |  |  |  |
| fast_atan2 | 27.7 | 22.9 | 14.6 |  |  |  |
| fma | 40.5 | 24.4 | ~0 | ~0 | ~0 | 3.08 |
| lerp | 5.8 | 2.37 | 2.51 | 3.44 | 3.43 |  |
| sqrt_f32 | ~0 | ~0 | ~0 | ~0 | ~0 | 0.664 |
| floor_f32 | 4.57 | 1.66 | ~0 | ~0 | ~0 | 1.73 |
| sin_f32 | 28.8 | 16.9 | 15.5 | 3.62 | 3.46 | 8.32 |
| cos_f32 | 27.9 | 16.5 | 15.2 | 3.3 | 3.38 | 7.89 |
| exp_f32 | 14.7 | 6.81 | 6.17 | 2.29 | 2.29 | 2.78 |
| ln_f32 | 33.8 | 24.6 | 24.1 | 3.4 | 3.34 | 2.87 |
| tanh_f32 | 71.2 | 52.2 | 45.9 | 5.59 | 5.73 | 10.5 |
| atan_f32 | 85.1 | 64.6 | 56.0 | 12.1 | 12.0 | 5.32 |
| fast_sin_f32 | 13.1 | 8.65 | 8.62 |  |  |  |
| fast_cos_f32 | 11.8 | 8.73 | 8.76 |  |  |  |
| fast_exp_f32 | 9.09 | 5.85 | 5.77 |  |  |  |
| fast_ln_f32 | 14.0 | 8.73 | 8.6 |  |  |  |
| pow_f32 | 80.9 | 47.9 | 43.0 | 12.8 | 12.8 | 7.79 |
| atan2_f32 | 102.9 | 76.6 | 66.0 | 17.5 | 17.2 | 12.1 |
| fast_pow_f32 | 42.3 | 32.2 | 29.4 |  |  |  |
| fast_atan2_f32 | 28.7 | 24.0 | 15.1 |  |  |  |

## size

Bytes of code (`.text`), and milliseconds to build.

| | 1.8.1 | 1.8.2 | 1.8.4 | 1.8.5 | 1.9.0 |
|---|---:|---:|---:|---:|---:|
| hello code | 3,554 | 3,202 | 4,482 | 4,418 | 4,418 |
| hello build ms | 61.1 | 62.4 | 77.7 | 76.1 | 67.8 |
| hashmap code | 8,626 | 6,786 | 7,938 | 7,874 | 7,874 |
| hashmap build ms | 82.1 | 83.9 | 95.4 | 93.1 | 98.3 |
| vec_and_sort code | 6,274 | 5,330 | 6,610 | 6,546 | 6,546 |
| vec_and_sort build ms | 71.4 | 72.9 | 82.3 | 83.6 | 80.1 |
| self_full_compiler code | 25,714 | 23,362 | 24,946 | 24,626 | 24,626 |
| self_full_compiler build ms | 176.9 | 189.4 | 226.7 | 230.7 | 219.3 |
| http_server code | 10,866 | 8,194 | 9,538 | 9,474 | 9,474 |
| http_server build ms | 90.9 | 99.1 | 107.7 | 103.6 | 102.1 |
| physics_bench code | 142,002 | 100,386 | 97,170 | 100,498 | 101,538 |
| physics_bench build ms | 302.2 | 343.6 | 369.0 | 406.3 | 428.2 |
| text_layout_bench code | 164,978 | 99,106 | 100,802 | 100,482 | 100,418 |
| text_layout_bench build ms | 616.9 | 655.1 | 655.6 | 687.6 | 693.5 |
| openpbr_bench code | 111,986 | 73,762 | 71,458 | 72,754 | 73,698 |
| openpbr_bench build ms | 330.7 | 311.0 | 332.9 | 357.6 | 362.1 |
| ui_showcase code | 337,634 | 228,786 | 225,394 | 225,650 | 227,410 |
| ui_showcase build ms | 983.8 | 975.0 | 969.8 | 1,079 | 1,053 |
| instrument_bench code | 817,794 | 636,130 | 626,226 | 621,298 | 620,338 |
| instrument_bench build ms | 1,190 | 1,582 | 1,705 | 1,745 | 1,899 |

## programs

Milliseconds to run, best of five, and bytes of code (`.text`).

| | 1.8.4 | 1.8.5 | 1.9.0 |
|---|---:|---:|---:|
| synth_benchmark ms | 6,504 | 4,482 | 4,848 |
| synth_benchmark code | 315,426 | 310,802 | 310,354 |
| openpbr_bench ms | 500.4 | 380.6 | 392.4 |
| openpbr_bench code | 71,458 | 73,154 | 73,698 |
| instrument_bench ms | 5,915 | 4,830 | 5,141 |
| instrument_bench code | 626,226 | 619,698 | 620,338 |
| kit_bench ms | 485.8 | 403.9 | 401.1 |
| kit_bench code | 350,466 | 346,050 | 345,666 |
| camera_bench ms | 136.5 | 110.3 | 115.6 |
| camera_bench code | 42,610 | 43,266 | 42,610 |
| text_layout_bench ms | 484.0 | 473.5 | 490.0 |
| text_layout_bench code | 100,802 | 100,482 | 100,418 |
| anim_bench ms | 564.1 | 551.5 | 540.1 |
| anim_bench code | 61,650 | 61,490 | 61,698 |
| physics_bench ms | 33.3 | 30.9 | 28.5 |
| physics_bench code | 97,170 | 97,810 | 101,538 |
| nav_bench ms | 156.4 | 162.0 | 165.7 |
| nav_bench code | 124,018 | 124,098 | 124,834 |
| self_full_compiler ms | 27.3 | 14.0 | 14.0 |
| self_full_compiler code | 24,946 | 24,626 | 24,626 |

## build

A program of a million lines: seconds to check and to build, peak memory, bytes of code.

| | 1.8.1 |
|---|---:|
| check s | 8.66 |
| build s | 38.1 |
| build peak MB | 2,955 |
| code | 27,897,954 |
