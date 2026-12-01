//! The corpus: the manifest (`corpus.toml`), fetching each repository at its ref and selecting
//! its files (every file unless the manifest narrows it, never secrets). `kb` turns the
//! selection into the knowledge base.

pub mod chunk;
pub mod fetch;
pub mod secrets;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

/// Folders never walked: version control, dependencies and build output.
const SKIPPED_DIRS: [&str; 6] = [".git", "node_modules", "target", "dist", "build", ".venv"];

/// Excluded whatever a manifest lists: environment files, secrets, Vault and Ansible vault files.
pub const ALWAYS_EXCLUDED: [&str; 8] = [
    "**/.env",
    "**/.env*",
    "**/secrets/**",
    "**/vault/**",
    "**/*vault*.yml",
    "**/*vault*.yaml",
    "**/*.pem",
    "**/*.key",
];

#[derive(Debug, thiserror::Error)]
pub enum CorpusError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid manifest {path}: {message}")]
    Manifest { path: String, message: String },
    #[error("invalid glob {glob:?} for {repo}: {source}")]
    Glob {
        repo: String,
        glob: String,
        source: globset::Error,
    },
    #[error(transparent)]
    Fetch(#[from] fetch::FetchError),
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RepoSpec {
    pub name: String,
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// Globs of the files to take; every file when absent.
    #[serde(default = "everything")]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(rename = "repo")]
    pub repos: Vec<RepoSpec>,
}

impl Manifest {
    pub fn parse(text: &str, path: &str) -> Result<Self, CorpusError> {
        let manifest: Self = toml::from_str(text).map_err(|e| CorpusError::Manifest {
            path: path.to_owned(),
            message: e.to_string(),
        })?;
        let mut seen = std::collections::HashSet::new();
        for repo in &manifest.repos {
            if !seen.insert(&repo.name) {
                return Err(CorpusError::Manifest {
                    path: path.to_owned(),
                    message: format!("repository {} is listed twice", repo.name),
                });
            }
        }
        Ok(manifest)
    }

    pub fn load(path: &Path) -> Result<Self, CorpusError> {
        let text = std::fs::read_to_string(path).map_err(|source| CorpusError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text, &path.display().to_string())
    }
}

fn everything() -> Vec<String> {
    vec!["**".to_owned()]
}

fn glob_set(repo: &str, globs: &[String]) -> Result<GlobSet, CorpusError> {
    let mut builder = GlobSetBuilder::new();
    for glob in globs {
        builder.add(
            GlobBuilder::new(glob)
                .literal_separator(true)
                .build()
                .map_err(|source| CorpusError::Glob {
                    repo: repo.to_owned(),
                    glob: glob.clone(),
                    source,
                })?,
        );
    }
    builder.build().map_err(|source| CorpusError::Glob {
        repo: repo.to_owned(),
        glob: globs.join(", "),
        source,
    })
}

/// Repository-relative paths (with `/`) of the files the spec selects, sorted.
pub fn select_files(root: &Path, spec: &RepoSpec) -> Result<Vec<String>, CorpusError> {
    let include = glob_set(&spec.name, &spec.include)?;
    let mut excluded: Vec<String> = ALWAYS_EXCLUDED.iter().map(|g| (*g).to_owned()).collect();
    excluded.extend(spec.exclude.iter().cloned());
    let exclude = glob_set(&spec.name, &excluded)?;
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| !SKIPPED_DIRS.iter().any(|d| e.file_name() == *d))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
    {
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if include.is_match(&relative) && !exclude.is_match(&relative) {
            files.push(relative);
        }
    }
    files.sort();
    Ok(files)
}

/// Where each repository's files come from.
#[derive(Debug, Clone)]
pub enum Origin {
    /// Shallow fetches into this cache directory.
    Fetch(PathBuf),
    /// Existing checkouts, `<dir>/<repo name>`, used as they are (their HEAD is the version).
    Local(PathBuf),
}

/// One repository on disk at a known commit.
#[derive(Debug, Clone)]
pub struct Checkout {
    pub root: PathBuf,
    /// The spec; for a local checkout its ref is the commit it has checked out.
    pub spec: RepoSpec,
    pub commit: String,
    /// The tag, or the commit's first seven characters.
    pub version: String,
}

/// Fetches (or finds) every repository of the manifest, in manifest order. `overrides` maps a
/// repository name to a local checkout used instead.
pub fn checkout<S: std::hash::BuildHasher>(
    manifest: &Manifest,
    origin: &Origin,
    overrides: &HashMap<String, PathBuf, S>,
) -> Result<Vec<Checkout>, CorpusError> {
    let mut checkouts = Vec::new();
    for spec in &manifest.repos {
        let (root, local) = match (overrides.get(&spec.name), origin) {
            (Some(path), _) => (path.clone(), true),
            (None, Origin::Local(dir)) => (dir.join(&spec.name), true),
            (None, Origin::Fetch(cache)) => (
                fetch::fetch(cache, &spec.name, &spec.url, &spec.git_ref)?,
                false,
            ),
        };
        tracing::info!(
            "Reading {} from {}{}",
            spec.name,
            root.display(),
            if local { " (local checkout)" } else { "" }
        );
        let commit = fetch::head_commit(&root)?;
        let mut spec = spec.clone();
        if local {
            // A local checkout is read at whatever it has checked out; say so in the version.
            spec.git_ref.clone_from(&commit);
        }
        checkouts.push(Checkout {
            root,
            version: fetch::version_label(&spec.git_ref, &commit),
            spec,
            commit,
        });
    }
    Ok(checkouts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_in_the_repository_parses() {
        let manifest = Manifest::load(Path::new("corpus.toml")).unwrap();
        assert!(manifest.repos.len() >= 9);
        assert!(
            manifest
                .repos
                .iter()
                .any(|r| r.name == "awesome-localstack")
        );
    }

    #[test]
    fn duplicate_repositories_are_rejected() {
        let text = "[[repo]]\nname='a'\nurl='u'\nref='r'\ninclude=[]\n[[repo]]\nname='a'\nurl='u'\nref='r'\ninclude=[]\n";
        let error = Manifest::parse(text, "m.toml").unwrap_err();
        assert!(error.to_string().contains("listed twice"), "{error}");
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text = "[[repo]]\nname='a'\nurl='u'\nref='r'\ninclude=[]\nincludes=[]\n";
        assert!(Manifest::parse(text, "m.toml").is_err());
    }

    #[test]
    fn selection_honours_includes_and_the_permanent_excludes() {
        let root = std::env::temp_dir().join(format!("docs-rag-select-{}", std::process::id()));
        for file in [
            "README.md",
            "docs/a.md",
            "docs/deep/b.md",
            "docs/secrets/c.md",
            "docs/.env.md",
            "src/main.rs",
            "docker-compose.yml",
            "ansible/vault.yml",
            "node_modules/x/README.md",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "# x\n\ntext\n").unwrap();
        }
        let spec = RepoSpec {
            name: "r".into(),
            url: String::new(),
            git_ref: "v1".into(),
            include: vec![
                "README.md".into(),
                "docs/**/*.md".into(),
                "docker-compose*.yml".into(),
                "ansible/*.yml".into(),
            ],
            exclude: vec!["docs/deep/**".into()],
        };
        let files = select_files(&root, &spec).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(files, ["README.md", "docker-compose.yml", "docs/a.md"]);
    }
}
