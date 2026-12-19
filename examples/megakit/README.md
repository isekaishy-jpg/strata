# `plane`: a megakit

Three kits released as one (a megakit: see [SPEC.md](../../SPEC.md#projects-workspaces-and-kits)), and a program beside them:

| Member | Modules | Uses |
| --- | --- | --- |
| `point` | `kit.plane.point.point`: a point, adding points, the square of a distance | nothing |
| `shape` | `kit.plane.shape.shape`: rectangles and circles, and the points they hold | `point` |
| `draw` | `kit.plane.draw.draw`: shapes drawn as a grid of text | `point`, `shape` |
| `demo` | a program that draws a picture; not released | `draw` |

Here, in its folder:

```powershell
strata test --both
strata run -p demo
```

To release it, pack it and install it; the pack records what each kit uses:

```powershell
strata kit pack . -o ..\plane-1.0
strata kit install ..\plane-1.0
```

A program then takes the whole, or one kit and what that kit uses:

```toml
[dependencies]
plane = "1.0"            # point, shape and draw
"plane.shape" = "1.0"    # or: shape, and point, which it uses
```
