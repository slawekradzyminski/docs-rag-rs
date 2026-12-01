//! docs-rag: retrieval-augmented question answering over the awesome-localstack documentation.
//! One core (index, retrieval, the answering agent) behind three thin interfaces: the CLI, an
//! MCP server over stdio and an HTTP API on a local port.

pub mod agent;
pub mod api;
pub mod config;
pub mod corpus;
pub mod db;
pub mod eval;
pub mod harness;
pub mod health;
pub mod index;
pub mod llm;
pub mod logging;
pub mod mcp;
pub mod snapshot;
