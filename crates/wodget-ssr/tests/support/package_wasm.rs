//! Test host for the two pinned, zero-import, synchronous package modules.
use sha2::{Digest, Sha256};
use wasmi::{Engine, Instance, Linker, Module, Store};
use wodget::{
    language::stdlib,
    providers::neutral::{doc_markdown, sankey},
};
use wodget_ssr::{SsrCapabilityRegistry, WasmCapabilityFactory, WasmCapabilityInstance};

pub(super) fn registry(editor: bool) -> SsrCapabilityRegistry {
    let binding = if editor {
        doc_markdown::BINDING_ID
    } else {
        sankey::BINDING_ID
    };
    SsrCapabilityRegistry::new().register_wasm(binding, Package::new(editor))
}

struct Package {
    editor: bool,
    digest: String,
    module: Module,
}

impl Package {
    fn new(editor: bool) -> Self {
        let bytes = if editor {
            stdlib::MARKDOWN_WASM
        } else {
            stdlib::CHARTS_WASM
        };
        let module = Module::new(&Engine::default(), bytes).unwrap();
        assert_eq!(module.imports().count(), 0);
        Self {
            editor,
            digest: format!("{:x}", Sha256::digest(bytes)),
            module,
        }
    }
}

impl WasmCapabilityFactory for Package {
    fn source_digest(&self) -> Option<&str> {
        Some(&self.digest)
    }
    fn allowed_imports(&self) -> Option<&[String]> {
        Some(&[])
    }
    fn plan_json(&self) -> &[u8] {
        &[]
    }
    fn op_id_for(&self, op: &str) -> Option<u32> {
        if self.editor {
            doc_markdown::op_id_for_export(op.strip_prefix("markdown_")?)
        } else {
            (op == "charts_sankey").then_some(0)
        }
    }
    fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
        let engine = self.module.engine();
        let mut store = Store::new(engine, ());
        let instance = Linker::new(engine)
            .instantiate_and_start(&mut store, &self.module)
            .map_err(|e| e.to_string())?;
        Ok(Box::new(LocalQuery {
            store,
            instance,
            output: Vec::new(),
        }))
    }
}

struct LocalQuery {
    store: Store<()>,
    instance: Instance,
    output: Vec<u8>,
}

impl LocalQuery {
    fn call<P: wasmi::WasmParams, R: wasmi::WasmResults>(&mut self, name: &str, args: P) -> R {
        self.instance
            .get_typed_func::<P, R>(&self.store, name)
            .unwrap()
            .call(&mut self.store, args)
            .unwrap()
    }
}

impl WasmCapabilityInstance for LocalQuery {
    fn abi_version(&mut self) -> u32 {
        self.call("cap_abi_version", ())
    }
    fn init_plan(&mut self, plan: &[u8]) -> i32 {
        assert!(plan.is_empty());
        0
    }
    fn start(&mut self, op_id: u32, arg: &[u8]) -> i32 {
        let len = u32::try_from(arg.len()).unwrap();
        let ptr: u32 = self.call("cap_input_ptr", len);
        assert_ne!(ptr, 0);
        let memory = self.instance.get_memory(&self.store, "memory").unwrap();
        memory.write(&mut self.store, ptr as usize, arg).unwrap();
        let status = self.call("cap_start", (op_id, len));
        let ptr: u32 = self.call("cap_output_ptr", ());
        let len: u32 = self.call("cap_output_len", ());
        assert!(len <= 2 * 1024 * 1024);
        self.output.resize(len as usize, 0);
        memory
            .read(&self.store, ptr as usize, &mut self.output)
            .unwrap();
        status
    }
    fn on_response(&mut self, _: u32, _: &[u8]) -> i32 {
        panic!("local package requested transport")
    }
    fn output(&self) -> &[u8] {
        &self.output
    }
    fn dispose(&mut self) -> i32 {
        self.output.clear();
        self.call("cap_dispose", ())
    }
}

#[test]
fn packaged_sankey_checks_limits_before_wasm32_conversion() {
    let package = Package::new(false);
    assert_eq!(package.digest, stdlib::CHARTS_SHA256);
    for (iterations, stage, status) in [
        (1, 0, 2),
        (4_294_967_297_i64, 0, 3),
        (1, 4_294_967_296_i64, 3),
    ] {
        let mut query = package.instantiate().unwrap();
        let graph = serde_json::json!({
            "width":400, "height":200, "iterations":iterations, "node_width":10, "node_padding":6,
            "nodes":[
                {"id":"a", "stage":stage, "label":"A", "group":"source"},
                {"id":"b", "stage":1, "label":"B", "group":"target"}
            ],
            "links":[{"id":"ab", "source":"a", "target":"b", "value":10}]
        });
        assert_eq!(query.start(0, &serde_json::to_vec(&graph).unwrap()), status);
        if status == 3 {
            let err: serde_json::Value = serde_json::from_slice(query.output()).unwrap();
            assert_eq!(err["code"], "budget");
        }
        assert_eq!(query.dispose(), 0);
    }
}
