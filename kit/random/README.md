# `kit.random`: keyed randomness

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/random/bag.str`).

Keyed, counter-based hierarchical randomness and game-design fairness policies for Strata.

Complements `std.rand` (which provides a simple stateful `Rng` for everyday sequential draws): `kit.random` makes every roll a pure function of a derived path `Key` and draw index, so results are identical regardless of evaluation order, sibling draw counts, or multithreading.

## Modules

- `kit.random.key`: `Key`, `Key.from_seed`, bijective `Key.derive` / `Key.derive_name`, `mix64`, `label` (FNV-1a 64), and exact Random123 `philox4x32_10`.
- `kit.random.stream`: `Stream` counter reader (`next_u32`, `next_u64`, unbiased `below`, `range`, 53-bit `unit_f64`, exact rational `chance(num, den)`, `chance_f64`, and `to_std_rng()` bridge to `std.rand.Rng`).
- `kit.random.bag`: Exact 24-round Swap-or-Not keyed permutation `perm(key, len, index)` and stateless marble `Bag` (caller stores only `draw_count: u64`; supports nested bags and exact cycle replay/rewind).
- `kit.random.pick`: Exact integer Vose `AliasTable` (`O(1)` draw) and Fenwick `WeightTree` (`O(log N)` dynamic updates, `pick`, and `take` without replacement).
- `kit.random.feel`: Progressive Probability (`prd_c_for`, `prd_roll`) and Fixed-Limit Pity with solved base rate (`pity_base_for`, `pity_roll`), storing only a caller-owned `misses: i64`.

## Verification

```powershell
.\target\release\strata.exe test kit\tests\random.str --both --no-cache
```
