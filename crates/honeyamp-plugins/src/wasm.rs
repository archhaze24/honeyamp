//! One-shot execution of import-free WebAssembly plugins.

use std::sync::{Arc, OnceLock};

use wasmi::{Config, EnforcedLimits, Engine, Instance, Module, Store, StoreLimitsBuilder};

use crate::{MAX_MESSAGE, MAX_MODULE};

const BASE_FUEL: u64 = 10_000_000;
const MAX_FUEL: u64 = 256_000_000;

// Compact service replies can expand into a hundred queue rows with metadata
// and actions. Allow more work per byte for the first 32 KiB. Large responses
// still have the same ceiling, even if a guest pads its continuation state.
fn fuel(bytes: usize) -> u64 {
    let compact = bytes.min(32 * 1024);
    (BASE_FUEL + 2048 * compact as u64 + 640 * (bytes - compact) as u64).min(MAX_FUEL)
}

const MAX_MEMORY: usize = 32 * 1024 * 1024;
const MAX_TABLE_ELEMENTS: usize = 65_536;

/// Pass opaque bytes to a fresh wasm32 instance. All guest allocations die with the store.
pub fn invoke(module: &[u8], request: &[u8]) -> Result<Vec<u8>, String> {
    if request.len() > MAX_MESSAGE {
        return Err("Plugin request too large".into());
    }
    compile(module)?.invoke(request)
}

/// Only compiled code survives a call. Each invocation gets its own store.
#[derive(Clone)]
pub(crate) struct Program(Module);

/// Share one compiled module for the lifetime of a source's live pages.
#[derive(Clone, Default)]
pub struct ModuleCache(Arc<OnceLock<Compiled>>);

struct Compiled {
    digest: [u8; 32],
    program: Result<Program, String>,
}

impl ModuleCache {
    pub(crate) fn program(&self, package: &crate::Package) -> Result<Program, String> {
        let saved = self.0.get_or_init(|| Compiled { digest: package.digest(), program: compile(package.payload()) });
        if saved.digest == package.digest() {
            saved.program.clone()
        } else {
            // A different package must never run the first provider's code.
            compile(package.payload())
        }
    }
}

pub(crate) fn compile(module: &[u8]) -> Result<Program, String> {
    if module.len() > MAX_MODULE {
        return Err("WebAssembly module too large".into());
    }
    let mut config = Config::default();
    config
        .consume_fuel(true)
        .set_max_recursion_depth(256)
        .set_max_stack_height(1024 * 1024)
        .wasm_multi_memory(false)
        .ignore_custom_sections(true)
        .enforced_limits(EnforcedLimits::strict());
    let engine = Engine::new(&config);
    let module = Module::new(&engine, module).map_err(|e| format!("Invalid WebAssembly: {e}"))?;
    if module.imports().next().is_some() {
        return Err("WebAssembly imports are forbidden".into());
    }

    Ok(Program(module))
}

impl Program {
    pub(crate) fn invoke(&self, request: &[u8]) -> Result<Vec<u8>, String> {
        if request.len() > MAX_MESSAGE {
            return Err("Plugin request too large".into());
        }
        let module = &self.0;
        let limits = StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(MAX_MEMORY)
            .tables(1)
            .table_elements(MAX_TABLE_ELEMENTS)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(module.engine(), limits);
        store.limiter(|limits| limits);
        // Instantiation runs the start function, which shares the call's fuel budget.
        store.set_fuel(fuel(request.len())).map_err(|e| e.to_string())?;
        let instance = Instance::new(&mut store, module, &[]).map_err(|e| e.to_string())?;
        let memory = instance.get_memory(&store, "memory").ok_or("Missing plugin memory")?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "honeyamp_alloc")
            .map_err(|_| "Missing or invalid honeyamp_alloc")?;
        let call = instance
            .get_typed_func::<(i32, i32), i64>(&store, "honeyamp_call")
            .map_err(|_| "Missing or invalid honeyamp_call")?;

        let len = request.len() as i32;
        let ptr = alloc.call(&mut store, len).map_err(|e| e.to_string())?;
        memory.write(&mut store, ptr as u32 as usize, request).map_err(|_| "Plugin request outside memory")?;
        let reply = call.call(&mut store, (ptr, len)).map_err(|e| e.to_string())? as u64;
        let offset = (reply >> 32) as usize;
        let size = reply as u32 as usize;
        if size > MAX_MESSAGE {
            return Err("Plugin reply too large".into());
        }
        memory
            .data(&store)
            .get(offset..)
            .and_then(|tail| tail.get(..size))
            .map(<[u8]>::to_vec)
            .ok_or_else(|| "Plugin reply outside memory".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(fields: &str, alloc: &str, call: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(module {fields}
                (memory (export "memory") 1)
                (func (export "honeyamp_alloc") (param i32) (result i32) {alloc})
                (func (export "honeyamp_call") (param i32 i32) (result i64) {call}))"#
        ))
        .unwrap()
    }

    fn stateful_echo() -> Vec<u8> {
        plugin(
            "",
            "i32.const 16",
            "i32.const 0 i32.load8_u if unreachable end
             i32.const 0 i32.const 1 i32.store8
             local.get 0 i64.extend_i32_u i64.const 32 i64.shl
             local.get 1 i64.extend_i32_u i64.or",
        )
    }

    #[test]
    fn passes_opaque_bytes_and_discards_guest_state() {
        let module = stateful_echo();
        let program = compile(&module).unwrap();
        for request in [b"\x00\xff!".as_slice(), b"", b"resume"] {
            assert_eq!(program.invoke(request).unwrap(), request);
        }
    }

    #[test]
    fn concurrent_page_loads_share_code_but_not_guest_memory() {
        let manifest =
            crate::Manifest::parse(br#"{"api":1,"id":"test","name":"Test","version":"1.0.0","runtime":"wasm"}"#)
                .unwrap();
        let module = stateful_echo();
        let package = crate::Package::build(&manifest, &module).unwrap();
        let modules = ModuleCache::default();
        std::thread::scope(|scope| {
            for i in 0..4 {
                let package = &package;
                let pages = modules.clone();
                scope.spawn(move || {
                    let program = pages.program(package).unwrap();
                    for j in 0..2 {
                        assert_eq!(program.invoke(&[i, j]).unwrap(), [i, j]);
                    }
                });
            }
        });
        assert_eq!(modules.0.get().unwrap().digest, package.digest());
    }

    #[test]
    fn allows_maximum_message_after_memory_growth() {
        let module = plugin(
            "",
            "i32.const 16 memory.grow drop i32.const 65536",
            "local.get 0 i64.extend_i32_u i64.const 32 i64.shl
             local.get 1 i64.extend_i32_u i64.or",
        );
        let request = vec![0x80; MAX_MESSAGE];
        assert_eq!(invoke(&module, &request).unwrap(), request);
    }

    #[test]
    fn rejects_invalid_modules_imports_and_missing_exports() {
        assert!(invoke(b"(module)", b"").is_err());
        assert!(invoke(&wat::parse_str("(module)").unwrap(), b"").is_err());
        let module = plugin(r#"(import "wasi_snapshot_preview1" "random_get" (func))"#, "i32.const 0", "i64.const 0");
        assert!(invoke(&module, b"").unwrap_err().contains("imports"));
    }

    #[test]
    fn bounds_inputs_and_guest_ranges() {
        assert!(invoke(&vec![0; MAX_MODULE + 1], b"").unwrap_err().contains("module too large"));
        let module = plugin("", "i32.const -1", "i64.const 0");
        assert!(invoke(&module, &vec![0; MAX_MESSAGE + 1]).unwrap_err().contains("request too large"));
        assert!(invoke(&module, b"x").unwrap_err().contains("outside"));
        for reply in ["0xffffffff00000002", "0x0000ffff00000002"] {
            let module = plugin("", "i32.const 0", &format!("i64.const {reply}"));
            assert!(invoke(&module, b"").unwrap_err().contains("outside"));
        }
        let module = plugin("", "i32.const 0", "i64.const 0xffffffff");
        assert!(invoke(&module, b"").unwrap_err().contains("reply too large"));
    }

    #[test]
    fn scales_work_for_large_replies_up_to_a_fixed_ceiling() {
        assert_eq!(fuel(0), BASE_FUEL);
        let boundary = 32 * 1024;
        assert!(fuel(boundary - 1) < fuel(boundary));
        assert!(fuel(boundary) < fuel(boundary + 1));
        assert!(fuel(boundary + 1) < MAX_FUEL);
        assert_eq!(fuel(MAX_MESSAGE), MAX_FUEL);
        let module = plugin(
            "",
            "i32.const 0",
            "i32.const 4000000 local.set 0
             loop local.get 0 i32.const 1 i32.sub local.tee 0 br_if 0 end
             i64.const 0",
        );
        let program = compile(&module).unwrap();
        for _ in 0..2 {
            assert!(program.invoke(b"").unwrap_err().contains("fuel"));
            assert!(program.invoke(&vec![0; 65536]).is_ok());
        }
    }

    #[test]
    #[ignore = "requires the release Wasm Echo example"]
    fn handles_a_large_unicode_catalog_in_the_rust_sdk() {
        use serde_json::{Value, json};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
        let module = std::fs::read(target.join("wasm32-unknown-unknown/release/examples/echo.wasm")).unwrap();
        let track = json!({"title":"Музыка","artist":"夏","duration_ms":100000,"id":123});
        let params = json!({"tracks":vec![track; 5200]});
        let request = serde_json::to_vec(&json!({"api":1,"method":"echo","params":params})).unwrap();
        assert!((321 * 1024..512 * 1024).contains(&request.len()));
        let reply = invoke(&module, &request).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap()["result"], params);
    }

    #[test]
    fn meters_start_allocator_and_call() {
        let spin = "(loop br 0) unreachable";
        for module in [
            plugin(&format!("(func $start {spin}) (start $start)"), "i32.const 0", "i64.const 0"),
            plugin("", spin, "i64.const 0"),
            plugin("", "i32.const 0", spin),
        ] {
            let error = invoke(&module, b"").unwrap_err();
            assert!(error.contains("fuel"), "{error}");
        }
    }

    #[test]
    fn bounds_resources_and_returns_traps() {
        for (fields, call) in [
            ("", "unreachable"),
            ("(func $f call $f)", "call $f i64.const 0"),
            ("", "i32.const 512 memory.grow drop i64.const 0"),
            ("(table 65537 funcref)", "i64.const 0"),
            ("(table 1 funcref) (table 1 funcref)", "i64.const 0"),
        ] {
            assert!(invoke(&plugin(fields, "i32.const 0", call), b"").is_err());
        }
    }
}
