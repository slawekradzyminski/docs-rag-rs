-- The documentation index: sources (one per repository at a ref), documents (files) and chunks
-- (heading sections). Full-text search on a weighted tsvector; trigram indexes help identifiers
-- such as EVENTS_TRANSPORT or card-refund.requested that the English configuration splits badly.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE sources (
    id          serial PRIMARY KEY,
    repo        text NOT NULL UNIQUE,
    url         text NOT NULL,
    git_ref     text NOT NULL,
    commit      text NOT NULL,
    version     text NOT NULL,
    ingested_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE documents (
    id        serial PRIMARY KEY,
    source_id integer NOT NULL REFERENCES sources (id) ON DELETE CASCADE,
    path      text NOT NULL,
    title     text NOT NULL,
    kind      text NOT NULL,
    UNIQUE (source_id, path)
);

CREATE TABLE chunks (
    id           bigserial PRIMARY KEY,
    document_id  integer NOT NULL REFERENCES documents (id) ON DELETE CASCADE,
    ordinal      integer NOT NULL,
    part         integer NOT NULL DEFAULT 0,
    heading_path text[] NOT NULL,
    heading      text NOT NULL,
    anchor       text NOT NULL,
    content      text NOT NULL,
    -- The context line (`repo · path · heading path · version`) followed by the content.
    indexed_text text NOT NULL,
    token_count  integer NOT NULL,
    tsv tsvector GENERATED ALWAYS AS (
        setweight(to_tsvector('english', heading), 'A') ||
        setweight(to_tsvector('english', indexed_text), 'B')
    ) STORED,
    UNIQUE (document_id, ordinal)
);

CREATE INDEX chunks_tsv_idx ON chunks USING gin (tsv);
CREATE INDEX chunks_heading_trgm_idx ON chunks USING gin (heading gin_trgm_ops);
CREATE INDEX chunks_content_trgm_idx ON chunks USING gin (content gin_trgm_ops);

-- Document frequency of every lexeme (from ts_stat), rebuilt with the index: search weights a
-- question's terms by inverse document frequency, so rare terms count more than "service".
CREATE TABLE term_stats (
    word text PRIMARY KEY,
    ndoc integer NOT NULL
);
