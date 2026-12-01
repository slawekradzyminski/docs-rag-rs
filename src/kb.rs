//! The knowledge base: plain files, no database. `docs-rag build` copies every repository (its
//! text files: documentation, specs and code) to `<kb>/<repo>/<path>` and writes two more files:
//!
//! - `INDEX.md`, the map the harness reads first: repositories, versions, Markdown documents with
//!   their titles and section anchors, and the other files counted by folder;
//! - `sources.json`, the same as data: what `Kb::open` loads to check citations.
//!
//! A file with anything that looks like a credential is left out whole, and named; so are binary
//! files and files over [`MAX_FILE_BYTES`].

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::corpus::{self, Checkout, chunk, secrets};

pub const SOURCES_FILE: &str = "sources.json";
pub const INDEX_FILE: &str = "INDEX.md";
/// Sections listed per document in `INDEX.md` (all of them are in `sources.json`).
const INDEX_SECTIONS: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum KbError {
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("{0} is not a knowledge base: run `docs-rag build --out {0}` first")]
    Missing(String),
    #[error("invalid knowledge base {path}: {message}")]
    Invalid { path: String, message: String },
    #[error("{0} is not empty; choose an empty or new folder")]
    NotEmpty(String),
    #[error("no document {0} in the knowledge base")]
    NoDocument(String),
    #[error(transparent)]
    Corpus(#[from] corpus::CorpusError),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> KbError + '_ {
    move |source| KbError::Io {
        path: path.display().to_string(),
        source,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Section {
    /// The heading path, `Payments > Refunds`.
    pub heading: String,
    /// GitHub-style anchor of the innermost heading.
    pub anchor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentInfo {
    pub path: String,
    pub title: String,
    /// Markdown sections in order; empty for Compose and JSON files.
    pub sections: Vec<Section>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceInfo {
    pub repo: String,
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub commit: String,
    pub version: String,
    pub documents: Vec<DocumentInfo>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SourcesFile {
    format: u32,
    built_by: String,
    sources: Vec<SourceInfo>,
}

/// An opened knowledge base, its documents in memory (a few megabytes).
#[derive(Debug, Clone)]
pub struct Kb {
    root: PathBuf,
    sources: Vec<SourceInfo>,
    texts: HashMap<String, String>,
}

/// `repo/path@version`, or `repo/path#anchor@version` for one section.
pub fn citation(repo: &str, path: &str, anchor: Option<&str>, version: &str) -> String {
    match anchor.filter(|a| !a.is_empty()) {
        Some(anchor) => format!("{repo}/{path}#{anchor}@{version}"),
        None => format!("{repo}/{path}@{version}"),
    }
}

/// The parts of a citation: (`repo/path`, anchor, version).
pub fn parse_citation(citation: &str) -> Option<(&str, Option<&str>, &str)> {
    let (located, version) = citation.rsplit_once('@')?;
    let (document, anchor) = match located.split_once('#') {
        Some((document, anchor)) => (document, Some(anchor)),
        None => (located, None),
    };
    document
        .contains('/')
        .then_some((document, anchor, version))
}

impl Kb {
    pub fn open(root: &Path) -> Result<Self, KbError> {
        let file = root.join(SOURCES_FILE);
        if !file.is_file() {
            return Err(KbError::Missing(root.display().to_string()));
        }
        let text = std::fs::read_to_string(&file).map_err(io(&file))?;
        let parsed: SourcesFile = serde_json::from_str(&text).map_err(|e| KbError::Invalid {
            path: file.display().to_string(),
            message: e.to_string(),
        })?;
        let mut texts = HashMap::new();
        for source in &parsed.sources {
            for document in &source.documents {
                let path = root.join(&source.repo).join(&document.path);
                let text = std::fs::read_to_string(&path).map_err(io(&path))?;
                texts.insert(format!("{}/{}", source.repo, document.path), text);
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            sources: parsed.sources,
            texts,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sources(&self) -> &[SourceInfo] {
        &self.sources
    }

    pub fn source(&self, repo: &str) -> Option<&SourceInfo> {
        self.sources.iter().find(|s| s.repo == repo)
    }

    pub fn documents(&self) -> impl Iterator<Item = (&SourceInfo, &DocumentInfo)> {
        self.sources
            .iter()
            .flat_map(|s| s.documents.iter().map(move |d| (s, d)))
    }

    /// `repo/path` → the document and its repository.
    pub fn document(&self, document: &str) -> Option<(&SourceInfo, &DocumentInfo)> {
        let (repo, path) = document.split_once('/')?;
        let source = self.source(repo)?;
        Some((source, source.documents.iter().find(|d| d.path == path)?))
    }

    /// The text of `repo/path`.
    pub fn text(&self, document: &str) -> Option<&str> {
        self.texts.get(document).map(String::as_str)
    }

    /// The text of `repo/path`, or of one of its sections: the section's heading line up to the
    /// next heading at the same or a higher level.
    pub fn read(&self, document: &str, anchor: Option<&str>) -> Result<String, KbError> {
        let text = self
            .text(document)
            .ok_or_else(|| KbError::NoDocument(document.to_owned()))?;
        let Some(anchor) = anchor.filter(|a| !a.is_empty()) else {
            return Ok(text.to_owned());
        };
        section(text, anchor).ok_or_else(|| KbError::NoDocument(format!("{document}#{anchor}")))
    }

    /// Does `citation` name a document (and section) of this knowledge base at its version?
    pub fn resolves(&self, citation: &str) -> bool {
        let Some((document, anchor, version)) = parse_citation(citation) else {
            return false;
        };
        let Some((source, info)) = self.document(document) else {
            return false;
        };
        source.version == version
            && anchor.is_none_or(|a| info.sections.iter().any(|s| s.anchor == a))
    }

    /// The text behind a citation, for the evaluation's judge.
    pub fn excerpt(&self, citation: &str) -> Option<String> {
        let (document, anchor, _) = parse_citation(citation)?;
        self.read(document, anchor).ok()
    }
}

/// Reads Markdown line by line and tells which lines are headings: their level and anchor.
/// Lines inside code fences are code, whatever they start with.
#[derive(Debug, Default)]
pub struct Headings {
    fenced: bool,
}

impl Headings {
    /// `(level, anchor)` when `line` is a heading.
    pub fn heading(&mut self, line: &str) -> Option<(usize, String)> {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            self.fenced = !self.fenced;
            return None;
        }
        if self.fenced || line.len() - trimmed.len() >= 4 {
            return None;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            Some((hashes, chunk::slug(trimmed[hashes..].trim())))
        } else {
            None
        }
    }
}

/// The lines of the section `anchor` of a Markdown text.
fn section(text: &str, anchor: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    let mut level = None;
    let mut headings = Headings::default();
    for line in text.lines() {
        match (level, headings.heading(line)) {
            (None, Some((hashes, slug))) if slug == anchor => {
                level = Some(hashes);
                out.push(line);
            }
            (Some(current), Some((hashes, _))) if hashes <= current => break,
            (Some(_), _) => out.push(line),
            (None, _) => {}
        }
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// What `build` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    pub sources: usize,
    pub documents: usize,
    pub bytes: u64,
    /// `repo/path` and the kind of credential it seemed to hold.
    pub refused: Vec<(String, &'static str)>,
    /// `repo/path` and why it was skipped.
    pub skipped: Vec<(String, String)>,
}

/// Files above this size are left out (bundled JavaScript, generated data).
pub const MAX_FILE_BYTES: u64 = 512 * 1024;

fn is_markdown(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}

fn credential(path: &str, text: &str) -> Option<&'static str> {
    if is_markdown(path) {
        let parsed = chunk::markdown(text, path);
        parsed
            .chunks
            .iter()
            .find_map(|c| secrets::credential_kind(&c.text))
    } else {
        secrets::credential_kind(text)
    }
}

fn describe(path: &str, text: &str) -> (String, Vec<Section>) {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    if !is_markdown(path) {
        return (file_name.to_owned(), Vec::new());
    }
    let parsed = chunk::markdown(text, file_name);
    let mut sections: Vec<Section> = Vec::new();
    for c in parsed.chunks.iter().filter(|c| !c.anchor.is_empty()) {
        if sections.last().is_none_or(|s| s.anchor != c.anchor) {
            sections.push(Section {
                heading: c.heading_path.join(" > "),
                anchor: c.anchor.clone(),
            });
        }
    }
    (parsed.title, sections)
}

/// Copies the selected documents of `checkouts` to `out` (absent or empty) and writes
/// `sources.json` and `INDEX.md`.
pub fn build(checkouts: &[Checkout], out: &Path) -> Result<BuildReport, KbError> {
    if std::fs::read_dir(out).is_ok_and(|mut d| d.next().is_some()) {
        return Err(KbError::NotEmpty(out.display().to_string()));
    }
    std::fs::create_dir_all(out).map_err(io(out))?;
    let mut report = BuildReport::default();
    let mut sources = Vec::new();
    for checkout in checkouts {
        let repo = &checkout.spec.name;
        let mut documents = Vec::new();
        for path in corpus::select_files(&checkout.root, &checkout.spec)? {
            let name = format!("{repo}/{path}");
            let from = checkout.root.join(&path);
            let size = std::fs::metadata(&from).map_err(io(&from))?.len();
            if size > MAX_FILE_BYTES {
                report
                    .skipped
                    .push((name, format!("{} KB is too large", size / 1024)));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&from) else {
                report.skipped.push((name, "binary".into()));
                continue;
            };
            if let Some(kind) = credential(&path, &text) {
                tracing::warn!("Left out {name}: it looks like it holds a {kind}");
                report.refused.push((name, kind));
                continue;
            }
            let to = out.join(repo).join(&path);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(io(parent))?;
            }
            std::fs::write(&to, &text).map_err(io(&to))?;
            let (title, sections) = describe(&path, &text);
            report.bytes += text.len() as u64;
            documents.push(DocumentInfo {
                path,
                title,
                sections,
                bytes: text.len() as u64,
            });
        }
        report.documents += documents.len();
        sources.push(SourceInfo {
            repo: repo.clone(),
            url: checkout.spec.url.clone(),
            git_ref: checkout.spec.git_ref.clone(),
            commit: checkout.commit.clone(),
            version: checkout.version.clone(),
            documents,
        });
    }
    report.sources = sources.len();
    let index = index(&sources);
    let index_path = out.join(INDEX_FILE);
    std::fs::write(&index_path, index).map_err(io(&index_path))?;
    let file = SourcesFile {
        format: 1,
        built_by: concat!("docs-rag ", env!("CARGO_PKG_VERSION")).to_owned(),
        sources,
    };
    let sources_path = out.join(SOURCES_FILE);
    std::fs::write(
        &sources_path,
        serde_json::to_string_pretty(&file).expect("serializable"),
    )
    .map_err(io(&sources_path))?;
    Ok(report)
}

/// `INDEX.md`: the map of the knowledge base. Every Markdown document with its title and
/// sections; the other files (code, specs, configuration) counted by folder.
pub fn index(sources: &[SourceInfo]) -> String {
    let mut out = String::from(
        "# Knowledge base\n\nThe repositories of the awesome-localstack training stack, whole \
(documentation, specs and code), one folder per repository, each at the version below. Cite a \
file as `[repo/path@version]` or a section of a Markdown document as \
`[repo/path#anchor@version]`, with the anchors listed here.\n",
    );
    for source in sources {
        let _ = write!(
            out,
            "\n## {} @ {}\n\n{} at `{}` (commit {}).\n\nDocuments:\n\n",
            source.repo, source.version, source.url, source.git_ref, source.commit
        );
        let mut folders: std::collections::BTreeMap<
            String,
            (usize, std::collections::BTreeSet<String>),
        > = std::collections::BTreeMap::new();
        for document in &source.documents {
            if !is_markdown(&document.path) {
                let folder = document
                    .path
                    .rsplit_once('/')
                    .map_or("(root)".to_owned(), |(dir, _)| {
                        dir.split('/').take(2).collect::<Vec<_>>().join("/") + "/"
                    });
                let extension = document
                    .path
                    .rsplit_once('.')
                    .map_or("(none)".to_owned(), |(_, e)| format!(".{e}"));
                let entry = folders.entry(folder).or_default();
                entry.0 += 1;
                entry.1.insert(extension);
                continue;
            }
            let _ = write!(
                out,
                "- `{}/{}` — {}",
                source.repo, document.path, document.title
            );
            let sections: Vec<String> = document
                .sections
                .iter()
                .filter(|s| s.heading.matches(" > ").count() <= 1)
                .take(INDEX_SECTIONS)
                .map(|s| {
                    format!(
                        "{} (#{})",
                        s.heading.rsplit(" > ").next().unwrap_or(""),
                        s.anchor
                    )
                })
                .collect();
            if !sections.is_empty() {
                let _ = write!(out, ": {}", sections.join("; "));
            }
            out.push('\n');
        }
        if !folders.is_empty() {
            out.push_str("\nOther files:\n\n");
            for (folder, (count, extensions)) in folders {
                let extensions: Vec<String> = extensions.into_iter().collect();
                let _ = writeln!(
                    out,
                    "- `{}/{folder}`: {count} files ({})",
                    source.repo,
                    extensions.join(", ")
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# Payments\n\nIntro.\n\n## Test cards\n\nCard 3220 needs 3-D Secure.\n\n```md\n# not a heading\n```\n\n### Codes\n\n123456\n\n## Refunds\n\nVia the feed.\n";

    #[test]
    fn sections_run_to_the_next_heading_at_their_level() {
        let cards = section(DOC, "test-cards").unwrap();
        assert!(cards.starts_with("## Test cards"));
        assert!(cards.contains("# not a heading"), "fenced lines stay");
        assert!(cards.contains("123456"), "subsections are included");
        assert!(!cards.contains("Via the feed"));
        assert_eq!(section(DOC, "codes").unwrap(), "### Codes\n\n123456\n");
        assert_eq!(section(DOC, "missing"), None);
    }

    #[test]
    fn citations_parse() {
        assert_eq!(
            parse_citation("pay/docs/A.md#refunds@v1.1.0"),
            Some(("pay/docs/A.md", Some("refunds"), "v1.1.0"))
        );
        assert_eq!(
            parse_citation("pay/README.md@abc1234"),
            Some(("pay/README.md", None, "abc1234"))
        );
        assert_eq!(parse_citation("README.md@v1"), None);
        assert_eq!(citation("pay", "README.md", None, "v1"), "pay/README.md@v1");
        assert_eq!(
            citation("pay", "README.md", Some("x"), "v1"),
            "pay/README.md#x@v1"
        );
    }

    #[test]
    fn documents_are_described_by_title_and_sections() {
        let (title, sections) = describe("docs/PAY.md", DOC);
        assert_eq!(title, "Payments");
        let anchors: Vec<&str> = sections.iter().map(|s| s.anchor.as_str()).collect();
        assert_eq!(anchors, ["payments", "test-cards", "codes", "refunds"]);
        assert_eq!(sections[2].heading, "Payments > Test cards > Codes");
        assert_eq!(
            describe("docker-compose.yml", "services: {}").0,
            "docker-compose.yml"
        );
    }

    #[test]
    fn credentials_are_found_in_markdown_and_other_files() {
        let key = format!("sk-ant-{}", "x9".repeat(20));
        assert_eq!(
            credential(
                "README.md",
                &format!("# Setup\n\nexport ANTHROPIC_API_KEY={key}\n")
            ),
            Some("Anthropic API key")
        );
        assert_eq!(
            credential("compose.yml", &format!("ANTHROPIC_API_KEY: {key}")),
            Some("Anthropic API key")
        );
        assert_eq!(credential("README.md", DOC), None);
    }
}
