# Win64 binding coverage

Generated from windows-sys 0.61.2 with all features selected.
Counts are namespace declarations. Architecture-specific alternatives appear in the excluded column.

| Kind | Emitted | Excluded |
| --- | ---: | ---: |
| function | 18472 | 1778 |
| type | 9307 | 19 |
| struct | 12790 | 213 |
| union | 1487 | 13 |
| const | 124599 | 0 |

The constant count includes 6193 NUL-terminated text arrays. Pass `^NAME[0]` to an API expecting a string pointer.
A pointer the metadata marks as one to an array is `?^T`, a row; any other is `?*T`, whether or not Windows reads more than one.
Constants sharing a name with a type have the suffix `_VALUE`.
Flags and enums are distinct integer types with typed constants (638 flags, 4239 enums); 366 enums only ever passed to Windows by value, counting on from 0 or 1, are choices.

Direct extern calls and callback types use typed by-value records. Callback types are `extern fn` and interface methods `extern com fn`: they follow the Windows x64 convention, which Strata applies to records passed and returned by value. A Strata function named where one is expected is wrapped as needed.
For C variadic arguments, explicitly widen an f32 to f64 and promote 8- or 16-bit integers to i32. Diverging Windows functions have a void return in Strata.

See [unsupported.tsv](unsupported.tsv) for every exclusion.
