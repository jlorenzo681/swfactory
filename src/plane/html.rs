//! A work item's description, from HTML to the markdown a task body is.
//! Spec: src/plane/SPEC.md — Plane has no markdown field, so the description is
//! projected rather than translated: headings, paragraphs and list items, every
//! other tag dropped, and the three section headings renamed to the exact
//! spelling the queue looks for.

use crate::queue::{DONE_WHEN, GOAL, VERIFY};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(u8, String),
    Paragraph(String),
    Item(String),
}

/// The description as markdown. The result is the task body verbatim: nothing is
/// dropped, so a ticket's context reaches the agent even when the queue only
/// reads two sections out of it.
pub fn markdown(html: &str) -> String {
    let blocks: Vec<(bool, String)> = blocks(html)
        .into_iter()
        .map(|block| match block {
            Block::Heading(level, text) => {
                let line = match canonical(level, &text) {
                    Some(name) => name.to_owned(),
                    None => format!("{} {text}", "#".repeat(level as usize)),
                };
                (false, line)
            }
            Block::Paragraph(text) => (false, text),
            Block::Item(text) => (true, format!("- {text}")),
        })
        .collect();

    let mut out = String::new();
    for (index, (is_item, text)) in blocks.iter().enumerate() {
        if index > 0 {
            // Consecutive list items are one list; anything else is its own
            // paragraph.
            let after_item = blocks[index - 1].0;
            out.push_str(if *is_item && after_item { "\n" } else { "\n\n" });
        }
        out.push_str(text);
    }
    while out.ends_with('\n') {
        out.pop();
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// `## Goal` when this heading names a section, in any of the spellings a person
/// writes in a rich-text editor: level 2 or 3, any capitalisation, an optional
/// trailing colon.
fn canonical(level: u8, text: &str) -> Option<&'static str> {
    if level > 3 {
        return None;
    }
    let bare = text.trim().trim_end_matches(':').trim();
    [GOAL, DONE_WHEN, VERIFY].into_iter().find(|name| {
        let name = name.trim_start_matches('#').trim();
        name.eq_ignore_ascii_case(bare)
    })
}

pub fn blocks(html: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut kind = Kind::Paragraph;
    let mut in_item = false;
    let mut pos = 0;

    while pos < html.len() {
        if html.as_bytes()[pos] != b'<' {
            let end = html[pos..]
                .find('<')
                .map_or(html.len(), |offset| pos + offset);
            text.push_str(&html[pos..end]);
            pos = end;
            continue;
        }

        if html[pos..].starts_with("<!--") {
            match html[pos..].find("-->") {
                Some(offset) => {
                    pos += offset + 3;
                    continue;
                }
                // An unterminated comment: everything after it is a comment.
                None => break,
            }
        }

        let Some(close) = html[pos..].find('>').map(|offset| pos + offset) else {
            // A stray `<` is text, not a tag.
            text.push('<');
            pos += 1;
            continue;
        };
        let raw = &html[pos + 1..close];
        pos = close + 1;

        let inner = raw.trim();
        let closing = inner.starts_with('/');
        let name: String = inner
            .trim_start_matches('/')
            .trim_start()
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();

        match (closing, name.as_str()) {
            (_, "br") => text.push('\n'),
            (false, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                flush(&mut out, &mut text, kind);
                kind = Kind::Heading(level_of(&name));
            }
            (true, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                flush(&mut out, &mut text, kind);
                kind = Kind::Paragraph;
            }
            (false, "li") => {
                flush(&mut out, &mut text, kind);
                in_item = true;
                kind = Kind::Item;
            }
            (true, "li") => {
                flush(&mut out, &mut text, kind);
                in_item = false;
                kind = Kind::Paragraph;
            }
            (_, "p" | "div" | "ul" | "ol" | "blockquote" | "pre" | "table" | "tr") => {
                // A paragraph inside a list item is the item's text, not a
                // paragraph of its own.
                if !in_item {
                    flush(&mut out, &mut text, kind);
                }
            }
            // Inline tags, images and anything else: keep the text, drop the tag.
            _ => {}
        }
    }

    flush(&mut out, &mut text, kind);
    out
}

#[derive(Clone, Copy)]
enum Kind {
    Heading(u8),
    Paragraph,
    Item,
}

fn level_of(name: &str) -> u8 {
    name.as_bytes().last().map_or(2, |digit| digit - b'0')
}

fn flush(out: &mut Vec<Block>, text: &mut String, kind: Kind) {
    let cleaned = clean(text);
    text.clear();
    if cleaned.is_empty() {
        return;
    }
    out.push(match kind {
        Kind::Heading(level) => Block::Heading(level, cleaned),
        Kind::Paragraph => Block::Paragraph(cleaned),
        Kind::Item => Block::Item(cleaned),
    });
}

/// Entities decoded, then whitespace folded: a run of spaces or a run of line
/// breaks (from `<br>`) becomes one, so the result reads as markdown rather than
/// as the editor's indentation.
fn clean(raw: &str) -> String {
    let decoded = decode(raw);
    let mut out = String::with_capacity(decoded.len());
    let mut space = false;
    let mut newline = false;
    for character in decoded.chars() {
        let character = if character == '\u{A0}' {
            ' '
        } else {
            character
        };
        if character == '\n' {
            newline = true;
            space = false;
        } else if character.is_whitespace() {
            if !newline {
                space = true;
            }
        } else {
            if newline && !out.is_empty() {
                out.push('\n');
            } else if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            newline = false;
            out.push(character);
        }
    }
    out.trim().to_owned()
}

fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        // No entity is longer than this; a long run of `&` is just text.
        let Some(semi) = after.find(';').filter(|semi| *semi <= 12) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        match entity(&after[1..semi]) {
            Some(character) => {
                out.push(character);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "times" => '×',
        "middot" => '·',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "sect" => '§',
        "deg" => '°',
        _ => return None,
    })
}

/// Text as the single paragraph of an HTML comment, since Plane's comment field
/// is HTML too and a branch name or a URL must survive it.
pub fn paragraph(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 7);
    out.push_str("<p>");
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            character => out.push(character),
        }
    }
    out.push_str("</p>");
    out
}
