//! File access is confined to the trusted driver. The parser gets only in-memory sources.
use crate::{compile, input};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
};

const HELP: &str = "Crusty — Rust 2024 app compiler
  crusty new DIRECTORY                 Create a JSX project with a pinned SDK
  crusty watch [DIR] [--addr IP] [--port N]  Start the browser preview
  crusty run [--check] FILE|-          Run Rust statements and print the final expression
  crusty check SOURCE                  Check a file, project directory or - for stdin
  crusty build SOURCE [-o ARCHIVE]     Emit a native Rust archive (libguest.rlib)
  crusty android-image [--sysroot SDK] SOURCE -o OBJECT  Emit a relocatable ARM64 Android ELF image
  crusty serve [--extern NAME=PATH]   Multi-project VFS checks and native builds
    --build-cache N                   Incremental native builds with 1 to 256 codegen units
    --jobs 1|2                        Concurrent projects (default 1, tagged replies for 2)
    --platform-id HEX                  Enable persistent artifacts for this SDK
  crusty check --project               Check a virtual project over JSON lines
  crusty check --worker                Recheck framed stdin edits in memory
  crusty SDK [--check] [--worker]      Low-level stdin driver with explicit SDK

  --platform NAME             Select source variants for check, build or serve

The SDK is resolved relative to this executable. The host links native archives.";

pub fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let Some(cmd) = args.next() else {
        return Err(HELP.into());
    };
    if cmd == "--version" || cmd == "-V" {
        println!(
            "crusty {} (rustc {}, {})",
            env!("CARGO_PKG_VERSION"),
            env!("CFG_VERSION"),
            env!("CFG_COMPILER_HOST_TRIPLE")
        );
        return Ok(());
    }
    if cmd == "--help" || cmd == "-h" {
        println!("{HELP}");
        return Ok(());
    }
    if cmd == "new" || cmd == "watch" {
        use std::os::unix::process::CommandExt;
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let script = exe
            .parent()
            .and_then(Path::parent)
            .ok_or("cannot locate SDK")?
            .join("web/dev.py");
        if !script.is_file() {
            return Err("preview tools missing. Rebuild the SDK with ./build.sh".into());
        }
        let err = std::process::Command::new("python3")
            .args(["-I", "-B", "-u"])
            .arg(script)
            .arg(epoch.to_string())
            .arg(cmd)
            .args(args)
            .exec();
        return Err(format!("cannot launch preview tools with python3: {err}"));
    }
    if cmd == "run" {
        let mut file = args.next().ok_or("expected script file or - for stdin")?;
        let check = file == "--check";
        if check {
            file = args.next().ok_or("expected script file or - for stdin")?;
        }
        if args.next().is_some() {
            return Err("expected a single script file or - for stdin".into());
        }
        return run_script(Path::new(&file), check);
    }
    let serve = cmd == "serve";
    let android_image = cmd == "android-image";
    let modern = cmd == "build" || cmd == "check" || serve || android_image;
    let mut libs = std::collections::BTreeMap::new();
    let mut check = cmd == "check" || serve;
    let mut platform = None;
    let mut jobs = None;
    let mut source_platform = None;
    let mut worker = false;
    let mut project_mode = serve;
    let mut source = None;
    let mut output = None;
    let mut explicit_sysroot = None;
    let sdk = if modern {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        exe.parent()
            .and_then(Path::parent)
            .ok_or("cannot locate SDK")?
            .to_owned()
    } else {
        if cmd.to_string_lossy().starts_with('-') {
            return Err(HELP.into());
        }
        PathBuf::from(cmd)
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--sysroot") if android_image && explicit_sysroot.is_none() => {
                explicit_sysroot = Some(PathBuf::from(
                    args.next().ok_or("expected directory after --sysroot")?,
                ));
            }
            Some("--check") if !modern => check = true,
            Some("--project") if modern && check && !project_mode => project_mode = true,
            Some("--build-cache") if serve => {
                let units = args
                    .next()
                    .and_then(|s| s.to_str()?.parse::<usize>().ok())
                    .filter(|n| (1..=256).contains(n))
                    .ok_or("--build-cache expects 1 to 256 units")?;
                rustc_codegen_cranelift::native_cache::BUILD_UNITS
                    .set(units)
                    .map_err(|_| "duplicate --build-cache")?;
            }
            Some("--jobs") if serve && jobs.is_none() => {
                jobs = Some(match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("1") => 1,
                    Some("2") => 2,
                    _ => return Err("--jobs expects 1 or 2".into()),
                });
            }
            Some("--platform-id") if serve && platform.is_none() => {
                let s = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .ok_or("expected SDK ID")?;
                platform = Some(crate::persist::id(&s)?);
            }
            Some("--platform") if modern && source_platform.is_none() => {
                source_platform = Some(
                    args.next()
                        .and_then(|value| value.into_string().ok())
                        .filter(|name| input::valid_platform(name))
                        .ok_or(
                            "--platform expects a lowercase platform name with optional digits",
                        )?,
                );
            }
            Some("--extern") if modern => {
                let arg = args
                    .next()
                    .and_then(|a| a.into_string().ok())
                    .ok_or("expected NAME=PATH")?;
                let (name, path) = arg.split_once('=').ok_or("expected NAME=PATH")?;
                if name.is_empty()
                    || name.starts_with(|c: char| c.is_ascii_digit())
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    || matches!(
                        name,
                        "alloc" | "core" | "ui" | "executor" | "std" | "compiler_builtins"
                    )
                {
                    return Err("invalid or reserved library name".into());
                }
                let path = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
                if !path.is_file()
                    || !matches!(
                        path.extension().and_then(|e| e.to_str()),
                        Some("rmeta" | "rlib")
                    )
                    || libs.insert(name.to_owned(), path).is_some()
                {
                    return Err("expected unique precompiled Rust library".into());
                }
            }
            Some("--worker") if !modern || check => worker = true,
            Some("-o") if modern && !check && output.is_none() => {
                output = Some(PathBuf::from(
                    args.next().ok_or("expected output path after -o")?,
                ))
            }
            _ if modern
                && source.is_none()
                && (arg == "-" || !arg.to_string_lossy().starts_with('-')) =>
            {
                source = Some(PathBuf::from(arg))
            }
            _ => {
                return Err(format!(
                    "unexpected argument {}\n{HELP}",
                    arg.to_string_lossy()
                ));
            }
        }
    }
    if android_image {
        if output.is_none() {
            return Err("android-image requires an output path after -o".into());
        }
        if source_platform
            .as_deref()
            .is_some_and(|name| name != "android")
        {
            return Err("android-image requires the android platform".into());
        }
    }
    let sdk = explicit_sysroot.unwrap_or(sdk);
    let target = if android_image {
        crate::android_image::TARGET
    } else {
        env!("CFG_COMPILER_HOST_TRIPLE")
    };
    if !sdk.join("lib/rustlib").join(target).join("lib").is_dir() {
        return Err(format!("missing ARM64 SDK at {}", sdk.display()));
    }
    let settings = Settings {
        sdk,
        android_image,
        concurrent: jobs == Some(2),
        libs,
        check,
        fast: modern,
        memory: modern && (worker || project_mode),
        json: project_mode,
        script: false,
        output: (modern && !check).then(|| output.unwrap_or_else(|| "libguest.rlib".into())),
    };
    let explicit = source_platform.is_some();
    let selected_platform = source_platform.as_deref().unwrap_or(if android_image {
        "android"
    } else {
        env::consts::OS
    });
    let selection = input::Selection::new(selected_platform);
    if project_mode {
        if worker || source.is_some() {
            return Err("project mode accepts only JSON lines on stdin".into());
        }
        return crate::service::run(settings, serve, platform, selection, explicit)
            .map_err(|e| e.to_string());
    }
    if worker {
        if source.is_some() {
            return Err("worker reads only framed stdin".into());
        }
        return run_worker(&settings).map_err(|e| e.to_string());
    }
    if modern && source.is_none() {
        return Err(HELP.into());
    }
    if let Some(dest) = &settings.output
        && dest.extension().is_some_and(|ext| ext == "rs")
    {
        return Err("refusing to write a native archive to a Rust source file".into());
    }
    let (project, origins) = match source {
        Some(p) if p.is_dir() => {
            input::directory(&p, &selection).map_err(|e| format!("{}: {e}", p.display()))?
        }
        Some(p) if p != Path::new("-") => {
            if let Some(stem) = p.file_stem().and_then(|stem| stem.to_str()) {
                if stem.ends_with(".l4") {
                    return Err(format!("{} uses a retired source profile suffix", p.display()));
                }
                if (explicit || android_image)
                    && let Some((_, suffix)) = stem.rsplit_once('.')
                    && input::valid_platform(suffix)
                    && suffix != selected_platform
                {
                    return Err(format!("{} is for platform {suffix}", p.display()));
                }
            }
            let src = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            if let Some(dest) = &settings.output {
                if let (Ok(a), Ok(b)) = (p.canonicalize(), dest.canonicalize())
                    && a == b
                {
                    return Err("output would overwrite source".into());
                }
            }
            (
                input::source(src, p.display().to_string()),
                input::Origins::new(),
            )
        }
        _ => (
            input::source(
                io::read_to_string(io::stdin().lock()).map_err(|e| e.to_string())?,
                "app.rs".into(),
            ),
            input::Origins::new(),
        ),
    };
    let bytes = match rustc_span::fatal_error::catch_fatal_errors(|| compile(&settings, project)) {
        Ok(bytes) => bytes,
        Err(error) => {
            for (logical, original) in origins {
                eprintln!(
                    "note: {} was selected from {}",
                    logical.display(),
                    original.display()
                );
            }
            error.raise();
        }
    };
    if android_image {
        let path = settings.output.as_ref().unwrap();
        fs::write(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    } else if !modern {
        io::stdout()
            .lock()
            .write_all(&bytes)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct Settings {
    pub android_image: bool,
    pub concurrent: bool,
    pub sdk: PathBuf,
    pub libs: std::collections::BTreeMap<String, PathBuf>,
    pub check: bool,
    pub fast: bool,
    pub memory: bool,
    pub json: bool,
    pub script: bool,
    pub output: Option<PathBuf>,
}

fn run_worker(settings: &Settings) -> io::Result<()> {
    let mut stream = io::stdin().lock();
    let mut header = String::new();
    while stream.read_line(&mut header)? != 0 {
        let len = header
            .trim()
            .parse::<usize>()
            .map_err(|_| io::Error::other("expected decimal byte count"))?;
        header.clear();
        let mut bytes = Vec::new();
        stream.by_ref().take(len as u64).read_to_end(&mut bytes)?;
        if bytes.len() != len {
            return Err(io::Error::other("incomplete source frame"));
        }
        let src = String::from_utf8(bytes).map_err(io::Error::other)?;
        let start = std::time::Instant::now();
        let module = compile(settings, input::source(src, "app.rs".into()));
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{} {}", start.elapsed().as_micros(), module.len())?;
        stdout.write_all(&module)?;
        stdout.flush()?;
    }
    Ok(())
}

fn run_script(path: &Path, check: bool) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let sdk = env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .and_then(Path::parent)
        .ok_or("cannot locate SDK")?
        .to_owned();
    let text = if path == Path::new("-") {
        io::read_to_string(io::stdin().lock())
    } else {
        fs::read_to_string(path)
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let settings = Settings {
        sdk,
        android_image: false,
        script: true,
        fast: true,
        concurrent: false,
        check,
        memory: false,
        json: false,
        output: None,
        libs: Default::default(),
    };
    let bytes = compile(
        &settings,
        input::source(input::script(&text), path.display().to_string()),
    );
    if check {
        return Ok(());
    }
    if bytes.is_empty() || bytes.len() > 64 << 20 {
        return Err("invalid script object size".into());
    }
    let mut host = Command::new(settings.sdk.join("web/host"))
        .arg("--script")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start script host: {e}"))?;
    let mut pipe = host.stdin.take().unwrap();
    let sent = pipe
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|_| pipe.write_all(&bytes));
    drop(pipe);
    let status = host.wait().map_err(|e| e.to_string())?;
    sent.map_err(|e| e.to_string())?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}
