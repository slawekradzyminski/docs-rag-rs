//! docs-rag: questions about the awesome-localstack documentation, answered with citations by a
//! harness (Claude Code) over a knowledge base of plain files. No database, no index: `build`
//! assembles the knowledge base, `ask` and the MCP server answer from it.

pub mod answer;
pub mod config;
pub mod corpus;
pub mod eval;
pub mod harness;
pub mod kb;
pub mod llm;
pub mod logging;
pub mod mcp;
pub mod search;
