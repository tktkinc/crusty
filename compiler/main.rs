mod android_image;
#[path = "../loader/src/app_key.rs"]
mod app_key;
mod cli;
mod input;
mod persist;
mod service;
use rustc_interface::{Config, create_and_enter_global_ctxt, parse, passes, run_compiler};
use rustc_session::{
    config::{Options, Sysroot},
    output::{OutputType, OutputTypes},
};
use rustc_span::edition::Edition;
use std::sync::atomic::AtomicBool;
static INTERNAL: AtomicBool = AtomicBool::new(false);
fn build_graph() -> bool {
    rustc_codegen_cranelift::native_cache::BUILD_UNITS
        .get()
        .is_some()
}
fn main() {
    let Ok(result) = rustc_span::fatal_error::catch_fatal_errors(cli::run) else {
        std::process::exit(1)
    };
    if let Err(message) = result {
        eprintln!("crusty: {message}");
        std::process::exit(2);
    }
}
fn compile(settings: &cli::Settings, project: input::Project) -> Vec<u8> {
    use rustc_session::config::{ExternEntry, ExternLocation, Externs, OutFileName};
    let check = settings.check;
    let object = (settings.script || settings.json || settings.android_image) && !check;
    let loader: Option<Box<dyn rustc_span::source_map::FileLoader + Send + Sync>> =
        Some(project.sources);
    let mut config = Config {
        opts: Options {
            sysroot: Sysroot::new(Some(settings.sdk.clone())),
            edition: Edition::Edition2024,
            output_types: OutputTypes::new(&[(OutputType::Metadata, None)]),
            ..Default::default()
        },
        input: project.input,
        crate_cfg: vec![],
        crate_check_cfg: vec![],
        output_dir: None,
        output_file: settings.output.clone().map(OutFileName::Real),
        ice_file: None,
        file_loader: loader,
        lint_caps: Default::default(),
        psess_created: None,
        track_state: None,
        register_lints: None,
        override_queries: None,
        extra_symbols: vec![],
        make_codegen_backend: None,
        using_internal_features: &INTERNAL,
    };
    if settings.android_image {
        config.opts.target_triple =
            rustc_target::spec::TargetTuple::from_tuple(android_image::TARGET);
        config.override_queries = Some(android_image::queries);
        config.opts.cg.debuginfo = rustc_session::config::DebugInfo::None;
    }
    if settings.json {
        use rustc_session::output::ErrorOutputType;
        let ErrorOutputType::HumanReadable { kind, color_config } = config.opts.error_format else {
            unreachable!()
        };
        config.opts.error_format = ErrorOutputType::Json {
            pretty: false,
            json_rendered: kind,
            color_config,
        };
    }
    config.opts.unstable_opts.crate_attr = vec![
        "no_std".into(),
        "forbid(unsafe_code)".into(),
        "crate_type=\"lib\"".into(),
    ];
    if settings.fast {
        use rustc_session::utils::CanonicalizedPath;
        let mut externs = std::collections::BTreeMap::new();
        let entry = |location| ExternEntry {
            location,
            is_private_dep: false,
            add_prelude: true,
            nounused_dep: true,
            force: false,
        };
        let names = if settings.script {
            &["alloc", "ui", "executor", "web", "script"][..]
        } else {
            &["alloc", "ui", "executor"][..]
        };
        for &name in names {
            externs.insert(
                name.to_owned(),
                entry(ExternLocation::FoundInLibrarySearchDirectories),
            );
        }
        for (name, path) in &settings.libs {
            let exact = [CanonicalizedPath::new(path.clone())].into_iter().collect();
            externs.insert(name.clone(), entry(ExternLocation::ExactPaths(exact)));
        }
        config.opts.externs = Externs::new(externs);
    }
    if settings.concurrent {
        config.opts.jobs.frontend = rustc_session::config::JobsMode::Sequential;
        config.opts.jobs.backend = rustc_session::config::JobsMode::Sequential;
    } else if let Ok(value) = std::env::var("TMIR_THREADS") {
        let n = value
            .parse::<std::num::NonZeroUsize>()
            .expect("positive TMIR_THREADS");
        if n.get() > 1 {
            config.opts.jobs.frontend = rustc_session::config::JobsMode::Parallel(n);
        }
    }
    // The Android loader accepts a plain C entry and has no guest catch boundary.
    config.opts.cg.panic = Some(if settings.android_image || cfg!(target_os = "android") {
        rustc_target::spec::PanicStrategy::Abort
    } else {
        rustc_target::spec::PanicStrategy::Unwind
    });
    config.opts.cg.overflow_checks = Some(true);
    config.opts.unstable_opts.mir_opt_level = Some(2);
    {
        config.make_codegen_backend = Some(Box::new(|_| {
            rustc_codegen_cranelift::__rustc_codegen_backend()
        }));
        config.opts.crate_name = Some("guest".into());
        // Incremental workers must finalize the query cache and linker even
        // in check mode so rustc publishes a complete snapshot.
        let build_graph = object && build_graph();
        let ram = (check || build_graph)
            && (settings.memory || std::env::var_os("TONIC_MEMORY_CHECK").is_some());
        let query_only = ram || (check && std::env::var_os("TONIC_QUERY_ONLY").is_some());
        if query_only {
            // Compute the crate hash from HIR without encoding a crate metadata file.
            config.opts.unstable_opts.metadata_crate_hash = false;
        }
        let incremental = !settings.android_image
            && (query_only || (!settings.json && std::env::var_os("TONIC_INCREMENTAL").is_some()));
        if incremental {
            config.opts.incremental = Some(if ram { "@tonic-ram" } else { "incr" }.into());
        }
        let metadata = incremental || std::env::var_os("TONIC_METADATA").is_some();
        if !check {
            config.opts.output_types = OutputTypes::new(&[(
                if object {
                    OutputType::Object
                } else {
                    OutputType::Exe
                },
                None,
            )]);
            let units = if build_graph {
                config.opts.unstable_opts.disable_incr_comp_backend_caching =
                    std::env::var_os("CRUSTY_NO_CGU_REUSE").is_some();
                config.opts.cg.lto = rustc_session::config::LtoCli::No;
                *rustc_codegen_cranelift::native_cache::BUILD_UNITS
                    .get()
                    .unwrap()
            } else if object {
                1
            } else {
                std::env::var("TONIC_CGUS")
                    .map_or(1, |s| s.parse::<std::num::NonZeroUsize>().unwrap().get())
            };
            config.opts.cli_forced_codegen_units = Some(units);
            config.opts.cg.codegen_units = Some(units);
            if settings.fast || std::env::var_os("TONIC_MOVES").is_some() {
                config.opts.unstable_opts.mir_move_elimination = true;
            }
            if let Ok(level) = std::env::var("TONIC_MIR_LEVEL") {
                config.opts.unstable_opts.mir_opt_level = Some(level.parse().unwrap());
            }
            if let Some(limit) = std::env::var("TONIC_INLINE")
                .ok()
                .or_else(|| settings.fast.then(|| "150".to_owned()))
            {
                let limit = limit.parse().unwrap();
                config.opts.unstable_opts.inline_mir = Some(true);
                config.opts.unstable_opts.inline_mir_threshold = Some(limit);
                config.opts.unstable_opts.inline_mir_hint_threshold = Some(limit * 2);
            }
            if settings.fast || std::env::var_os("CLIF_OPT").is_some() {
                config.opts.optimize = rustc_session::config::OptLevel::More;
            }
        }
        return run_compiler(config, move |compiler| {
            let backend = compiler.codegen_backend.as_ref();
            let krate = parse(&compiler.sess);
            let (linker, session) = create_and_enter_global_ctxt(compiler, krate, |tcx| {
                passes::full_analysis(tcx);
                if settings.android_image {
                    android_image::validate_entry(tcx);
                }
                if check && !metadata {
                    return None;
                }
                let meta = if query_only || object {
                    Default::default()
                } else {
                    passes::finish_and_emit_metadata(tcx)
                };
                Some(rustc_interface::Linker::codegen_and_build_linker(
                    tcx, backend, meta,
                ))
            });
            if let Some(linker) = linker {
                linker.link(&compiler.sess, session, backend);
                if build_graph {
                    let objects = rustc_incremental::crusty_objects();
                    assert!(!objects.is_empty());
                    if objects.len() == 1 {
                        return objects[0].1.to_vec();
                    }
                    let mut bytes = app_key::BUNDLE.to_vec();
                    for (_, data) in objects {
                        bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
                        bytes.extend_from_slice(&data);
                    }
                    return bytes;
                }
                if object {
                    return rustc_codegen_cranelift::CRUSTY_OBJECT
                        .lock()
                        .unwrap()
                        .take()
                        .expect("missing Cranelift object");
                }
                if check || settings.output.is_some() {
                    return Vec::new();
                }
                std::fs::read("libguest.rlib").expect("guest archive")
            } else {
                Vec::new()
            }
        });
    }
}
