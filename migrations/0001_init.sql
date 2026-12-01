-- Phase 0: an empty schema marker; the index tables arrive in phase 1.
CREATE TABLE IF NOT EXISTS index_meta (
    key   text PRIMARY KEY,
    value text NOT NULL
);
