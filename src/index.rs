//! The index in PostgreSQL: replacing it with a freshly read corpus, and the three read paths
//! the interfaces share: ranked search, reading a document, listing sources.
//!
//! Search fuses two ranked lists by reciprocal rank fusion: full-text search (the question's
//! lexemes OR-ed, ranked by `ts_rank_cd`, headings weighted above text) and an identifier list
//! (config keys, event names and paths from the question matched literally through the trigram
//! index, plus heading similarity).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use sqlx::{PgPool, Row};

use crate::corpus::Source;

/// The constant of reciprocal rank fusion; 60 is the value from the original paper.
const RRF_K: f64 = 60.0;
/// How deep each ranked list goes before fusion.
const CANDIDATES: i64 = 60;
/// How many chunks of one document a result list holds before other documents get a turn.
pub const PER_DOCUMENT: usize = 2;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hit {
    pub chunk_id: i64,
    pub repo: String,
    pub path: String,
    pub title: String,
    pub heading_path: Vec<String>,
    pub anchor: String,
    pub version: String,
    /// `repo/path#anchor@version`, the form answers cite.
    pub citation: String,
    pub content: String,
    pub token_count: i32,
    /// Reciprocal-rank-fusion score; higher is better.
    pub score: f64,
    /// Rank in the full-text list (1-based), if the chunk was in it.
    pub text_rank: Option<usize>,
    /// Rank in the identifier list (1-based), if the chunk was in it.
    pub identifier_rank: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceInfo {
    pub repo: String,
    pub url: String,
    pub git_ref: String,
    pub commit: String,
    pub version: String,
    pub documents: i64,
    pub chunks: i64,
    pub ingested_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexStats {
    pub sources: usize,
    pub documents: usize,
    pub chunks: usize,
}

pub fn citation(repo: &str, path: &str, anchor: &str, version: &str) -> String {
    if anchor.is_empty() {
        format!("{repo}/{path}@{version}")
    } else {
        format!("{repo}/{path}#{anchor}@{version}")
    }
}

/// The context line prepended to every chunk's indexed text.
pub fn context_line(repo: &str, path: &str, heading_path: &[String], version: &str) -> String {
    let headings = if heading_path.is_empty() {
        String::new()
    } else {
        format!(" · {}", heading_path.join(" > "))
    };
    format!("{repo} · {path}{headings} · {version}")
}

/// Serializes every writer of the index (`ingest`, snapshot loads by several processes).
const WRITE_LOCK: i64 = 0x0064_6f63_7372_6167;

/// Replaces the whole index with `sources`, in one transaction: readers see the old index or
/// the new one, never a mix.
pub async fn replace(pool: &PgPool, sources: &[Source]) -> Result<IndexStats, sqlx::Error> {
    Ok(write(pool, sources, None)
        .await?
        .expect("an unconditional write always writes"))
}

/// The fingerprint of the snapshot the index was loaded from, if it was.
pub async fn loaded_snapshot(pool: &PgPool) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM index_meta WHERE key = 'snapshot'")
        .fetch_optional(pool)
        .await
}

/// Replaces the index with a snapshot's sources unless it already holds that snapshot
/// (`None` then). Concurrent callers wait for each other and load it once.
pub async fn load_snapshot(
    pool: &PgPool,
    sources: &[Source],
    fingerprint: &str,
) -> Result<Option<IndexStats>, sqlx::Error> {
    write(pool, sources, Some(fingerprint)).await
}

/// Inserts one source with its documents and chunks.
async fn insert_source(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    source: &Source,
    stats: &mut IndexStats,
) -> Result<(), sqlx::Error> {
    let source_id: i32 = sqlx::query_scalar(
        "INSERT INTO sources (repo, url, git_ref, commit, version) VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(&source.spec.name)
    .bind(&source.spec.url)
    .bind(&source.spec.git_ref)
    .bind(&source.commit)
    .bind(&source.version)
    .fetch_one(&mut **tx)
    .await?;
    stats.sources += 1;
    for document in &source.documents {
        let document_id: i32 = sqlx::query_scalar(
            "INSERT INTO documents (source_id, path, title, kind) VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(source_id)
        .bind(&document.path)
        .bind(&document.parsed.title)
        .bind(document.kind.as_str())
        .fetch_one(&mut **tx)
        .await?;
        stats.documents += 1;
        for (ordinal, chunk) in document.parsed.chunks.iter().enumerate() {
            let context = context_line(
                &source.spec.name,
                &document.path,
                &chunk.heading_path,
                &source.version,
            );
            let heading = if chunk.heading_path.is_empty() {
                document.parsed.title.clone()
            } else {
                chunk.heading_path.join(" > ")
            };
            sqlx::query(
                "INSERT INTO chunks (document_id, ordinal, part, heading_path, heading, anchor, content, indexed_text, token_count)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(document_id)
            .bind(i32::try_from(ordinal).unwrap_or(i32::MAX))
            .bind(i32::try_from(chunk.part).unwrap_or(i32::MAX))
            .bind(&chunk.heading_path)
            .bind(heading)
            .bind(&chunk.anchor)
            .bind(&chunk.text)
            .bind(format!("{context}\n{}", chunk.text))
            .bind(i32::try_from(chunk.tokens()).unwrap_or(i32::MAX))
            .execute(&mut **tx)
            .await?;
            stats.chunks += 1;
        }
    }
    Ok(())
}

async fn write(
    pool: &PgPool,
    sources: &[Source],
    fingerprint: Option<&str>,
) -> Result<Option<IndexStats>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(WRITE_LOCK)
        .execute(&mut *tx)
        .await?;
    if let Some(fingerprint) = fingerprint {
        let current: Option<String> =
            sqlx::query_scalar("SELECT value FROM index_meta WHERE key = 'snapshot'")
                .fetch_optional(&mut *tx)
                .await?;
        if current.as_deref() == Some(fingerprint) {
            tx.commit().await?;
            return Ok(None);
        }
    }
    sqlx::query("DELETE FROM sources").execute(&mut *tx).await?;
    let mut stats = IndexStats {
        sources: 0,
        documents: 0,
        chunks: 0,
    };
    for source in sources {
        insert_source(&mut tx, source, &mut stats).await?;
    }
    sqlx::query("DELETE FROM term_stats")
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO term_stats (word, ndoc) SELECT word, ndoc FROM ts_stat('SELECT tsv FROM chunks')")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO index_meta (key, value) VALUES ('built_at', now()::text)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .execute(&mut *tx)
    .await?;
    match fingerprint {
        Some(fingerprint) => {
            sqlx::query(
                "INSERT INTO index_meta (key, value) VALUES ('snapshot', $1)
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(fingerprint)
            .execute(&mut *tx)
            .await?;
        }
        None => {
            // A manual ingest replaces whatever snapshot was loaded.
            sqlx::query("DELETE FROM index_meta WHERE key = 'snapshot'")
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Some(stats))
}

static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        [A-Za-z0-9]+(?:[._/:-][A-Za-z0-9{}]+)+   # card-refund.requested, /api/v1/orders, a:b
        | [A-Z][A-Z0-9]*_[A-Z0-9_]+             # EVENTS_TRANSPORT
        | [a-z]+[A-Z][A-Za-z0-9]*                # camelCase
        | [A-Z][a-z0-9]+[A-Z][A-Za-z0-9]*        # PascalCase
        | [0-9]{4,5}                             # ports
        ",
    )
    .expect("valid identifier pattern")
});

/// Identifier-like tokens of a question: what full-text search tends to split or drop.
pub fn identifiers(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in IDENTIFIER.find_iter(query) {
        let token = found
            .as_str()
            .trim_matches(|c: char| c == '.' || c == '-' || c == ':' || c == '/');
        if token.len() >= 3 && !out.iter().any(|t| t.eq_ignore_ascii_case(token)) {
            out.push(token.to_owned());
        }
    }
    out
}

fn like_pattern(token: &str) -> String {
    let escaped = token
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

macro_rules! hit_columns {
    () => {
        "c.id, s.repo, d.path, d.title, c.heading_path, c.anchor, s.version, c.content, c.token_count"
    };
}

fn hit(row: &sqlx::postgres::PgRow) -> Result<Hit, sqlx::Error> {
    let repo: String = row.try_get("repo")?;
    let path: String = row.try_get("path")?;
    let anchor: String = row.try_get("anchor")?;
    let version: String = row.try_get("version")?;
    Ok(Hit {
        chunk_id: row.try_get("id")?,
        citation: citation(&repo, &path, &anchor, &version),
        repo,
        path,
        title: row.try_get("title")?,
        heading_path: row.try_get("heading_path")?,
        anchor,
        version,
        content: row.try_get("content")?,
        token_count: row.try_get("token_count")?,
        score: 0.0,
        text_rank: None,
        identifier_rank: None,
    })
}

/// The `limit` best chunks for `query`, optionally only from one repository.
pub async fn search(
    pool: &PgPool,
    query: &str,
    repo: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, sqlx::Error> {
    // Each distinct lexeme of the question weighs its inverse document frequency (BM25's idf);
    // a chunk scores the sum over the lexemes it contains, half again for a heading match.
    let text_sql = concat!(
        "WITH n AS (SELECT greatest(count(*), 1)::float8 AS total FROM chunks),
         w AS (
             SELECT quote_literal(t.word) AS lexeme,
                    ln(1 + (n.total - s.ndoc + 0.5) / (s.ndoc + 0.5)) AS idf
             FROM (SELECT DISTINCT unnest(tsvector_to_array(to_tsvector('english', $1))) AS word) t
             JOIN term_stats s ON s.word = t.word, n
         ),
         q AS (SELECT string_agg(lexeme, ' | ')::tsquery AS q FROM w)
         SELECT ",
        hit_columns!(),
        ",
                (SELECT sum(w.idf * CASE WHEN c.tsv @@ (w.lexeme || ':A')::tsquery THEN 1.5 ELSE 1.0 END)
                 FROM w WHERE c.tsv @@ w.lexeme::tsquery) AS weight
         FROM q, chunks c JOIN documents d ON d.id = c.document_id JOIN sources s ON s.id = d.source_id
         WHERE q.q IS NOT NULL AND c.tsv @@ q.q AND ($2::text IS NULL OR s.repo = $2)
         ORDER BY weight DESC, ts_rank_cd(c.tsv, q.q, 1) DESC, c.id
         LIMIT $3"
    );
    let text_rows = sqlx::query(text_sql)
        .bind(query)
        .bind(repo)
        .bind(CANDIDATES)
        .fetch_all(pool)
        .await?;

    let tokens = identifiers(query);
    let identifier_rows = if tokens.is_empty() {
        Vec::new()
    } else {
        let patterns: Vec<String> = tokens.iter().map(|t| like_pattern(t)).collect();
        let identifier_sql = concat!(
        "SELECT ",
        hit_columns!(),
        ",
                    (SELECT count(*) FROM unnest($1::text[]) p WHERE c.content ILIKE p OR c.heading ILIKE p) AS matched,
                    (SELECT count(*) FROM unnest($1::text[]) p WHERE c.heading ILIKE p) AS in_heading
             FROM chunks c JOIN documents d ON d.id = c.document_id JOIN sources s ON s.id = d.source_id
             WHERE (c.content ILIKE ANY($1::text[]) OR c.heading ILIKE ANY($1::text[])) AND ($2::text IS NULL OR s.repo = $2)
             ORDER BY matched DESC, in_heading DESC, c.token_count ASC, c.id
             LIMIT $3"
    );
        sqlx::query(identifier_sql)
            .bind(&patterns)
            .bind(repo)
            .bind(CANDIDATES)
            .fetch_all(pool)
            .await?
    };

    let mut fused: HashMap<i64, Hit> = HashMap::new();
    for (rank, row) in text_rows.iter().enumerate() {
        let mut found = hit(row)?;
        found.text_rank = Some(rank + 1);
        found.score = rrf(rank);
        fused.insert(found.chunk_id, found);
    }
    for (rank, row) in identifier_rows.iter().enumerate() {
        let found = hit(row)?;
        let entry = fused.entry(found.chunk_id).or_insert(found);
        entry.identifier_rank = Some(rank + 1);
        entry.score += rrf(rank);
    }
    let mut hits: Vec<Hit> = fused.into_values().collect();
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.chunk_id.cmp(&b.chunk_id))
    });
    Ok(diversify(hits, limit))
}

/// At most [`PER_DOCUMENT`] chunks of one document in the results, so a question that spans
/// several documents is not crowded out by one long document. Chunks over the cap fill the
/// remaining places only when nothing else is left.
fn diversify(hits: Vec<Hit>, limit: usize) -> Vec<Hit> {
    let mut per_document: HashMap<(String, String), usize> = HashMap::new();
    let mut chosen = Vec::with_capacity(limit);
    let mut overflow = Vec::new();
    for hit in hits {
        let count = per_document
            .entry((hit.repo.clone(), hit.path.clone()))
            .or_insert(0);
        *count += 1;
        if *count <= PER_DOCUMENT {
            chosen.push(hit);
        } else {
            overflow.push(hit);
        }
    }
    chosen.truncate(limit);
    let missing = limit - chosen.len();
    chosen.extend(overflow.into_iter().take(missing));
    chosen
}

#[expect(
    clippy::cast_precision_loss,
    reason = "ranks are small; f64 is exact for them"
)]
fn rrf(rank: usize) -> f64 {
    1.0 / (RRF_K + (rank + 1) as f64)
}

/// The chunks of one document in order; with `heading`, only the sections whose heading path
/// or anchor contains it (case-insensitive).
pub async fn read_document(
    pool: &PgPool,
    repo: &str,
    path: &str,
    heading: Option<&str>,
) -> Result<Vec<Hit>, sqlx::Error> {
    let sql = concat!(
        "SELECT ",
        hit_columns!(),
        "
         FROM chunks c JOIN documents d ON d.id = c.document_id JOIN sources s ON s.id = d.source_id
         WHERE s.repo = $1 AND d.path = $2
           AND ($3::text IS NULL OR c.heading ILIKE '%' || $3 || '%' OR c.anchor = lower($3))
         ORDER BY c.ordinal"
    );
    let rows = sqlx::query(sql)
        .bind(repo)
        .bind(path)
        .bind(heading.map(|h| h.trim().trim_start_matches('#')))
        .fetch_all(pool)
        .await?;
    rows.iter().map(hit).collect()
}

/// Every indexed repository with its version and size.
pub async fn sources(pool: &PgPool) -> Result<Vec<SourceInfo>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT s.repo, s.url, s.git_ref, s.commit, s.version, s.ingested_at::text AS ingested_at,
                (SELECT count(*) FROM documents d WHERE d.source_id = s.id) AS documents,
                (SELECT count(*) FROM chunks c JOIN documents d ON d.id = c.document_id WHERE d.source_id = s.id) AS chunks
         FROM sources s ORDER BY s.id",
    )
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(SourceInfo {
                repo: row.try_get("repo")?,
                url: row.try_get("url")?,
                git_ref: row.try_get("git_ref")?,
                commit: row.try_get("commit")?,
                version: row.try_get("version")?,
                documents: row.try_get("documents")?,
                chunks: row.try_get("chunks")?,
                ingested_at: row.try_get("ingested_at")?,
            })
        })
        .collect()
}

/// Every chunk of the index in document order (the full-context strategy).
pub async fn all_chunks(pool: &PgPool) -> Result<Vec<Hit>, sqlx::Error> {
    let sql = concat!(
        "SELECT ",
        hit_columns!(),
        " FROM chunks c JOIN documents d ON d.id = c.document_id JOIN sources s ON s.id = d.source_id
         ORDER BY s.id, d.path, c.ordinal"
    );
    let rows = sqlx::query(sql).fetch_all(pool).await?;
    rows.iter().map(hit).collect()
}

/// The documents of one repository (paths and titles), for `list_sources` with a repository.
pub async fn documents(pool: &PgPool, repo: &str) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT d.path, d.title FROM documents d JOIN sources s ON s.id = d.source_id
         WHERE s.repo = $1 ORDER BY d.path",
    )
    .bind(repo)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_found_in_questions() {
        assert_eq!(
            identifiers("What does EVENTS_TRANSPORT do when card-refund.requested arrives?"),
            ["EVENTS_TRANSPORT", "card-refund.requested"]
        );
        assert_eq!(
            identifiers("Which port does GET /api/v1/orders use, 4004?"),
            ["api/v1/orders", "4004"]
        );
        assert_eq!(identifiers("how do refunds work"), Vec::<String>::new());
        assert_eq!(identifiers("the orderId field of JWT"), ["orderId"]);
    }

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("EVENTS_TRANSPORT"), "%EVENTS\\_TRANSPORT%");
        assert_eq!(like_pattern("50%"), "%50\\%%");
    }

    #[test]
    fn citations_and_context_lines() {
        assert_eq!(
            citation("payment-service-rs", "README.md", "refunds", "v1.1.0"),
            "payment-service-rs/README.md#refunds@v1.1.0"
        );
        assert_eq!(citation("r", "a.md", "", "abc1234"), "r/a.md@abc1234");
        assert_eq!(
            context_line("r", "docs/a.md", &["A".into(), "B".into()], "v1"),
            "r · docs/a.md · A > B · v1"
        );
        assert_eq!(context_line("r", "a.md", &[], "v1"), "r · a.md · v1");
    }

    #[test]
    fn rrf_decreases_with_rank() {
        assert!(rrf(0) > rrf(1));
        assert!((rrf(0) - 1.0 / 61.0).abs() < 1e-12);
    }
}
