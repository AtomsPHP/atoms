//! Inspect the guest without instantiating it, including its function types.
use super::artifact::GuestProfile;
use ValType::{F32, F64, I32, I64};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;
use wasmparser::{ExternalKind, FuncType, Operator, Parser, Payload, TypeRef, ValType, Validator};

const EXPORTS: &[(&str, &[ValType], &[ValType])] = &[
    ("atoms_abi", &[], &[I32]),
    ("atoms_alloc", &[I32], &[I32]),
    ("atoms_free", &[I32, I32], &[]),
    ("turn_start", &[I32, I32], &[I64]),
    ("turn_poll", &[I32, I32], &[I64]),
    ("tx_run", &[I32], &[I32]),
];

const TINYGO_EXPORTS: &[(&str, &[ValType], &[ValType])] = &[
    ("_initialize", &[], &[]),
    ("asyncify_start_unwind", &[I32], &[]),
    ("asyncify_stop_unwind", &[], &[]),
    ("asyncify_start_rewind", &[I32], &[]),
    ("asyncify_stop_rewind", &[], &[]),
    ("asyncify_get_state", &[], &[I32]),
    ("fminimum", &[F64, F64], &[F64]),
    ("fmaximum", &[F64, F64], &[F64]),
    ("fminimumf", &[F32, F32], &[F32]),
    ("fmaximumf", &[F32, F32], &[F32]),
];

fn check_type(
    types: &[FuncType],
    index: u32,
    name: &str,
    params: &[ValType],
    results: &[ValType],
) -> Result<()> {
    let ty = types.get(index as usize).context("missing function type")?;
    ensure!(
        ty.params() == params && ty.results() == results,
        "incorrect signature for {name}"
    );
    Ok(())
}

pub fn verify(bytes: &[u8], descriptor: &[u8], profile: GuestProfile) -> Result<()> {
    Validator::new()
        .validate_all(bytes)
        .context("invalid Wasm module")?;
    let tinygo = profile == GuestProfile::TinyGoReactorV1;
    let extra_exports = if tinygo { TINYGO_EXPORTS } else { &[] };
    let mut types = Vec::new();
    let mut funcs = Vec::new();
    let mut exports = BTreeSet::new();
    let mut descriptor_found = false;
    let mut memory = false;
    let mut abi_function = None;
    let mut function_index = 0;
    let mut abi_body_found = false;
    for part in Parser::new(0).parse_all(bytes) {
        match part? {
            Payload::TypeSection(reader) => {
                types = reader
                    .into_iter_err_on_gc_types()
                    .collect::<Result<_, _>>()?;
            }
            Payload::ImportSection(reader) => {
                for entry in reader {
                    let import = entry?;
                    let TypeRef::Func(index) = import.ty else {
                        bail!("only function imports are supported")
                    };
                    let (params, results): (&[ValType], &[ValType]) =
                        match (import.module, import.name) {
                            ("atoms", "sync") => (&[I32, I32], &[I64]),
                            ("atoms", "transaction") => (&[I32], &[I32]),
                            _ => bail!("unsupported Wasm import {}.{}", import.module, import.name),
                        };
                    check_type(&types, index, import.name, params, results)?;
                    funcs.push(index);
                    function_index += 1;
                }
            }
            Payload::FunctionSection(reader) => {
                funcs.extend(reader.into_iter().collect::<Result<Vec<_>, _>>()?);
            }
            Payload::MemorySection(reader) => {
                ensure!(reader.count() == 1, "expected a single linear memory");
                for ty in reader {
                    let ty = ty?;
                    ensure!(
                        !ty.memory64 && !ty.shared,
                        "expected unshared wasm32 memory"
                    );
                }
            }
            Payload::StartSection { .. } => bail!("guest startup belongs in turn_start"),
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export?;
                    if export.name == "memory" {
                        ensure!(
                            export.kind == ExternalKind::Memory && export.index == 0,
                            "invalid memory export"
                        );
                        memory = true;
                    } else if let Some(&(name, params, results)) = EXPORTS
                        .iter()
                        .chain(extra_exports)
                        .find(|e| e.0 == export.name)
                    {
                        ensure!(
                            export.kind == ExternalKind::Func,
                            "expected {name} function"
                        );
                        let index = *funcs
                            .get(export.index as usize)
                            .context("missing export function")?;
                        check_type(&types, index, name, params, results)?;
                        if name == "atoms_abi" {
                            abi_function = Some(export.index);
                        }
                        exports.insert(name);
                    } else {
                        bail!("unexpected Wasm export {}", export.name);
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                if Some(function_index) == abi_function {
                    if !tinygo {
                        let mut ops = body.get_operators_reader()?;
                        ensure!(
                            matches!(ops.read()?, Operator::I32Const { value: 1 })
                                && matches!(ops.read()?, Operator::End)
                                && ops.eof(),
                            "atoms_abi must return the constant 1"
                        );
                    }
                    abi_body_found = true;
                }
                function_index += 1;
            }
            Payload::CustomSection(s) if s.name() == "atoms.descriptor" => {
                ensure!(
                    !descriptor_found && s.data() == descriptor,
                    "embedded atoms.descriptor differs from supplied descriptor or occurs twice"
                );
                descriptor_found = true;
            }
            _ => {}
        }
    }
    ensure!(
        descriptor_found && memory,
        "missing atoms.descriptor section or memory export"
    );
    for (name, _, _) in EXPORTS {
        ensure!(exports.contains(name), "missing Wasm export {name}");
    }
    ensure!(
        !tinygo || exports.contains("_initialize"),
        "missing Wasm export _initialize"
    );
    ensure!(abi_body_found, "missing atoms_abi body");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::GuestProfile::{Release, TinyGoReactorV1};
    use super::verify;

    const GUEST: &str = r#"(module
        (@custom "atoms.descriptor" "fixture")
        (import "atoms" "sync" (func (param i32 i32) (result i64)))
        (memory (export "memory") 1)
        (func (export "atoms_abi") (result i32) i32.const 1)
        (func (export "atoms_alloc") (param i32) (result i32) i32.const 0)
        (func (export "atoms_free") (param i32 i32))
        (func (export "turn_start") (param i32 i32) (result i64) i64.const 0)
        (func (export "turn_poll") (param i32 i32) (result i64) i64.const 0)
        (func (export "tx_run") (param i32) (result i32) i32.const 0))"#;

    #[test]
    fn rejects_abi_and_capability_mismatches_without_running_the_guest() {
        verify(&wat::parse_str(GUEST).unwrap(), b"fixture", Release).unwrap();
        let extra = GUEST.replace(
            "(memory (export \"memory\") 1)",
            "(memory (export \"memory\") 1) (func (export \"helper\"))",
        );
        assert!(
            verify(&wat::parse_str(extra).unwrap(), b"fixture", Release)
                .unwrap_err()
                .to_string()
                .contains("unexpected Wasm export")
        );
        for (old, new, expected) in [
            (
                "\"atoms\" \"sync\"",
                "\"wasi_snapshot_preview1\" \"clock_time_get\"",
                "unsupported Wasm import",
            ),
            (
                "(export \"turn_poll\") (param i32 i32)",
                "(export \"turn_poll\") (param i32)",
                "incorrect signature",
            ),
            ("(export \"tx_run\")", "", "missing Wasm export"),
            (
                "(export \"atoms_abi\") (result i32) i32.const 1",
                "(export \"atoms_abi\") (result i32) i32.const 2",
                "atoms_abi must return",
            ),
        ] {
            let bytes = wat::parse_str(GUEST.replace(old, new)).unwrap();
            let error = verify(&bytes, b"fixture", Release).unwrap_err().to_string();
            assert!(error.contains(expected), "expected {expected}, got {error}");
        }
    }
    #[test]
    fn tinygo_profile_scopes_initializer_exports_and_abi_body() {
        let init = r#"(func (export "_initialize"))"#;
        let math = r#"(func (export "fminimumf") (param f32 f32) (result f32) local.get 0)"#;
        let make = |exports: &str| {
            let guest = GUEST.replace("(memory ", &format!("{exports} (memory "));
            let guest = guest.replace(
                "(result i32) i32.const 1)",
                "(result i32) i32.const 0 i32.eqz)",
            );
            wat::parse_str(&guest).unwrap()
        };

        let reactor = make(&format!("{init} {math}"));
        verify(&reactor, b"fixture", TinyGoReactorV1).unwrap();
        verify(&make(init), b"fixture", TinyGoReactorV1).unwrap();
        assert!(verify(&reactor, b"fixture", Release).is_err());
        assert!(verify(&reactor, b"different", TinyGoReactorV1).is_err());
        for (extras, expected) in [
            (String::new(), "missing Wasm export _initialize"),
            (
                r#"(func (export "_initialize") (param i32))"#.into(),
                "incorrect signature for _initialize",
            ),
            (
                format!(r#"{init} (func (export "fminimumf"))"#),
                "incorrect signature for fminimumf",
            ),
            (
                format!(r#"{init} (func (export "extra"))"#),
                "unexpected Wasm export extra",
            ),
            (
                format!("{init} (func $boot) (start $boot)"),
                "guest startup belongs in turn_start",
            ),
        ] {
            let err = verify(&make(&extras), b"fixture", TinyGoReactorV1).unwrap_err();
            assert!(err.to_string().contains(expected), "{err}");
        }
    }
}
