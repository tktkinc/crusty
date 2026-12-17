//! One project and immutable SDK per connection. Checks and builds share the
//! same virtual source view. Never hold stdin/stdout locks across compilation:
//! rustc can invoke FileLoader from a different thread.
use crate::{cli::Settings, compile, input, persist};
use rustc_span::source_map::FileLoader;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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

#[derive(Default)]
struct View {
    // Negative probes (e.g. mod.rs) are dependencies too.
    files: BTreeMap<String, Option<Arc<str>>>,
    failure: Option<String>,
}
#[derive(Clone, Default)]
struct Remote(Arc<Mutex<View>>);

impl Remote {
    fn project(&self, request: Value) -> Result<input::Project, String> {
        if request["op"] != "check" && request["op"] != "build" {
            return Err("expected check or build".into());
        }
        if request.get("reset").is_some_and(|v| !v.is_boolean())
            || request.as_object().unwrap().keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "op" | "invalidate" | "reset" | "persist" | "source_id"
                )
            })
        {
            return Err("unknown request key or invalid reset flag".into());
        }
        let paths: Vec<String> = match request.get("invalidate") {
            None => Vec::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
        };
        if !paths.iter().all(|name| valid(name)) {
            return Err("invalid relative module path".into());
        }
        let mut cache = self.0.lock().unwrap();
        if request["reset"] == true {
            cache.files.clear();
        }
        for name in paths {
            cache.files.remove(&name);
        }
        Ok(input::Project {
            input: rustc_session::config::Input::File("/app/app.rs".into()),
            sources: Box::new(self.clone()),
        })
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
        let mut cache = self.0.lock().unwrap();
        if let Some(text) = cache.files.get(name) {
            return Ok(text.clone());
        }
        if cache.failure.is_some() {
            return Err(io::Error::other("previous callback failed"));
        }
        let read = || -> io::Result<Option<String>> {
            let mut out = io::stdout().lock();
            writeln!(out, "{}", json!({"read":name}))?;
            out.flush()?;
            drop(out);
            let bytes = line()?.ok_or_else(|| io::Error::other("missing read response"))?;
            Ok(serde_json::from_slice(&bytes)?)
        };
        match read() {
            Ok(s) => {
                let value = s.map(Arc::<str>::from);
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
            .map(|s| s.to_string())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing virtual file"))
    }
    fn read_binary_file(&self, _: &Path) -> io::Result<Arc<[u8]>> {
        Err(io::Error::other("binary includes are disabled"))
    }
}

fn push(files: &mut BTreeMap<String, Arc<str>>, request: Value) -> Result<input::Project, String> {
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
    Ok(input::virtual_project(files))
}

pub fn run(mut settings: Settings, pull: bool, platform: Option<[u8; 32]>) -> io::Result<()> {
    let mut first_check = true;
    let mut files = BTreeMap::new();
    let remote = Remote::default();
    while let Some(data) = line()? {
        let start = Instant::now();
        let mut save = persist::Save::None;
        let project = serde_json::from_slice::<Value>(&data)
            .map_err(|e| e.to_string())
            .and_then(|request| {
                if pull {
                    settings.check = request["op"] != "build";
                    save = persist::Save::parse(&request, platform)?;
                    remote.project(request)
                } else {
                    push(&mut files, request)
                }
            });
        drop(data);
        let mut bytes = Vec::new();
        let restore = if first_check && settings.check && project.is_ok() {
            first_check = false;
            platform.as_ref().map(persist::restore).transpose()?
        } else {
            None
        };
        rustc_incremental::CRUSTY_GRAPH_LOADED.store(false, Ordering::Relaxed);
        let mut response = match project {
            Err(e) => json!({"ok":false,"error":e}),
            Ok(project) => {
                let result =
                    rustc_span::fatal_error::catch_fatal_errors(|| compile(&settings, project));
                let log = std::mem::take(&mut *rustc_session::CRUSTY_JSON.lock().unwrap());
                let diagnostics = serde_json::Deserializer::from_slice(&log)
                    .into_iter::<Value>()
                    .collect::<Result<Vec<_>, _>>()?;
                rustc_codegen_cranelift::CRUSTY_OBJECT
                    .lock()
                    .unwrap()
                    .take();
                if let Some(err) = remote.0.lock().unwrap().failure.take() {
                    json!({"ok":false,"error":err})
                } else {
                    let ok = result.is_ok();
                    bytes = result.unwrap_or_default();
                    json!({"ok":ok,"diagnostics":diagnostics})
                }
            }
        };
        if response["ok"] == true {
            save.save(&mut bytes, &mut response)?;
        }
        if let Some(status) = restore {
            response["snapshot"] = json!(status);
        }
        if platform.is_some() && settings.check {
            response["graph_loaded"] =
                json!(rustc_incremental::CRUSTY_GRAPH_LOADED.load(Ordering::Relaxed));
        }
        if pull {
            response["object_bytes"] = json!(bytes.len());
        }
        response["elapsed_us"] = json!(start.elapsed().as_micros() as u64);
        let mut out = io::stdout().lock();
        writeln!(out, "{response}")?;
        out.write_all(&bytes)?;
        out.flush()?;
    }
    Ok(())
}
