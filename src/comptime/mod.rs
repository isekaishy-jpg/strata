//! Compile-time evaluation.
//!
//! Compile time runs Strata: a constant is an ordinary expression evaluated earlier, with
//! exactly the meaning it has when the program runs, and the checks a `--debug` build makes
//! always on. The type checker asks this module for every value it needs while compiling:
//! module-level `let`s, array lengths and repeat counts, reflection indexes, module-level
//! `assert`s, and the numbers it checks operations against. A value that needs code run is worked
//! out only when something uses it (`fixed`). Nothing else evaluates constants.

pub mod arith;
pub mod eval;
pub mod fixed;
pub mod interp;
pub mod kept;
pub mod value;

pub use eval::{EvalError, Evaluator};
pub use value::Value;
