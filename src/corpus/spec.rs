//! Chunking of Compose files (one chunk per service, comments kept) and `OpenAPI` JSON specs (one
//! chunk per path and one per component schema, rendered as readable text).

use std::fmt::Write as _;

use serde_json::Value;

use super::chunk::{Chunk, Parsed, slug};

/// A Compose file split by text, so the comments that explain a service stay with it: the
/// header (before `services:`), one chunk per service (its leading comments included) and one
/// for the other top-level keys (`volumes:`, `networks:`, `x-` anchors).
pub fn compose(source: &str, file_name: &str) -> Parsed {
    let lines: Vec<&str> = source.lines().collect();
    let top_key = |line: &str| {
        !line.starts_with([' ', '\t', '#', '-'])
            && line.trim_end().ends_with(':')
            && !line.trim().is_empty()
    };
    let service_key = |line: &str| {
        line.starts_with("  ")
            && !line.starts_with("   ")
            && !line[2..].starts_with('#')
            && line.trim_end().ends_with(':')
    };
    let mut header = String::new();
    let mut other = String::new();
    let mut services: Vec<(String, String)> = Vec::new();
    let mut in_services = false;
    let mut seen_services = false;
    let mut pending_comments = String::new();
    for line in &lines {
        if top_key(line) {
            in_services = line.trim_end() == "services:";
            seen_services |= in_services;
            if !in_services {
                other.push_str(&pending_comments);
                other.push_str(line);
                other.push('\n');
            }
            pending_comments.clear();
            continue;
        }
        if in_services {
            if service_key(line) {
                let name = line.trim().trim_end_matches(':').to_owned();
                let mut text = std::mem::take(&mut pending_comments);
                text.push_str(line);
                text.push('\n');
                services.push((name, text));
            } else if line.trim_start().starts_with('#')
                && line.starts_with("  ")
                && !line.starts_with("    ")
            {
                // A comment at service indentation introduces the next service.
                pending_comments.push_str(line);
                pending_comments.push('\n');
            } else if let Some((_, text)) = services.last_mut() {
                text.push_str(&pending_comments);
                pending_comments.clear();
                text.push_str(line);
                text.push('\n');
            }
        } else if seen_services {
            other.push_str(line);
            other.push('\n');
        } else {
            header.push_str(line);
            header.push('\n');
        }
    }
    let mut chunks = Vec::new();
    if !header.trim().is_empty() {
        chunks.push(Chunk {
            heading_path: vec!["header".into()],
            anchor: "header".into(),
            text: format!("# {file_name}\n{}", header.trim_end()),
            part: 0,
        });
    }
    for (name, text) in services {
        chunks.push(Chunk {
            heading_path: vec!["services".into(), name.clone()],
            anchor: slug(&name),
            text: format!("# {file_name}, service {name}\n{}", text.trim_end()),
            part: 0,
        });
    }
    if !other.trim().is_empty() {
        chunks.push(Chunk {
            heading_path: vec!["top-level".into()],
            anchor: "top-level".into(),
            text: format!("# {file_name}, top-level keys\n{}", other.trim_end()),
            part: 0,
        });
    }
    Parsed {
        title: file_name.to_owned(),
        chunks,
    }
}

const METHODS: [&str; 8] = [
    "get", "post", "put", "patch", "delete", "head", "options", "trace",
];

fn schema_name(reference: &str) -> &str {
    reference.rsplit('/').next().unwrap_or(reference)
}

/// A short type description: `OrderDto`, `array of OrderDto`, `string (uuid)`.
fn type_of(schema: &Value) -> String {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return schema_name(reference).to_owned();
    }
    for combinator in ["oneOf", "anyOf", "allOf"] {
        if let Some(options) = schema.get(combinator).and_then(Value::as_array) {
            let names: Vec<String> = options.iter().map(type_of).collect();
            return format!("{combinator}({})", names.join(", "));
        }
    }
    let kind = match schema.get("type") {
        Some(Value::String(kind)) => kind.clone(),
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => "object".to_owned(),
    };
    if kind.starts_with("array")
        && let Some(items) = schema.get("items")
    {
        return format!("array of {}", type_of(items));
    }
    match schema.get("format").and_then(Value::as_str) {
        Some(format) => format!("{kind} ({format})"),
        None => kind,
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('\n', " "))
}

fn media_schemas(content: Option<&Value>) -> Vec<String> {
    let Some(content) = content.and_then(Value::as_object) else {
        return Vec::new();
    };
    content
        .iter()
        .map(|(media, body)| match body.get("schema") {
            Some(schema) => format!("{media}: {}", type_of(schema)),
            None => media.clone(),
        })
        .collect()
}

/// An `OpenAPI` 3 JSON document: one chunk per path (every operation with its summary,
/// parameters, request body and responses) and one per component schema (its fields).
pub fn openapi(source: &str, file_name: &str) -> Result<Parsed, serde_json::Error> {
    let spec: Value = serde_json::from_str(source)?;
    let title = text(spec.pointer("/info/title")).unwrap_or_else(|| file_name.to_owned());
    let mut chunks = Vec::new();
    if let Some(info) = spec.get("info") {
        let mut out = format!("# {title} (OpenAPI)\n");
        if let Some(version) = text(info.get("version")) {
            let _ = writeln!(out, "API version: {version}");
        }
        if let Some(description) = text(info.get("description")) {
            let _ = writeln!(out, "{description}");
        }
        chunks.push(spec_chunk(vec!["info".into()], "info", &out));
    }
    if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            let mut out = format!("# {title}: {path}\n");
            for method in METHODS {
                if let Some(operation) = item.get(method) {
                    render_operation(&mut out, method, path, operation);
                }
            }
            chunks.push(spec_chunk(
                vec!["paths".into(), path.clone()],
                &slug(path),
                &out,
            ));
        }
    }
    if let Some(schemas) = spec
        .pointer("/components/schemas")
        .and_then(Value::as_object)
    {
        for (name, schema) in schemas {
            let mut out = format!("# {title}: schema {name}\n");
            render_schema(&mut out, schema);
            chunks.push(spec_chunk(
                vec!["schemas".into(), name.clone()],
                &slug(name),
                &out,
            ));
        }
    }
    Ok(Parsed { title, chunks })
}

fn spec_chunk(heading_path: Vec<String>, anchor: &str, text: &str) -> Chunk {
    Chunk {
        heading_path,
        anchor: anchor.to_owned(),
        text: text.trim_end().to_owned(),
        part: 0,
    }
}

fn render_operation(out: &mut String, method: &str, path: &str, operation: &Value) {
    let _ = write!(out, "\n{} {path}", method.to_uppercase());
    if let Some(summary) = text(operation.get("summary")) {
        let _ = write!(out, " - {summary}");
    }
    out.push('\n');
    if let Some(description) = text(operation.get("description")) {
        let _ = writeln!(out, "{description}");
    }
    if let Some(tags) = operation.get("tags").and_then(Value::as_array) {
        let tags: Vec<&str> = tags.iter().filter_map(Value::as_str).collect();
        let _ = writeln!(out, "Tags: {}", tags.join(", "));
    }
    if let Some(id) = text(operation.get("operationId")) {
        let _ = writeln!(out, "Operation id: {id}");
    }
    for parameter in operation
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = text(parameter.get("name")).unwrap_or_default();
        let location = text(parameter.get("in")).unwrap_or_default();
        let required = parameter
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let kind = parameter.get("schema").map_or_else(String::new, type_of);
        let _ = write!(
            out,
            "Parameter {name} ({location}, {kind}{})",
            if required { ", required" } else { "" }
        );
        if let Some(description) = text(parameter.get("description")) {
            let _ = write!(out, ": {description}");
        }
        out.push('\n');
    }
    if let Some(body) = operation.get("requestBody") {
        let schemas = media_schemas(body.get("content"));
        let _ = writeln!(out, "Request body: {}", schemas.join("; "));
    }
    if let Some(responses) = operation.get("responses").and_then(Value::as_object) {
        for (status, response) in responses {
            let description = text(response.get("description")).unwrap_or_default();
            let schemas = media_schemas(response.get("content"));
            let _ = write!(out, "Response {status}: {description}");
            if !schemas.is_empty() {
                let _ = write!(out, " ({})", schemas.join("; "));
            }
            out.push('\n');
        }
    }
}

fn render_schema(out: &mut String, schema: &Value) {
    if let Some(description) = text(schema.get("description")) {
        let _ = writeln!(out, "{description}");
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        let values: Vec<String> = values.iter().map(ToString::to_string).collect();
        let _ = writeln!(out, "Values: {}", values.join(", "));
    }
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |r| r.iter().filter_map(Value::as_str).collect());
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return;
    };
    for (field, property) in properties {
        let _ = write!(
            out,
            "Field {field}: {}{}",
            type_of(property),
            if required.contains(&field.as_str()) {
                ", required"
            } else {
                ""
            }
        );
        if let Some(values) = property.get("enum").and_then(Value::as_array) {
            let values: Vec<String> = values.iter().map(ToString::to_string).collect();
            let _ = write!(out, ", one of {}", values.join(", "));
        }
        if let Some(description) = text(property.get("description")) {
            let _ = write!(out, " - {description}");
        }
        if let Some(example) = property.get("example") {
            let _ = write!(out, " (example {example})");
        }
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPOSE: &str = "\
# Lightweight profile: the shop without monitoring.
name: awesome

services:
  # The Rust backend.
  backend:
    image: slawekradzyminski/backend-rs:1.0.0
    environment:
      # How events leave the backend.
      EVENTS_TRANSPORT: feed
    depends_on:
      - postgres

  postgres:
    image: postgres:16
    # A comment inside the service.
    ports:
      - \"5432:5432\"

volumes:
  pgdata:
";

    #[test]
    fn compose_files_chunk_per_service_with_their_comments() {
        let parsed = compose(COMPOSE, "lightweight-docker-compose.yml");
        let paths: Vec<String> = parsed
            .chunks
            .iter()
            .map(|c| c.heading_path.join("/"))
            .collect();
        assert_eq!(
            paths,
            [
                "header",
                "services/backend",
                "services/postgres",
                "top-level"
            ]
        );
        let backend = &parsed.chunks[1];
        assert!(backend.text.contains("# The Rust backend."));
        assert!(backend.text.contains("EVENTS_TRANSPORT: feed"));
        assert!(!backend.text.contains("postgres:16"));
        assert_eq!(backend.anchor, "backend");
        assert!(
            parsed.chunks[2]
                .text
                .contains("A comment inside the service.")
        );
        assert!(parsed.chunks[3].text.contains("pgdata"));
        assert!(parsed.chunks[0].text.contains("name: awesome"));
    }

    const SPEC: &str = r##"{
      "openapi": "3.0.1",
      "info": {"title": "Payment API", "version": "1.1.0", "description": "Simulated card payments."},
      "paths": {
        "/api/v1/payments/{id}": {
          "get": {
            "summary": "Get a payment",
            "tags": ["payments"],
            "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string", "format": "uuid"}}],
            "responses": {
              "200": {"description": "The payment", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Payment"}}}},
              "404": {"description": "Unknown payment"}
            }
          },
          "delete": {"summary": "Cancel", "responses": {"204": {"description": "Cancelled"}}}
        }
      },
      "components": {"schemas": {"Payment": {
        "type": "object", "required": ["status"],
        "properties": {
          "status": {"type": "string", "enum": ["PENDING", "SUCCEEDED"], "description": "Current state"},
          "items": {"type": "array", "items": {"$ref": "#/components/schemas/Line"}}
        }
      }}}
    }"##;

    #[test]
    fn openapi_specs_chunk_per_path_and_schema() {
        let parsed = openapi(SPEC, "api-docs.json").unwrap();
        assert_eq!(parsed.title, "Payment API");
        let paths: Vec<String> = parsed
            .chunks
            .iter()
            .map(|c| c.heading_path.join("/"))
            .collect();
        assert_eq!(
            paths,
            ["info", "paths//api/v1/payments/{id}", "schemas/Payment"]
        );
        let path = &parsed.chunks[1].text;
        assert!(
            path.contains("GET /api/v1/payments/{id} - Get a payment"),
            "{path}"
        );
        assert!(
            path.contains("Parameter id (path, string (uuid), required)"),
            "{path}"
        );
        assert!(
            path.contains("Response 200: The payment (application/json: Payment)"),
            "{path}"
        );
        assert!(
            path.contains("DELETE /api/v1/payments/{id} - Cancel"),
            "{path}"
        );
        let schema = &parsed.chunks[2].text;
        assert!(
            schema.contains(
                "Field status: string, required, one of \"PENDING\", \"SUCCEEDED\" - Current state"
            ),
            "{schema}"
        );
        assert!(schema.contains("Field items: array of Line"), "{schema}");
        assert_eq!(parsed.chunks[1].anchor, "apiv1paymentsid");
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(openapi("{", "x.json").is_err());
    }
}
