//! One immutable SDK and multiple projects per connection. Checks and builds share the
//! same virtual source view. Never hold stdin/stdout locks across compilation:
//! rustc can invoke FileLoader from a different thread.
use crate::{cli::Settings, compile, input, persist};
use rustc_span::source_map::FileLoader;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};

const MAX: u64 = 64 << 20;
pub(crate) fn line() -> io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    let n = io::stdin()
        .lock()
        .take(MAX + 1)
        .read_until(b'\n', &mut data)?;
    if n as u64 > MAX {
        return Err(io::Error::other("request exceeds 64 MiB"));
    }
    Ok((n != 0).then_some(data))
}

fn valid(name: &str) -> bool {
    name.ends_with(".rs")
        && name.len() <= 4096
        && !name.contains(['\\', '\0'])
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && s != "target")
}

// Share only exact content. Each project still probes its own VFS, even
// for common paths like app.rs or generated SDK bindings.
#[derive(Default)]
struct Sources {
    texts: HashSet<Arc<str>>,
    bytes: usize,
    reused: usize,
}

impl Sources {
    fn intern(&mut self, source: String) -> Arc<str> {
        if let Some(text) = self.texts.get(source.as_str()) {
            self.reused += 1;
            return text.clone();
        }
        let text: Arc<str> = source.into();
        self.bytes += text.len();
        self.texts.insert(text.clone());
        text
    }

    // Each view changes only after its own rustc readers exit.
    fn release(&mut self, text: Arc<str>) {
        if Arc::strong_count(&text) == 2 {
            self.texts.remove(&text);
            self.bytes -= text.len();
        }
    }
}

#[derive(Default)]
struct View {
    pool: Arc<Mutex<Sources>>,
    // Negative probes (e.g. mod.rs) are dependencies too.
    files: BTreeMap<String, Option<Arc<str>>>,
    failure: Option<String>,
}

impl View {
    fn clear(&mut self) {
        let mut pool = self.pool.lock().unwrap();
        for text in std::mem::take(&mut self.files).into_values().flatten() {
            pool.release(text);
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Clone)]
pub(crate) struct Remote {
    script: bool,
    inbox: Option<Arc<Mutex<mpsc::Receiver<Reply>>>>,
    view: Arc<Mutex<View>>,
    pub(crate) id: Option<String>,
    selection: Option<input::Selection>,
}

pub(crate) fn tagged(project: Option<&str>, mut message: Value) -> Value {
    if let Some(id) = project {
        message["project"] = json!(id);
    }
    message
}

struct ProjectState {
    remote: Remote,
    incremental: [rustc_incremental::CrustyProject; 2],
    checked: [bool; 2],
    native: rustc_codegen_cranelift::native_cache::Keys,
}

pub(crate) struct Reply {
    pub value: Value,
    pub bytes: Vec<u8>,
}

impl Remote {
    pub(crate) fn cache_id(&self, sdk: [u8; 32]) -> [u8; 32] {
        self.selection
            .as_ref()
            .map_or(sdk, |selection| selection.cache_id(sdk))
    }

    pub(crate) fn answer(&self) -> io::Result<Reply> {
        if let Some(inbox) = &self.inbox {
            return inbox
                .lock()
                .unwrap()
                .recv()
                .map_err(|_| io::Error::other("VFS disconnected"));
        }
        let data = line()?.ok_or_else(|| io::Error::other("missing VFS response"))?;
        Ok(Reply {
            value: serde_json::from_slice(&data)?,
            bytes: Vec::new(),
        })
    }

    fn validate(request: &Value) -> Result<Vec<String>, String> {
        if request["op"] != "check" && request["op"] != "build" {
            return Err("expected check or build".into());
        }
        if request.get("script").is_some_and(|v| !v.is_boolean())
            || request.get("reset").is_some_and(|v| !v.is_boolean())
            || request.as_object().unwrap().keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "op" | "script" | "invalidate" | "reset" | "persist" | "source_id"
                )
            })
        {
            return Err("unknown request key or invalid script/reset flag".into());
        }
        let paths: Vec<String> = match request.get("invalidate") {
            None => Vec::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
        };
        if !paths.iter().all(|name| valid(name)) {
            return Err("invalid relative module path".into());
        }
        Ok(paths)
    }

    fn project(&self, reset: bool, paths: Vec<String>) -> input::Project {
        let mut cache = self.view.lock().unwrap();
        if reset {
            cache.clear();
        }
        for name in paths {
            if let Some(Some(text)) = cache.files.remove(&name) {
                cache.pool.lock().unwrap().release(text);
            }
        }
        input::Project {
            input: rustc_session::config::Input::File("/app/app.rs".into()),
            sources: Box::new(self.clone()),
        }
    }

    fn fetch(&self, path: &Path) -> io::Result<Option<Arc<str>>> {
        let Some(name) = path
            .strip_prefix("/app")
            .ok()
            .and_then(Path::to_str)
            .filter(|s| valid(s))
        else {
            return Ok(None);
        };
        if let Some(selection) = &self.selection {
            for candidate in selection.candidates(name) {
                if let Some(text) = self.fetch_exact(&candidate)? {
                    return Ok(Some(text));
                }
            }
            return Ok(None);
        }
        self.fetch_exact(name)
    }

    fn fetch_exact(&self, name: &str) -> io::Result<Option<Arc<str>>> {
        let mut cache = self.view.lock().unwrap();
        if let Some(text) = cache.files.get(name) {
            return Ok(text.clone());
        }
        if cache.failure.is_some() {
            return Err(io::Error::other("previous callback failed"));
        }
        let read = || -> io::Result<Option<String>> {
            let mut out = io::stdout().lock();
            writeln!(out, "{}", tagged(self.id.as_deref(), json!({"read":name})))?;
            out.flush()?;
            drop(out);
            Ok(serde_json::from_value(self.answer()?.value)?)
        };
        match read() {
            Ok(s) => {
                let value = s.map(|text| cache.pool.lock().unwrap().intern(text));
                cache.files.insert(name.to_owned(), value.clone());
                Ok(value)
            }
            Err(e) => {
                cache.failure = Some(e.to_string());
                Err(e)
            }
        }
    }
}
impl FileLoader for Remote {
    fn current_directory(&self) -> io::Result<PathBuf> {
        Ok("/app".into())
    }
    fn file_exists(&self, path: &Path) -> bool {
        matches!(self.fetch(path), Ok(Some(_)))
    }
    fn read_file(&self, path: &Path) -> io::Result<String> {
        self.fetch(path)?
            .map(|s| {
                if self.script && path == Path::new("/app/app.rs") {
                    input::script(&s)
                } else {
                    s.to_string()
                }
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing virtual file"))
    }
    fn read_binary_file(&self, _: &Path) -> io::Result<Arc<[u8]>> {
        Err(io::Error::other("binary includes are disabled"))
    }
}

fn push(
    files: &mut BTreeMap<String, Arc<str>>,
    request: Value,
    selection: &input::Selection,
) -> Result<input::Project, String> {
    let edits: BTreeMap<String, Option<String>> =
        serde_json::from_value(request).map_err(|e| e.to_string())?;
    for key in edits.keys() {
        if !valid(key) {
            return Err(format!("invalid relative module path: {key}"));
        }
    }
    for (name, text) in edits {
        if let Some(s) = text {
            files.insert(name, s.into());
        } else {
            files.remove(&name);
        }
    }
    Ok(input::virtual_project(files, selection))
}

fn execute(
    settings: &Settings,
    project: input::Project,
    remote: &Remote,
    checked: &mut bool,
    platform: Option<[u8; 32]>,
    save: persist::Save,
) -> io::Result<(Value, Vec<u8>)> {
    let id = remote.id.as_deref();
    let platform = platform.map(|id| remote.cache_id(id));
    let restore = if (settings.check || crate::build_graph()) && !*checked {
        *checked = true;
        platform
            .as_ref()
            .map(|key| {
                if settings.check {
                    persist::restore(key, remote)
                } else {
                    persist::restore_build(key, remote)
                }
            })
            .transpose()?
    } else {
        None
    };
    rustc_incremental::CRUSTY_GRAPH_LOADED.store(false, Ordering::Relaxed);
    rustc_incremental::CRUSTY_REUSED.store(0, Ordering::Relaxed);
    let result = rustc_span::fatal_error::catch_fatal_errors(|| compile(settings, project));
    let log = std::mem::take(&mut *rustc_session::CRUSTY_JSON.lock().unwrap());
    let diagnostics = serde_json::Deserializer::from_slice(&log)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()?;
    rustc_codegen_cranelift::CRUSTY_OBJECT
        .lock()
        .unwrap()
        .take();
    let mut bytes = Vec::new();
    let mut response = if let Some(err) = remote.view.lock().unwrap().failure.take() {
        json!({"ok":false,"error":err})
    } else {
        let ok = result.is_ok();
        bytes = result.unwrap_or_default();
        json!({"ok":ok,"diagnostics":diagnostics})
    };
    if response["ok"] == true {
        save.save(&mut bytes, &mut response, remote)?;
    }
    if let Some(status) = restore {
        response["snapshot"] = json!(status);
    }
    if settings.check && (platform.is_some() || id.is_some()) {
        response["graph_loaded"] =
            json!(rustc_incremental::CRUSTY_GRAPH_LOADED.load(Ordering::Relaxed));
    }
    if !settings.check && crate::build_graph() {
        response["graph_loaded"] =
            json!(rustc_incremental::CRUSTY_GRAPH_LOADED.load(Ordering::Relaxed));
        response["cgu_reused"] = json!(rustc_incremental::CRUSTY_REUSED.load(Ordering::Relaxed));
        response["cgu_count"] = json!(rustc_incremental::crusty_objects().len());
    }
    if !settings.check {
        let (hits, misses, size) = rustc_codegen_cranelift::native_cache::take_counts();
        response["native_cache"] = json!({"hits": hits, "misses": misses, "bytes": size});
    }
    Ok((response, bytes))
}

fn project_id(request: &mut Value) -> Result<Option<String>, String> {
    let fields = request.as_object_mut().ok_or("expected a request object")?;
    match fields.remove("project") {
        None => Ok(None),
        Some(Value::String(id)) if !id.is_empty() => Ok(Some(id)),
        _ => Err("project must be a nonempty string".into()),
    }
}

#[derive(Default)]
struct Service {
    pool: Arc<Mutex<Sources>>,
    idle: Mutex<BTreeMap<Option<String>, ProjectState>>,
    // Only the stdin reader assigns slots. A worker releases its slot when
    // publishing the final response, after returning the project to idle.
    active: Mutex<[Option<(String, mpsc::SyncSender<Reply>)>; 2]>,
}

enum Request {
    Reply(Value),
    Close,
    Push(input::Project),
    Pull {
        reset: bool,
        paths: Vec<String>,
        save: persist::Save,
    },
}

impl Service {
    fn handle(
        &self,
        settings: &Settings,
        id: &Option<String>,
        request: Request,
        platform: Option<[u8; 32]>,
        inbox: Option<mpsc::Receiver<Reply>>,
        selection: Option<&input::Selection>,
    ) -> io::Result<(Value, Vec<u8>)> {
        if matches!(request, Request::Close) {
            self.idle.lock().unwrap().remove(id);
            return Ok((json!({"ok":true}), Vec::new()));
        }
        let mut state = self
            .idle
            .lock()
            .unwrap()
            .remove(id)
            .unwrap_or_else(|| ProjectState {
                remote: Remote {
                    script: false,
                    id: id.clone(),
                    inbox: None,
                    selection: selection.cloned(),
                    view: Arc::new(Mutex::new(View {
                        pool: self.pool.clone(),
                        files: BTreeMap::new(),
                        failure: None,
                    })),
                },
                incremental: Default::default(),
                checked: [false; 2],
                native: Default::default(),
            });
        let ProjectState {
            remote,
            incremental,
            checked,
            native,
        } = &mut state;
        remote.script = settings.script;
        remote.inbox = inbox.map(|rx| Arc::new(Mutex::new(rx)));
        let (project, save) = match request {
            Request::Push(project) => (project, persist::Save::None),
            Request::Pull { reset, paths, save } => (remote.project(reset, paths), save),
            Request::Close | Request::Reply(_) => unreachable!(),
        };
        let keep_native = !settings.check && crate::build_graph() && platform.is_some();
        if keep_native {
            rustc_codegen_cranelift::native_cache::begin(std::mem::take(native));
        }
        let kind = usize::from(!settings.check);
        let result = incremental[kind].with_active(|| {
            execute(
                settings,
                project,
                remote,
                &mut checked[kind],
                platform,
                save,
            )
        });
        if keep_native {
            *native = rustc_codegen_cranelift::native_cache::finish();
        }
        remote.inbox = None;
        self.idle.lock().unwrap().insert(id.clone(), state);
        result
    }

    fn finish(
        &self,
        id: Option<&str>,
        start: Instant,
        pull: bool,
        slot: Option<usize>,
        (mut response, bytes): (Value, Vec<u8>),
    ) -> io::Result<()> {
        if pull {
            response["object_bytes"] = json!(bytes.len());
        }
        if id.is_some() {
            let pool = self.pool.lock().unwrap();
            response["source_pool"] =
                json!({"bytes":pool.bytes,"texts":pool.texts.len(),"reused":pool.reused});
        }
        response["elapsed_us"] = json!(start.elapsed().as_micros() as u64);
        let mut out = io::stdout().lock();
        if let Some(slot) = slot {
            self.active.lock().unwrap()[slot] = None;
            response["slot"] = json!(slot);
        }
        writeln!(out, "{}", tagged(id, response))?;
        out.write_all(&bytes)?;
        out.flush()
    }

    fn route(&self, id: &str, value: Value) -> io::Result<()> {
        let mut bytes = Vec::new();
        if let Some(size) = value.get("bytes") {
            let n = size
                .as_u64()
                .filter(|n| *n <= persist::LIMIT as u64)
                .ok_or_else(|| io::Error::other("invalid VFS payload length"))?;
            bytes.resize(n as usize, 0);
            io::stdin().lock().read_exact(&mut bytes)?;
        }
        let slots = self.active.lock().unwrap();
        let (_, tx) = slots
            .iter()
            .flatten()
            .find(|(project, _)| project == id)
            .ok_or_else(|| io::Error::other("VFS reply for inactive project"))?;
        tx.try_send(Reply { value, bytes })
            .map_err(|_| io::Error::other("unexpected VFS reply"))
    }
}

pub fn run(
    mut settings: Settings,
    pull: bool,
    platform: Option<[u8; 32]>,
    selection: input::Selection,
    explicit: bool,
) -> io::Result<()> {
    let pull_selection = (pull && explicit).then_some(&selection);
    if pull && std::env::var_os("CRUSTY_NO_NATIVE_CACHE").is_none() {
        rustc_codegen_cranelift::native_cache::enable();
    }
    let service = Service::default();
    let service = &service;
    let mut files = BTreeMap::new();
    std::thread::scope(|scope| {
        let result = (|| -> io::Result<()> {
            while let Some(data) = line()? {
                let start = Instant::now();
                let mut id = None;
                let request = serde_json::from_slice::<Value>(&data)
                    .map_err(|e| e.to_string())
                    .and_then(|mut request| {
                        if !pull {
                            return push(&mut files, request, &selection).map(Request::Push);
                        }
                        id = project_id(&mut request)?;
                        if settings.concurrent && id.is_none() {
                            return Err("--jobs 2 requires a named project".into());
                        }
                        if settings.concurrent && request.get("reply").is_some() {
                            return Ok(Request::Reply(request["reply"].take()));
                        }
                        if request["op"] == "close" {
                            if request != json!({"op":"close"}) {
                                return Err("close only accepts a project identifier".into());
                            }
                            return Ok(Request::Close);
                        }
                        let paths = Remote::validate(&request)?;
                        let save = persist::Save::parse(&request, platform)?;
                        settings.check = request["op"] == "check";
                        settings.script = request["script"] == true;
                        Ok(Request::Pull {
                            reset: request["reset"] == true,
                            paths,
                            save,
                        })
                    });
                drop(data);
                let request = match request {
                    Err(e) => {
                        service.finish(
                            id.as_deref(),
                            start,
                            pull,
                            None,
                            (json!({"ok":false,"error":e}), Vec::new()),
                        )?;
                        continue;
                    }
                    Ok(Request::Reply(value)) => {
                        service.route(id.as_deref().unwrap(), value)?;
                        continue;
                    }
                    Ok(request) => request,
                };
                if !settings.concurrent {
                    let result =
                        service.handle(&settings, &id, request, platform, None, pull_selection)?;
                    service.finish(id.as_deref(), start, pull, None, result)?;
                    continue;
                }
                let name = id.as_ref().unwrap();
                let mut slots = service.active.lock().unwrap();
                let free = slots.iter().position(Option::is_none);
                if free.is_none() || slots.iter().flatten().any(|(other, _)| other == name) {
                    drop(slots);
                    service.finish(
                        Some(name),
                        start,
                        true,
                        None,
                        (
                            json!({"ok":false,"busy":true,"error":"project or both slots busy"}),
                            Vec::new(),
                        ),
                    )?;
                    continue;
                }
                let slot = free.unwrap();
                let (tx, rx) = mpsc::sync_channel(1);
                slots[slot] = Some((name.clone(), tx));
                drop(slots);
                let settings = settings.clone();
                scope.spawn(move || {
                    rustc_session::crusty_set_slot(slot);
                    let result = service
                        .handle(&settings, &id, request, platform, Some(rx), pull_selection)
                        .unwrap_or_else(|e| {
                            (json!({"ok":false,"error":e.to_string()}), Vec::new())
                        });
                    service
                        .finish(id.as_deref(), start, true, Some(slot), result)
                        .expect("write result");
                });
            }
            Ok(())
        })();
        // Disconnect any outstanding callbacks before joining the workers.
        *service.active.lock().unwrap() = [None, None];
        result
    })
}
