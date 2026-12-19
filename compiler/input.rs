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

pub type Origins = BTreeMap<PathBuf, PathBuf>;

pub fn valid_platform(name: &str) -> bool {
    name.len() <= 32
        && name.starts_with(|ch: char| ch.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[derive(Clone)]
pub struct Selection {
    suffixes: Vec<String>,
}

impl Selection {
    pub fn new(platform: &str, l4: bool) -> Self {
        let platform_suffix = format!(".{platform}");
        let suffixes = if l4 {
            vec![
                format!("{platform_suffix}.l4"),
                platform_suffix,
                ".l4".into(),
                String::new(),
            ]
        } else {
            vec![platform_suffix, String::new()]
        };
        Self { suffixes }
    }

    pub fn cache_id(&self, sdk: [u8; 32]) -> [u8; 32] {
        let mut hash = blake3::Hasher::new();
        hash.update(b"crusty/source-selection/v1");
        hash.update(&sdk);
        for suffix in &self.suffixes {
            hash.update(suffix.as_bytes());
            hash.update(b"\0");
        }
        *hash.finalize().as_bytes()
    }

    pub fn candidates<'a>(&'a self, name: &'a str) -> impl Iterator<Item = String> + 'a {
        let stem = name.strip_suffix(".rs").filter(|stem| {
            stem.rsplit('/')
                .next()
                .is_some_and(|base| !base.contains('.'))
        });
        self.suffixes
            .iter()
            .filter_map(move |suffix| Some(format!("{}{suffix}.rs", stem?)))
    }

    fn logical(&self, name: &str) -> Option<(String, usize)> {
        let stem = name.strip_suffix(".rs")?;
        let (base, suffix) = stem.split_at(stem.find('.').unwrap_or(stem.len()));
        if base.is_empty() {
            return None;
        }
        let rank = self.suffixes.iter().position(|item| item == suffix)?;
        Some((format!("{base}.rs"), rank))
    }

    fn insert<T>(&self, names: &mut BTreeMap<PathBuf, (usize, T)>, path: &Path, value: T) {
        use std::collections::btree_map::Entry;
        let Some((logical, rank)) = path
            .file_name()
            .and_then(|name| self.logical(name.to_str()?))
        else {
            return;
        };
        match names.entry(path.with_file_name(logical)) {
            Entry::Vacant(entry) => {
                entry.insert((rank, value));
            }
            Entry::Occupied(mut entry) if rank < entry.get().0 => {
                entry.insert((rank, value));
            }
            Entry::Occupied(_) => {}
        }
    }
}

/// Explicit directory input only. Neither symlinks nor unrequested neighboring
/// directories are followed. Select platform files before parsing the crate.
pub fn directory(root: &Path, selection: &Selection) -> io::Result<(Project, Origins)> {
    fn collect(
        dir: &Path,
        virtual_dir: &Path,
        selection: &Selection,
        names: &mut BTreeMap<PathBuf, (usize, PathBuf)>,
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
                collect(&entry.path(), &virtual_dir.join(name), selection, names)?;
            } else if ty.is_file() {
                selection.insert(names, &virtual_dir.join(name), entry.path());
            }
        }
        Ok(())
    }
    let mut names = BTreeMap::new();
    collect(root, Path::new("/app"), selection, &mut names)?;
    let entry = PathBuf::from("/app/app.rs");
    if !names.contains_key(&entry) {
        return Err(io::Error::other("missing app.rs entry point"));
    }
    let mut sources = Sources::default();
    let mut origins = Origins::new();
    for (name, (_, path)) in names {
        let src = fs::read_to_string(&path)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        if path.file_name() != name.file_name() {
            origins.insert(name.clone(), path);
        }
        sources.0.insert(name, src.into());
    }
    Ok((
        Project {
            input: Input::File(entry),
            sources: Box::new(sources),
        },
        origins,
    ))
}

/// Resolve platform overrides before rustc sees the source namespace.
pub fn virtual_project(files: &BTreeMap<String, Arc<str>>, selection: &Selection) -> Project {
    let mut names = BTreeMap::new();
    for (name, text) in files {
        selection.insert(&mut names, &Path::new("/app").join(name), text.clone());
    }
    Project {
        input: Input::File("/app/app.rs".into()),
        sources: Box::new(Sources(
            names
                .into_iter()
                .map(|(path, (_, text))| (path, text))
                .collect(),
        )),
    }
}

/// Keep the user's line numbers and allow a trailing line comment.
pub fn script(text: &str) -> String {
    format!("script::entry!{{{text}\n}}")
}
