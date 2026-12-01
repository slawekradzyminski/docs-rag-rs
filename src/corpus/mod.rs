//! The corpus: the manifest (`corpus.toml`), fetching each repository at its ref, selecting files
//! by the allowlist and chunking them.

pub mod chunk;
pub mod fetch;
pub mod secrets;
pub mod spec;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

pub use chunk::{Chunk, Parsed};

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

/// What a file is, which decides how it is chunked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Markdown,
    Compose,
    OpenApi,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Compose => "compose",
            Self::OpenApi => "openapi",
        }
    }

    fn of(path: &str) -> Option<Self> {
        let extension = Path::new(path)
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase();
        match extension.as_str() {
            "md" => Some(Self::Markdown),
            "yml" | "yaml" => Some(Self::Compose),
            "json" => Some(Self::OpenApi),
            _ => None,
        }
    }
}

/// One file of a repository, chunked.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub path: String,
    pub kind: Kind,
    pub parsed: Parsed,
}

/// A chunk left out because it looked like a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub path: String,
    pub heading: String,
    pub kind: &'static str,
}

/// A repository checked out at its ref and read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub spec: RepoSpec,
    pub commit: String,
    pub version: String,
    pub documents: Vec<Document>,
    /// Reported at ingest; not part of a snapshot.
    #[serde(skip)]
    pub refused: Vec<Refused>,
    #[serde(skip)]
    pub skipped: Vec<(String, String)>,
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
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != "node_modules")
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

/// Reads and chunks the selected files of a checked-out repository.
pub fn read_source(root: &Path, spec: &RepoSpec, commit: &str) -> Result<Source, CorpusError> {
    let mut documents = Vec::new();
    let mut refused = Vec::new();
    let mut skipped = Vec::new();
    for path in select_files(root, spec)? {
        let Some(kind) = Kind::of(&path) else {
            skipped.push((path, "unsupported file type".to_owned()));
            continue;
        };
        let full = root.join(&path);
        let text = std::fs::read_to_string(&full).map_err(|source| CorpusError::Read {
            path: full.display().to_string(),
            source,
        })?;
        let file_name = path.rsplit('/').next().unwrap_or(&path);
        let parsed = match kind {
            Kind::Markdown => chunk::markdown(&text, file_name),
            Kind::Compose => spec::compose(&text, file_name),
            Kind::OpenApi => match spec::openapi(&text, file_name) {
                Ok(parsed) => parsed,
                Err(error) => {
                    skipped.push((path, format!("not an OpenAPI JSON document: {error}")));
                    continue;
                }
            },
        };
        let mut chunks = Vec::with_capacity(parsed.chunks.len());
        for chunk in parsed.chunks {
            match secrets::credential_kind(&chunk.text) {
                Some(credential) => refused.push(Refused {
                    path: path.clone(),
                    heading: chunk.heading_path.join(" > "),
                    kind: credential,
                }),
                None => chunks.push(chunk),
            }
        }
        documents.push(Document {
            path,
            kind,
            parsed: Parsed {
                title: parsed.title,
                chunks,
            },
        });
    }
    Ok(Source {
        spec: spec.clone(),
        version: fetch::version_label(&spec.git_ref, commit),
        commit: commit.to_owned(),
        documents,
        refused,
        skipped,
    })
}

/// Where each repository's files come from.
#[derive(Debug, Clone)]
pub enum Origin {
    /// Shallow fetches into this cache directory.
    Fetch(PathBuf),
    /// Existing checkouts, `<dir>/<repo name>`, used as they are (their HEAD is the version).
    Local(PathBuf),
}

/// Fetches (or finds) and reads every repository of the manifest, in manifest order.
/// `overrides` maps a repository name to a local checkout used instead.
pub fn collect<S: std::hash::BuildHasher>(
    manifest: &Manifest,
    origin: &Origin,
    overrides: &HashMap<String, PathBuf, S>,
) -> Result<Vec<Source>, CorpusError> {
    let mut sources = Vec::new();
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
        sources.push(read_source(&root, &spec, &commit)?);
    }
    Ok(sources)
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

    #[test]
    fn credential_chunks_are_refused_and_named() {
        let root = std::env::temp_dir().join(format!("docs-rag-refuse-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let key = format!("sk-ant-{}", "x9".repeat(20));
        std::fs::write(
            root.join("README.md"),
            format!("# Setup\n\nRun it.\n\n## Key\n\nexport ANTHROPIC_API_KEY={key}\n"),
        )
        .unwrap();
        let spec = RepoSpec {
            name: "r".into(),
            url: String::new(),
            git_ref: "v1.0.0".into(),
            include: vec!["README.md".into()],
            exclude: vec![],
        };
        let source = read_source(&root, &spec, &"a".repeat(40)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            source.refused,
            [Refused {
                path: "README.md".into(),
                heading: "Setup > Key".into(),
                kind: "Anthropic API key"
            }]
        );
        assert_eq!(source.documents[0].parsed.chunks.len(), 1);
        assert_eq!(source.version, "v1.0.0");
    }
}
