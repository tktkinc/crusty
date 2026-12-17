//! Only the trusted CLI reads source files. rustc gets a closed, in-memory view.
use rustc_session::config::Input;
use rustc_span::{FileName, source_map::FileLoader};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub struct Sources(BTreeMap<PathBuf, Arc<str>>);
impl FileLoader for Sources {
    fn file_exists(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }
    fn read_file(&self, path: &Path) -> io::Result<String> {
        self.0
            .get(path)
            .map(|s| s.to_string())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "source is not in this project"))
    }
    fn read_binary_file(&self, _: &Path) -> io::Result<Arc<[u8]>> {
        Err(io::Error::other("binary includes are disabled"))
    }
    fn current_directory(&self) -> io::Result<PathBuf> {
        Ok("/app".into())
    }
}

pub struct Project {
    pub input: Input,
    pub sources: Box<dyn FileLoader + Send + Sync>,
}

pub fn source(input: String, name: String) -> Project {
    Project {
        input: Input::Str {
            name: FileName::Custom(name),
            input,
        },
        sources: Box::<Sources>::default(),
    }
}

/// Explicit directory input only. Neither symlinks nor unrequested neighboring
/// directories are followed. Select platform files before parsing the crate.
pub fn directory(root: &Path) -> io::Result<Project> {
    fn collect(
        dir: &Path,
        virtual_dir: &Path,
        names: &mut BTreeMap<PathBuf, PathBuf>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with('.') || name == "target" {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                collect(&entry.path(), &virtual_dir.join(name), names)?;
            } else if ty.is_file()
                && let Some(stem) = name.strip_suffix(".rs")
            {
                if let Some(base) = stem.strip_suffix(".macos") {
                    names.insert(virtual_dir.join(format!("{base}.rs")), entry.path());
                } else if !stem.contains('.') {
                    names
                        .entry(virtual_dir.join(name))
                        .or_insert_with(|| entry.path());
                }
            }
        }
        Ok(())
    }
    let mut names = BTreeMap::new();
    collect(root, Path::new("/app"), &mut names)?;
    let entry = PathBuf::from("/app/app.rs");
    if !names.contains_key(&entry) {
        return Err(io::Error::other("missing app.rs entry point"));
    }
    let mut sources = Sources::default();
    for (name, path) in names {
        let src = fs::read_to_string(&path)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        sources.0.insert(name, src.into());
    }
    Ok(Project {
        input: Input::File(entry),
        sources: Box::new(sources),
    })
}

/// Resolve platform overrides before rustc sees the source namespace.
pub fn virtual_project(files: &BTreeMap<String, Arc<str>>) -> Project {
    let mut sources = Sources::default();
    for (name, text) in files {
        let path = Path::new("/app").join(name);
        let stem = path.file_stem().unwrap().to_str().unwrap();
        if let Some(base) = stem.strip_suffix(".macos") {
            sources
                .0
                .insert(path.with_file_name(format!("{base}.rs")), text.clone());
        } else if !stem.contains('.') {
            sources.0.entry(path).or_insert_with(|| text.clone());
        }
    }
    Project {
        input: Input::File("/app/app.rs".into()),
        sources: Box::new(sources),
    }
}
