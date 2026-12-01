//! The index on a real PostgreSQL: replacing it, ranking, filters, reading documents and
//! listing sources. The corpus is a small synthetic one, read through the same chunkers.

mod common;

use docs_rag_rs::corpus::{self, Kind, RepoSpec, Source};
use docs_rag_rs::index;
use sqlx::PgPool;

fn markdown(path: &str, text: &str) -> corpus::Document {
    corpus::Document {
        path: path.into(),
        kind: Kind::Markdown,
        parsed: corpus::chunk::markdown(text, path),
    }
}

fn source(name: &str, version: &str, documents: Vec<corpus::Document>) -> Source {
    Source {
        spec: RepoSpec {
            name: name.into(),
            url: format!("https://example.test/{name}.git"),
            git_ref: version.into(),
            include: vec![],
            exclude: vec![],
        },
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        version: version.into(),
        documents,
        refused: vec![],
        skipped: vec![],
    }
}

fn corpus() -> Vec<Source> {
    vec![
        source(
            "stack",
            "abc1234",
            vec![
                markdown(
                    "docs/EVENTS.md",
                    "# Event transport\n\nServices exchange commerce events.\n\n\
                     ## Choosing a transport\n\nSet `EVENTS_TRANSPORT` to `feed` (the default) or `broker`.\n\n\
                     ## Refund events\n\nThe backend publishes `card-refund.requested` when an order is refunded.\n",
                ),
                markdown(
                    "docs/PROFILES.md",
                    "# Profiles\n\nThe lightweight profile keeps PostgreSQL on tmpfs, so data is lost on recreate.\n\n\
                     ## Full\n\nThe full profile keeps a named volume and sends emails through ActiveMQ to Mailpit.\n",
                ),
                markdown(
                    "docs/NOISE.md",
                    "# Service notes\n\nThe service runs. Another service runs. Every service is a service.\n",
                ),
            ],
        ),
        source(
            "payment-service-rs",
            "v1.1.0",
            vec![markdown(
                "README.md",
                "# payment-service-rs\n\nSimulated card payments.\n\n## Test cards\n\n\
                 Card 4000 0000 0000 3220 requires 3-D Secure with the code 123456.\n",
            )],
        ),
    ]
}

async fn indexed() -> Option<PgPool> {
    let pool = common::migrated_pool().await?;
    index::replace(&pool, &corpus()).await.unwrap();
    Some(pool)
}

#[tokio::test]
async fn replace_counts_and_is_repeatable() {
    let Some(pool) = common::migrated_pool().await else {
        return;
    };
    let first = index::replace(&pool, &corpus()).await.unwrap();
    assert_eq!(first.sources, 2);
    assert_eq!(first.documents, 4);
    let second = index::replace(&pool, &corpus()).await.unwrap();
    assert_eq!(first, second);
    let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM chunks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(usize::try_from(chunks).unwrap(), second.chunks);
    let words: i64 = sqlx::query_scalar("SELECT count(*) FROM term_stats")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(words > 10, "{words}");
}

#[tokio::test]
async fn the_chunk_with_the_answer_ranks_first() {
    let Some(pool) = indexed().await else { return };
    let hits = index::search(&pool, "Which code completes 3-D Secure?", None, 3)
        .await
        .unwrap();
    assert_eq!(
        hits[0].citation,
        "payment-service-rs/README.md#test-cards@v1.1.0"
    );
    assert!(hits[0].content.contains("123456"));
}

#[tokio::test]
async fn identifiers_find_the_section_that_names_them() {
    let Some(pool) = indexed().await else { return };
    let hits = index::search(&pool, "EVENTS_TRANSPORT", None, 3)
        .await
        .unwrap();
    assert_eq!(
        hits[0].citation,
        "stack/docs/EVENTS.md#choosing-a-transport@abc1234"
    );
    assert!(hits[0].identifier_rank.is_some());
    let hits = index::search(&pool, "who publishes card-refund.requested?", None, 3)
        .await
        .unwrap();
    assert_eq!(hits[0].anchor, "refund-events");
}

#[tokio::test]
async fn rare_terms_outweigh_common_ones() {
    let Some(pool) = indexed().await else { return };
    // "service" is everywhere (and the noise document repeats it); "Mailpit" is in one chunk.
    let hits = index::search(&pool, "service service Mailpit", None, 3)
        .await
        .unwrap();
    assert_eq!(hits[0].citation, "stack/docs/PROFILES.md#full@abc1234");
}

#[tokio::test]
async fn the_repository_filter_and_the_limit_apply() {
    let Some(pool) = indexed().await else { return };
    let hits = index::search(&pool, "card payments events", Some("stack"), 10)
        .await
        .unwrap();
    assert_ne!(hits.len(), 0);
    assert!(hits.iter().all(|h| h.repo == "stack"));
    let one = index::search(&pool, "profile", None, 1).await.unwrap();
    assert_eq!(one.len(), 1);
}

#[tokio::test]
async fn nothing_matches_an_unrelated_question() {
    let Some(pool) = indexed().await else { return };
    let hits = index::search(&pool, "capital of France", None, 5)
        .await
        .unwrap();
    assert!(hits.is_empty(), "{hits:?}");
    let hits = index::search(&pool, "the of and", None, 5).await.unwrap();
    assert!(hits.is_empty(), "stop words only: {hits:?}");
}

#[tokio::test]
async fn one_document_cannot_fill_every_place() {
    let Some(pool) = indexed().await else { return };
    // All three chunks of EVENTS.md match better than the one profile chunk, yet the third
    // comes only after it: two chunks per document before other documents get a turn.
    let hits = index::search(
        &pool,
        "transport events refund commerce lightweight",
        None,
        10,
    )
    .await
    .unwrap();
    let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "docs/EVENTS.md",
            "docs/EVENTS.md",
            "docs/PROFILES.md",
            "docs/EVENTS.md"
        ]
    );
}

#[tokio::test]
async fn documents_are_read_whole_or_by_section() {
    let Some(pool) = indexed().await else { return };
    let whole = index::read_document(&pool, "stack", "docs/EVENTS.md", None)
        .await
        .unwrap();
    assert_eq!(whole.len(), 3);
    assert_eq!(whole[0].anchor, "event-transport");
    let section = index::read_document(&pool, "stack", "docs/EVENTS.md", Some("refund"))
        .await
        .unwrap();
    assert_eq!(section.len(), 1);
    assert_eq!(section[0].anchor, "refund-events");
    let by_anchor = index::read_document(
        &pool,
        "stack",
        "docs/EVENTS.md",
        Some("#choosing-a-transport"),
    )
    .await
    .unwrap();
    assert_eq!(by_anchor.len(), 1);
    let missing = index::read_document(&pool, "stack", "docs/NOPE.md", None)
        .await
        .unwrap();
    assert_eq!(missing.len(), 0);
}

#[tokio::test]
async fn sources_list_versions_and_sizes() {
    let Some(pool) = indexed().await else { return };
    let sources = index::sources(&pool).await.unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].repo, "stack");
    assert_eq!(sources[0].documents, 3);
    assert_eq!(sources[1].version, "v1.1.0");
    let documents = index::documents(&pool, "stack").await.unwrap();
    assert_eq!(
        documents
            .iter()
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>(),
        ["docs/EVENTS.md", "docs/NOISE.md", "docs/PROFILES.md"]
    );
}

#[tokio::test]
async fn a_snapshot_is_loaded_once_even_by_concurrent_processes() {
    let Some(pool) = common::migrated_pool().await else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("docs-rag-snapshot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("index.json");
    let written = docs_rag_rs::snapshot::write(&path, corpus()).unwrap();
    let (sources, fingerprint) = docs_rag_rs::snapshot::read(&path).unwrap();
    assert_eq!(written, fingerprint);
    assert_eq!(sources.len(), 2);

    let loads = futures_join(&pool, &path).await;
    assert_eq!(loads.iter().filter(|l| l.is_some()).count(), 1, "{loads:?}");
    assert_eq!(
        index::loaded_snapshot(&pool).await.unwrap().as_deref(),
        Some(fingerprint.as_str())
    );
    assert!(
        docs_rag_rs::snapshot::ensure(&pool, &path)
            .await
            .unwrap()
            .is_none()
    );

    // A manual ingest replaces it, and the snapshot loads again afterwards.
    index::replace(&pool, &corpus()[..1]).await.unwrap();
    assert_eq!(index::loaded_snapshot(&pool).await.unwrap(), None);
    let again = docs_rag_rs::snapshot::ensure(&pool, &path)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.sources, 2);

    std::fs::write(
        &path,
        br#"{"format": 99, "written_by": "x", "sources": []}"#,
    )
    .unwrap();
    let error = docs_rag_rs::snapshot::read(&path).unwrap_err();
    assert!(error.contains("format 99"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

async fn futures_join(pool: &PgPool, path: &std::path::Path) -> Vec<Option<index::IndexStats>> {
    let a = docs_rag_rs::snapshot::ensure(pool, path);
    let b = docs_rag_rs::snapshot::ensure(pool, path);
    let c = docs_rag_rs::snapshot::ensure(pool, path);
    let (a, b, c) = tokio::join!(a, b, c);
    vec![a.unwrap(), b.unwrap(), c.unwrap()]
}
