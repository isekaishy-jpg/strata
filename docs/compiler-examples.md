# Compiler examples in Strata

[Strata](../README.md) · [Toolchain guide](toolchain.md)

The [production compiler](../src/) is written in Rust. These programs explore individual compiler techniques in Strata. Each implements a small language or a particular stage of compilation.

Start with the [expression compiler](../examples/self_compiler.str) to follow a calculation from source text to a Windows executable. For a longer example, [self_full_compiler.str](../examples/self_full_compiler.str) combines parsing, type checking, optimization, register allocation and executable generation.

## Parsing and execution

| Topic | Examples |
| --- | --- |
| Tokens, precedence and expression trees | [Lexer](../examples/self_lexer.str) · [Evaluator](../examples/self_eval.str) |
| Variables, branches, loops and recursion | [Statements](../examples/self_lang.str) · [Functions](../examples/self_fn_compiler.str) |
| Records and type checking | [Structs](../examples/self_struct_compiler.str) · [Typed expressions](../examples/self_typed_compiler.str) |
| Modules and visibility | [Import graph](../examples/self_dag_compiler.str) · [Multi-module compiler](../examples/self_stage2_compiler.str) |
| Projects on disk | [CLI](../examples/self_cli_compiler.str) · [Directory traversal](../examples/self_loop_compiler.str) · [Manifest](../examples/self_manifest_compiler.str) |

## Code generation and linking

| Topic | Examples |
| --- | --- |
| Windows executables | [PE writer](../examples/self_pe_gen.str) · [PE inspector](../examples/pe_inspect.str) |
| Strings and DLL imports | [Console output](../examples/self_hello_compiler.str) · [External functions](../examples/self_extern_compiler.str) · [Multiple DLLs](../examples/self_multi_dll_compiler.str) |
| Libraries and object files | [DLL exports](../examples/self_dll_compiler.str) · [COFF objects](../examples/self_coff_compiler.str) · [Static archives](../examples/self_lib_compiler.str) |
| Runtime compilation | [JIT](../examples/self_jit.str) · [Callbacks](../examples/self_jit_callback.str) · [REPL](../examples/self_repl.str) |
| Dispatch and specialization | [Interfaces](../examples/self_iface_compiler.str) · [Generics](../examples/self_generic_compiler.str) · [Closures](../examples/self_closure_compiler.str) |
| Optimization and machine instructions | [Constant folding](../examples/self_opt_compiler.str) · [Register allocation](../examples/self_regalloc_compiler.str) · [Floating point](../examples/self_float_compiler.str) |
