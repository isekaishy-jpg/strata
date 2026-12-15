# `kit.anim` Coordinate & Math Conventions

| Property | Convention |
|---|---|
| **Units** | Length: **meters (m)**, Time: **seconds (s)**, Angles: **radians (rad)**. |
| **Coordinate System** | **Right-handed, Y-up** (`+X` right, `+Y` up, `+Z` forward; `+X × +Y = +Z`), matching glTF 2.0 (§3.4) and `kit.physics`. |
| **Positive Rotation** | Right-hand rule around each axis (counter-clockwise looking down `-axis` toward origin). |
| **Quaternion Layout** | `Quat { x, y, z, w }` (vector part `(x, y, z)`, scalar `w`), unit length; identity is `(0, 0, 0, 1)`. Matches glTF 2.0 `rotation` accessor layout (`[x, y, z, w]`). |
| **Vector & Matrix Multiplication** | **Column-vector convention**: `p' = M * p`, hierarchy composition is `global = parent * local`, TRS composition is `M = T * R * S` (scale first, then rotate, then translate). |
| **Internal `Mat4` Storage** | `kit.math.linalg.Mat4` stores **row-major** `m[row * 4 + col]` with translation in column 3 (`m[3], m[7], m[11]`). |
| **glTF / Engine `f32` Boundary** | `mat4_to_col_f32` exports **column-major** `[16]f32` (`out[col * 4 + row]`, translation at indices `12, 13, 14`), matching glTF 2.0 (§3.7.2) and Vulkan/GLSL `mat4`. `mat4_to_row_f32` exports row-major `[16]f32`. Both transform column vectors to the exact same point. |
| **Normals & Shear** | Hierarchy evaluation keeps full `Mat4` (never silently approximating rotated nonuniform scale as TRS). Normals transform by the inverse-transpose (cofactor matrix) of the upper-left 3×3 (`mat4_transform_normal`) and re-normalize; singular matrices return `null` from `mat4_inverse`. |
| **Degenerate / Nonfinite Handling** | `Quat.normalize` returns identity on zero/nonfinite length; `slerp`/`nlerp` negate `b` when `dot(a, b) < 0` for shortest-path continuity (`q` vs `-q`) and fall back to `nlerp` when `dot > 0.9995`; `from_between_vectors` picks an orthogonal fallback axis for 180° opposite vectors. |
