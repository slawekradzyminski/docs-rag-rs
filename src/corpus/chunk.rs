//! Markdown chunking. A chunk is one heading section (the text under a heading up to the next
//! heading of any level) and keeps its heading path (`["Payments", "Refunds"]`). Sections longer
//! than [`MAX_TOKENS`] split between top-level blocks (paragraphs, lists, code blocks, tables),
//! never inside one, into pieces of about [`TARGET_TOKENS`]. Front matter is stripped; its
//! `title` becomes the document title. Headings inside code fences are code, not headings.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// A section above this size is split.
pub const MAX_TOKENS: usize = 800;
/// The size a split aims for.
pub const TARGET_TOKENS: usize = 500;
/// Sections smaller than this, with nothing but their heading, are dropped.
const MIN_BODY_CHARS: usize = 1;

/// One piece of a document, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chunk {
    /// Headings from the document's top to this section; empty for text before the first heading.
    pub heading_path: Vec<String>,
    /// GitHub-style anchor of the innermost heading (`card-refunds`); empty without a heading.
    pub anchor: String,
    /// The Markdown source of the section (its heading line included), or a rendering for specs.
    pub text: String,
    /// 1-based part number when a long section was split, 0 otherwise.
    pub part: u32,
}

impl Chunk {
    pub fn tokens(&self) -> usize {
        estimate_tokens(&self.text)
    }
}

/// A parsed document: its title and chunks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Parsed {
    pub title: String,
    pub chunks: Vec<Chunk>,
}

/// Roughly four characters per token for English prose and code; good enough for sizing.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// GitHub's heading anchor: lowercase, punctuation dropped, spaces to hyphens.
pub fn slug(heading: &str) -> String {
    let mut out = String::with_capacity(heading.len());
    for c in heading.trim().chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            out.extend(c.to_lowercase());
        } else if c == ' ' {
            out.push('-');
        }
    }
    out
}

/// Splits `---` front matter off the top; returns its `title` (if any) and the rest.
fn front_matter(source: &str) -> (Option<String>, &str) {
    let Some(rest) = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
    else {
        return (None, source);
    };
    let Some(end) = rest.find("\n---") else {
        return (None, source);
    };
    let block = &rest[..end];
    let after = &rest[end + 4..];
    let after = after.strip_prefix('\r').unwrap_or(after);
    let after = after.strip_prefix('\n').unwrap_or(after);
    let title = block.lines().find_map(|line| {
        line.strip_prefix("title:")
            .map(|t| t.trim().trim_matches(['"', '\'']).to_owned())
            .filter(|t| !t.is_empty())
    });
    (title, after)
}

struct Heading {
    level: usize,
    text: String,
    start: usize,
    end: usize,
}

fn level(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Headings and the start offsets of top-level blocks, from one parse.
fn scan(body: &str) -> (Vec<Heading>, Vec<usize>) {
    let mut headings = Vec::new();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<Heading> = None;
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    blocks.push(range.start);
                }
                depth += 1;
                if let Tag::Heading { level: l, .. } = tag {
                    current = Some(Heading {
                        level: level(l),
                        text: String::new(),
                        start: range.start,
                        end: range.end,
                    });
                }
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                if let (TagEnd::Heading(_), Some(heading)) = (tag, current.take()) {
                    headings.push(Heading {
                        text: heading.text.trim().to_owned(),
                        ..heading
                    });
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(heading) = current.as_mut() {
                    heading.text.push_str(&text);
                }
            }
            Event::Rule | Event::Html(_) if depth == 0 => blocks.push(range.start),
            _ => {}
        }
    }
    (headings, blocks)
}

/// Parses a Markdown document into heading-section chunks. `fallback_title` (usually the file
/// name) is used when there is neither a front-matter title nor a level-1 heading.
pub fn markdown(source: &str, fallback_title: &str) -> Parsed {
    let (front_title, body) = front_matter(source);
    let (headings, blocks) = scan(body);
    let title = front_title
        .or_else(|| {
            headings
                .iter()
                .find(|h| h.level == 1)
                .map(|h| h.text.clone())
        })
        .unwrap_or_else(|| fallback_title.to_owned());

    let mut chunks = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    // The preamble before the first heading.
    let first = headings.first().map_or(body.len(), |h| h.start);
    push_section(&mut chunks, &[], body, 0, first, &blocks);
    for (i, heading) in headings.iter().enumerate() {
        while stack.last().is_some_and(|(l, _)| *l >= heading.level) {
            stack.pop();
        }
        stack.push((heading.level, heading.text.clone()));
        let end = headings.get(i + 1).map_or(body.len(), |h| h.start);
        let path: Vec<String> = stack.iter().map(|(_, t)| t.clone()).collect();
        // A section with nothing below its heading carries no information of its own.
        if body[heading.end..end].trim().len() < MIN_BODY_CHARS {
            continue;
        }
        push_section(&mut chunks, &path, body, heading.start, end, &blocks);
    }
    Parsed { title, chunks }
}

fn push_section(
    chunks: &mut Vec<Chunk>,
    path: &[String],
    body: &str,
    start: usize,
    end: usize,
    blocks: &[usize],
) {
    let text = body[start..end].trim();
    if text.is_empty() {
        return;
    }
    let anchor = path.last().map_or_else(String::new, |h| slug(h));
    if estimate_tokens(text) <= MAX_TOKENS {
        chunks.push(Chunk {
            heading_path: path.to_vec(),
            anchor,
            text: text.to_owned(),
            part: 0,
        });
        return;
    }
    let cuts: Vec<usize> = blocks
        .iter()
        .copied()
        .filter(|&b| b > start && b < end)
        .collect();
    let mut pieces = Vec::new();
    let mut piece_start = start;
    for &cut in &cuts {
        if estimate_tokens(&body[piece_start..cut]) >= TARGET_TOKENS {
            pieces.push(&body[piece_start..cut]);
            piece_start = cut;
        }
    }
    pieces.push(&body[piece_start..end]);
    // A short tail joins the piece before it.
    if pieces.len() > 1 && estimate_tokens(pieces[pieces.len() - 1]) < TARGET_TOKENS / 4 {
        let tail = pieces.pop().unwrap();
        let last = pieces.pop().unwrap();
        let from = last.as_ptr() as usize - body.as_ptr() as usize;
        let to = tail.as_ptr() as usize - body.as_ptr() as usize + tail.len();
        pieces.push(&body[from..to]);
    }
    let heading_line = path.last().map(|h| format!("{h} (continued)"));
    for (i, piece) in pieces.iter().enumerate() {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let text = match (&heading_line, i) {
            (Some(line), 1..) => format!("{line}\n\n{piece}"),
            _ => piece.to_owned(),
        };
        chunks.push(Chunk {
            heading_path: path.to_vec(),
            anchor: anchor.clone(),
            text,
            part: u32::try_from(i + 1).unwrap_or(u32::MAX),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    fn paths(parsed: &Parsed) -> Vec<String> {
        parsed
            .chunks
            .iter()
            .map(|c| c.heading_path.join(" > "))
            .collect()
    }

    #[test]
    fn sections_keep_their_heading_path() {
        let doc = "# Payments\n\nIntro.\n\n## Refunds\n\nRefund text.\n\n### Partial\n\nPartial text.\n\n## Settlement\n\nSettles.\n";
        let parsed = markdown(doc, "x.md");
        assert_eq!(parsed.title, "Payments");
        assert_eq!(
            paths(&parsed),
            [
                "Payments",
                "Payments > Refunds",
                "Payments > Refunds > Partial",
                "Payments > Settlement"
            ]
        );
        assert_eq!(parsed.chunks[2].anchor, "partial");
        assert!(parsed.chunks[1].text.starts_with("## Refunds"));
        assert!(!parsed.chunks[1].text.contains("Partial text"));
    }

    #[test]
    fn text_before_the_first_heading_is_its_own_chunk() {
        let parsed = markdown("Lead paragraph.\n\n# Title\n\nBody.\n", "x.md");
        assert_eq!(paths(&parsed), ["", "Title"]);
        assert_eq!(parsed.chunks[0].text, "Lead paragraph.");
        assert_eq!(parsed.chunks[0].anchor, "");
    }

    #[test]
    fn headings_inside_code_fences_are_code() {
        let doc = "# Setup\n\n```bash\n# not a heading\necho hi\n```\n\n## Next\n\nText.\n";
        let parsed = markdown(doc, "x.md");
        assert_eq!(paths(&parsed), ["Setup", "Setup > Next"]);
        assert!(parsed.chunks[0].text.contains("# not a heading"));
    }

    #[test]
    fn tilde_fences_and_indented_hashes_are_not_headings() {
        let doc = "# A\n\n~~~\n## fenced\n~~~\n\n    # indented code\n\n## B\n\nb\n";
        let parsed = markdown(doc, "x.md");
        assert_eq!(paths(&parsed), ["A", "A > B"]);
    }

    #[test]
    fn front_matter_gives_the_title_and_is_not_indexed() {
        let doc = "---\ntitle: Home\ntags: [a]\n---\n\n# Awesome LocalStack Wiki\n\nWelcome.\n";
        let parsed = markdown(doc, "index.md");
        assert_eq!(parsed.title, "Home");
        assert!(parsed.chunks.iter().all(|c| !c.text.contains("tags:")));
        assert_eq!(paths(&parsed), ["Awesome LocalStack Wiki"]);
    }

    #[test]
    fn the_file_name_is_the_title_without_a_heading() {
        assert_eq!(markdown("Just text.", "NOTES.md").title, "NOTES.md");
    }

    #[test]
    fn heading_only_sections_are_dropped() {
        let parsed = markdown("# Top\n## Empty\n## Full\n\nText.\n", "x.md");
        assert_eq!(paths(&parsed), ["Top > Full"]);
    }

    #[test]
    fn long_sections_split_between_blocks() {
        let paragraph = "word ".repeat(200); // about 250 tokens
        let mut doc = String::from("# Long\n\n");
        for i in 0..8 {
            let _ = write!(doc, "{i} {paragraph}\n\n");
            if i == 3 {
                doc.push_str("```\nfn code() {}\n\n\nfn more() {}\n```\n\n");
            }
        }
        let parsed = markdown(&doc, "x.md");
        assert!(parsed.chunks.len() >= 3, "{}", parsed.chunks.len());
        for (i, chunk) in parsed.chunks.iter().enumerate() {
            assert_eq!(chunk.part, u32::try_from(i + 1).unwrap());
            assert_eq!(chunk.heading_path, ["Long"]);
            assert!(chunk.tokens() <= MAX_TOKENS + 20, "{}", chunk.tokens());
            // A code block is never cut in half.
            assert_eq!(chunk.text.matches("```").count() % 2, 0, "{}", chunk.text);
        }
        assert!(parsed.chunks[1].text.starts_with("Long (continued)"));
        let all: String = parsed.chunks.iter().map(|c| c.text.as_str()).collect();
        for i in 0..8 {
            assert!(all.contains(&format!("{i} word")));
        }
    }

    #[test]
    fn a_single_huge_block_stays_whole() {
        let doc = format!("# Big\n\n```\n{}\n```\n", "x\n".repeat(4000));
        let parsed = markdown(&doc, "x.md");
        assert_eq!(parsed.chunks.len(), 1);
    }

    #[test]
    fn slugs_follow_github() {
        assert_eq!(slug("Card refunds (partial)"), "card-refunds-partial");
        assert_eq!(slug("`EVENTS_TRANSPORT` values"), "events_transport-values");
        assert_eq!(slug("Step 1: Run it!"), "step-1-run-it");
    }

    #[test]
    fn inline_code_in_headings_is_kept_as_text() {
        let parsed = markdown("## The `EVENTS_TRANSPORT` switch\n\nText.\n", "x.md");
        assert_eq!(
            parsed.chunks[0].heading_path,
            ["The EVENTS_TRANSPORT switch"]
        );
    }
}
