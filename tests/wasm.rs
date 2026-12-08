//! Loads the release `.wasm` the way Ferrocord does (wasmi, fuel, one
//! 16 MiB memory) and drives a few hooks through a stub host.
//!
//! Needs `cargo build --release --target wasm32-unknown-unknown` first
//! (`build.sh` does). Skipped when the file is missing, unless
//! `PRONOUNDB_EXPECT_WASM=1` (CI).

use std::path::PathBuf;

use ferrocord_plugin_sdk::abi::{self, DecorateReq, HttpRequest, op};
use wasmi::{
    CompilationMode, Config, Engine, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

const EVENT_FUEL: u64 = 50_000_000;
const HTTP_FUEL: u64 = 100_000_000;
const NOW: u32 = 1_000_000;

struct Host {
    limits: StoreLimits,
    calls: Vec<(i32, Vec<u8>)>,
    pending: Vec<u8>,
    memory: Option<Memory>,
}

fn wasm_path() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
    target.join("wasm32-unknown-unknown/release/pronoundb.wasm")
}

struct Plugin {
    store: Store<Host>,
    alloc: TypedFunc<i32, i32>,
    call: TypedFunc<(i32, i32, i32), i64>,
    memory: Memory,
}

impl Plugin {
    fn load(wasm: &[u8]) -> Self {
        let mut c = Config::default();
        c.consume_fuel(true)
            .compilation_mode(CompilationMode::LazyTranslation)
            .set_max_recursion_depth(1024);
        let engine = Engine::new(&c);
        let module = Module::new(&engine, wasm).unwrap();
        let mut store = Store::new(
            &engine,
            Host {
                limits: StoreLimitsBuilder::new()
                    .memory_size(16 << 20)
                    .memories(1)
                    .build(),
                calls: Vec::new(),
                pending: Vec::new(),
                memory: None,
            },
        );
        store.limiter(|h| &mut h.limits);
        store.set_fuel(EVENT_FUEL).unwrap();
        let mut l = Linker::<Host>::new(&engine);
        l.func_wrap(
            "ferrocord",
            "host_call",
            |mut caller: wasmi::Caller<'_, Host>, op: i32, ptr: i32, len: i32| -> i32 {
                let mem = caller.data().memory.unwrap();
                let (data, host) = mem.data_and_store_mut(&mut caller);
                let input = data[ptr as usize..(ptr + len) as usize].to_vec();
                host.pending = match op {
                    // http_fetch -> request id 7
                    op::HTTP_FETCH => abi::encode(&7u64).unwrap(),
                    op::NOW_MS => abi::encode(&u64::from(NOW)).unwrap(),
                    // kv_get -> nil
                    op::KV_GET => vec![0xc0],
                    _ => Vec::new(),
                };
                host.calls.push((op, input));
                host.pending.len() as i32
            },
        )
        .unwrap();
        l.func_wrap(
            "ferrocord",
            "host_take",
            |mut caller: wasmi::Caller<'_, Host>, ptr: i32, len: i32| -> i32 {
                let mem = caller.data().memory.unwrap();
                let (data, host) = mem.data_and_store_mut(&mut caller);
                let n = (len as usize).min(host.pending.len());
                data[ptr as usize..ptr as usize + n].copy_from_slice(&host.pending[..n]);
                n as i32
            },
        )
        .unwrap();
        let inst = l.instantiate_and_start(&mut store, &module).unwrap();
        let version: TypedFunc<(), i32> = inst.get_typed_func(&store, "fc_abi_version").unwrap();
        assert_eq!(version.call(&mut store, ()).unwrap(), 1);
        let memory = inst.get_memory(&store, "memory").unwrap();
        store.data_mut().memory = Some(memory);
        Self {
            alloc: inst.get_typed_func(&store, "fc_alloc").unwrap(),
            call: inst.get_typed_func(&store, "fc_call").unwrap(),
            store,
            memory,
        }
    }

    /// Runs a hook; returns the fuel it used.
    fn run(&mut self, hook: i32, payload: &[u8], fuel: u64) -> u64 {
        self.store.set_fuel(fuel).unwrap();
        let ptr = self
            .alloc
            .call(&mut self.store, payload.len() as i32)
            .unwrap();
        self.memory.data_mut(&mut self.store)[ptr as usize..ptr as usize + payload.len()]
            .copy_from_slice(payload);
        let r = self
            .call
            .call(&mut self.store, (hook, ptr, payload.len() as i32))
            .unwrap();
        assert_ne!(r, -1, "plugin rejected the input of hook {hook}");
        fuel - self.store.get_fuel().unwrap()
    }

    fn take_calls(&mut self) -> Vec<(i32, Vec<u8>)> {
        std::mem::take(&mut self.store.data_mut().calls)
    }
}

fn message(id: u64, author: u64) -> abi::MessageInfo {
    abi::MessageInfo {
        id,
        author_id: author,
        ..Default::default()
    }
}

#[test]
fn wasm_loads_and_runs_under_the_host_limits() {
    let path = wasm_path();
    let Ok(wasm) = std::fs::read(&path) else {
        assert!(
            std::env::var_os("PRONOUNDB_EXPECT_WASM").is_none(),
            "{} is missing",
            path.display()
        );
        eprintln!("skipped: {} not built", path.display());
        return;
    };
    assert!(wasm.len() < 8 << 20);
    let mut p = Plugin::load(&wasm);

    let load = abi::encode(&abi::LoadInfo {
        api_version: 1,
        plugin_id: "pronoundb".into(),
        settings: Default::default(),
        locale: "en".into(),
        self_user_id: None,
    })
    .unwrap();
    p.run(abi::hook::LOAD, &load, EVENT_FUEL);
    assert!(p.take_calls().iter().any(|(o, _)| *o == op::KV_GET));

    // A full history page: one batched request, well within the fuel.
    let messages: Vec<_> = (1..=50).map(|i| message(i, 1000 + i)).collect();
    let ev = abi::encode(&abi::Event::History {
        channel_id: 1,
        messages,
    })
    .unwrap();
    let used = p.run(abi::hook::EVENT, &ev, EVENT_FUEL);
    assert!(used < EVENT_FUEL / 10, "event used {used} fuel");
    let calls = p.take_calls();
    let fetches: Vec<HttpRequest> = calls
        .iter()
        .filter(|(o, _)| *o == op::HTTP_FETCH)
        .map(|(_, b)| abi::decode(b).unwrap())
        .collect();
    assert_eq!(fetches.len(), 1);
    assert_eq!(fetches[0].method, "GET");
    assert!(
        fetches[0]
            .url
            .starts_with("https://pronoundb.org/api/v2/lookup?")
    );
    assert_eq!(
        fetches[0]
            .url
            .rsplit('=')
            .next()
            .unwrap()
            .split(',')
            .count(),
        50
    );

    // The answer decorates the waiting messages and stores the cache.
    let mut body = String::from("{");
    for i in 1..=50u64 {
        if i > 1 {
            body.push(',');
        }
        body.push_str(&format!(
            r#""{}": {{"sets": {{"en": ["he","they"]}}}}"#,
            1000 + i
        ));
    }
    body.push('}');
    let resp = abi::encode(&abi::HttpResponse {
        request_id: 7,
        status: 200,
        body: body.into_bytes(),
        error: None,
    })
    .unwrap();
    let used = p.run(abi::hook::HTTP_RESPONSE, &resp, HTTP_FUEL);
    assert!(used < HTTP_FUEL / 10, "answer used {used} fuel");
    let calls = p.take_calls();
    let decorated: Vec<DecorateReq> = calls
        .iter()
        .filter(|(o, _)| *o == op::DECORATE)
        .map(|(_, b)| abi::decode(b).unwrap())
        .collect();
    assert_eq!(decorated.len(), 50);
    assert_eq!(decorated[0].decorations[0].text, "he/they");
    let kv = calls.iter().find(|(o, _)| *o == op::KV_SET).unwrap();
    let set: abi::KvSetReq = abi::decode(&kv.1).unwrap();
    assert!(set.value.len() < 64 * 1024);
    assert!(calls.len() < 256, "host calls per hook");
}

#[test]
fn manifest_uses_only_keys_ferrocord_accepts() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/plugin.toml")).unwrap();
    let v: toml::Table = toml::from_str(&text).unwrap();
    let allowed = [
        "id",
        "name",
        "version",
        "author",
        "description",
        "api_version",
        "permissions",
        "network_hosts",
        "events",
        "settings",
        "commands",
        "actions",
    ];
    for k in v.keys() {
        assert!(allowed.contains(&k.as_str()), "unknown manifest key `{k}`");
    }
    assert_eq!(v["api_version"].as_integer(), Some(1));
    let perms: Vec<_> = v["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert_eq!(
        perms,
        ["read_messages", "decorations", "storage", "network"]
    );
    let events: Vec<_> = v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    assert_eq!(events, ["message_create", "message_update", "history"]);
    assert_eq!(v["network_hosts"].as_array().unwrap().len(), 1);
    assert_eq!(v["network_hosts"][0].as_str(), Some("pronoundb.org"));
    // The version of the crate and of the manifest agree.
    assert_eq!(v["version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
}
