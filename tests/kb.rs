//! Building and opening the knowledge base, and keyless search over it.

#![cfg(unix)]

mod common;

use docs_rag_rs::kb::{INDEX_FILE, Kb, KbError, SOURCES_FILE};
use docs_rag_rs::{answer, search};

#[test]
fn the_build_copies_whole_repositories_but_no_credentials_binaries_or_bundles() {
    let dir = common::scratch("build");
    let (kb, report) = common::build(&dir);
    assert_eq!(report.sources, 2);
    assert_eq!(report.documents, 5, "{report:?}");
    let skipped: Vec<&str> = report.skipped.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(skipped, ["stack/bundle.js", "stack/logo.png"]);
    assert_eq!(
        report.refused,
        [("stack/docs/SETUP.md".to_owned(), "Anthropic API key")]
    );
    let root = dir.join("kb");
    assert!(root.join("stack/docs/EVENTS.md").is_file());
    assert!(root.join("stack/docker-compose.yml").is_file());
    assert!(!root.join("stack/docs/SETUP.md").exists(), "refused whole");
    assert!(root.join("stack/src/main.rs").is_file(), "code is in");
    assert!(root.join(SOURCES_FILE).is_file());

    let index = std::fs::read_to_string(root.join(INDEX_FILE)).unwrap();
    assert!(index.contains("## stack @ v2.0.0"), "{index}");
    assert!(index.contains("- `stack/src/`: 1 files (.rs)"), "{index}");
    assert!(
        index.contains("- `stack/(root)`: 1 files (.yml)"),
        "{index}"
    );
    assert!(
        index.contains("- `pay/README.md` — Payments: Payments (#payments); Test cards (#test-cards); Refunds (#refunds)"),
        "{index}"
    );

    assert_eq!(kb.sources().len(), 2);
    let (source, info) = kb.document("pay/README.md").unwrap();
    assert_eq!(source.version, "v1.1.0");
    assert_eq!(info.title, "Payments");
    assert_eq!(kb.text("stack/docs/CARDS.md"), Some(common::CARDS));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_build_never_overwrites_a_folder() {
    let dir = common::scratch("overwrite");
    common::build(&dir);
    let error = docs_rag_rs::kb::build(&[], &dir.join("kb")).unwrap_err();
    assert!(matches!(error, KbError::NotEmpty(_)), "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_knowledge_base_says_how_to_build_one() {
    let error = Kb::open(std::path::Path::new("/nonexistent/kb")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "/nonexistent/kb is not a knowledge base: run `docs-rag build --out /nonexistent/kb` first"
    );
}

#[test]
fn citations_resolve_only_at_the_right_version_and_section() {
    let dir = common::scratch("resolve");
    let (kb, _) = common::build(&dir);
    assert!(kb.resolves("pay/README.md@v1.1.0"));
    assert!(kb.resolves("pay/README.md#refunds@v1.1.0"));
    assert!(!kb.resolves("pay/README.md#nope@v1.1.0"));
    assert!(!kb.resolves("pay/README.md@v9"));
    assert!(!kb.resolves("pay/MISSING.md@v1.1.0"));
    assert_eq!(
        kb.read("pay/README.md", Some("refunds")).unwrap(),
        "## Refunds\n\nRefunds travel over the event feed."
    );
    assert!(kb.read("pay/README.md", Some("nope")).is_err());
    assert!(kb.read("../etc/passwd", None).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn search_ranks_documents_and_cites_the_section_of_the_best_line() {
    let dir = common::scratch("search");
    let (kb, _) = common::build(&dir);
    let hits = search::search(
        &kb,
        "Which value of EVENTS_TRANSPORT is the default?",
        None,
        5,
    );
    assert_eq!(hits[0].citation, "stack/docs/EVENTS.md#transport@v2.0.0");
    assert_eq!(hits[0].lines[0].number, 7);
    let pay = search::search(&kb, "3-D Secure code", Some("pay"), 5);
    assert_eq!(pay.len(), 1);
    assert_eq!(pay[0].citation, "pay/README.md#test-cards@v1.1.0");
    assert_eq!(search::search(&kb, "kubernetes helm", None, 5), Vec::new());
    assert!(search::render(&hits).contains("cite as [stack/docs/EVENTS.md#transport@v2.0.0]"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_mock_answer_quotes_the_best_lines() {
    let dir = common::scratch("mock");
    let (kb, _) = common::build(&dir);
    let answer = answer::mock(&kb, "Which code completes 3-D Secure?", 3);
    assert!(!answer.refused);
    assert!(
        answer.answer.contains("[pay/README.md#test-cards@v1.1.0]"),
        "{}",
        answer.answer
    );
    assert!(answer.citations.iter().all(|c| c.verified));
    let none = answer::mock(&kb, "kubernetes helm", 3);
    assert!(none.refused);
    assert_eq!(
        none.answer,
        "The documentation does not cover this question. Searched: stack, pay."
    );
    std::fs::remove_dir_all(dir).unwrap();
}
