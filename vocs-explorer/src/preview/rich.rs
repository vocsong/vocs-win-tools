//! Text with headings, lists, tables and pictures: Markdown, notebooks, web pages and documents
//! all end up as this.

use crate::sys::wic::Pixels;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    /// How deep, and what stands in front: a dot, a number or a box.
    Item(u8, String, Vec<Span>),
    Quote(Vec<Span>),
    Code(String, String),
    Table(Vec<Vec<Vec<Span>>>),
    Picture(Arc<Pixels>),
    Rule,
    /// Smaller and quieter, such as "Page 3".
    Note(String),
}

pub fn plain(text: impl Into<String>) -> Vec<Span> {
    vec![Span { text: text.into(), ..Span::default() }]
}

/// All the text, for tests and for the number of words.
pub fn words(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut add = |spans: &[Span]| {
        spans.iter().for_each(|s| out.push_str(&s.text));
        out.push('\n');
    };
    for b in blocks {
        match b {
            Block::Heading(_, s) | Block::Paragraph(s) | Block::Quote(s) | Block::Item(_, _, s) => {
                add(s)
            }
            Block::Table(rows) => rows.iter().flatten().for_each(|c| add(c)),
            Block::Code(_, t) | Block::Note(t) => add(&plain(t.as_str())),
            Block::Picture(_) | Block::Rule => {}
        }
    }
    out
}

/// More pictures than this would only slow a long page down.
const PICTURES: usize = 40;

/// Pictures beside the file are loaded. Nothing is ever fetched from the internet.
pub fn markdown(text: &str, folder: Option<&Path>) -> Vec<Block> {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
    let mut out = Vec::new();
    // A block of settings at the top is not meant to be read.
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n"))
        && let Some(end) = rest.find("\n---")
    {
        out.push(Block::Code("yaml".into(), rest[..end].trim_end().into()));
        body = rest[end + 4..].trim_start_matches(['-', '\r', '\n']);
    }
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let mut spans: Vec<Span> = Vec::new();
    let mut now = Span::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut marker: Option<String> = None;
    let mut quote = 0;
    let mut code: Option<(String, String)> = None;
    let mut table: Vec<Vec<Vec<Span>>> = Vec::new();
    let mut in_table = false;
    let mut pictures = 0;
    let mut alt = 0;
    let end = |spans: &mut Vec<Span>,
               marker: &mut Option<String>,
               depth: usize,
               quote: i32,
               out: &mut Vec<Block>| {
        let spans = std::mem::take(spans);
        if spans.iter().all(|s| s.text.trim().is_empty()) && marker.is_none() {
            return;
        }
        out.push(match marker.take() {
            Some(m) => Block::Item(depth.saturating_sub(1) as u8, m, spans),
            None if depth > 0 => Block::Item(depth.saturating_sub(1) as u8, String::new(), spans),
            None if quote > 0 => Block::Quote(spans),
            None => Block::Paragraph(spans),
        });
    };
    for event in Parser::new_ext(body, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => spans.clear(),
                Tag::BlockQuote(_) => quote += 1,
                Tag::CodeBlock(kind) => {
                    end(&mut spans, &mut marker, lists.len(), quote, &mut out);
                    let name = match kind {
                        CodeBlockKind::Fenced(name) => {
                            name.split([' ', ',', '{']).next().unwrap_or_default().to_owned()
                        }
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((name, String::new()));
                }
                Tag::List(first) => {
                    if !spans.is_empty() || marker.is_some() {
                        end(&mut spans, &mut marker, lists.len(), quote, &mut out);
                    }
                    lists.push(first);
                }
                Tag::Item => {
                    marker = Some(match lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "•".into(),
                    });
                }
                Tag::Table(_) => {
                    in_table = true;
                    table.clear();
                }
                Tag::TableHead | Tag::TableRow => table.push(Vec::new()),
                Tag::Emphasis => now.italic = true,
                Tag::Strong => now.bold = true,
                Tag::Strikethrough => now.strike = true,
                Tag::Link { dest_url, .. } => now.link = Some((&*dest_url).into()),
                Tag::Image { dest_url, .. } => {
                    alt += 1;
                    let near = folder.filter(|_| pictures < PICTURES);
                    let path = near.and_then(|f| beside(f, &dest_url));
                    if let Some(p) = path.and_then(|p| super::picture::small(&p, 1400)) {
                        pictures += 1;
                        end(&mut spans, &mut marker, lists.len(), quote, &mut out);
                        out.push(Block::Picture(Arc::new(p)));
                    } else {
                        spans.push(Span { text: "🖼 ".into(), ..Span::default() });
                        alt -= 1;
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(level) => {
                    out.push(Block::Heading(level as u8, std::mem::take(&mut spans)));
                }
                TagEnd::Paragraph | TagEnd::HtmlBlock | TagEnd::FootnoteDefinition => {
                    end(&mut spans, &mut marker, lists.len(), quote, &mut out);
                }
                TagEnd::Item => {
                    if !spans.is_empty() || marker.is_some() {
                        end(&mut spans, &mut marker, lists.len(), quote, &mut out);
                    }
                }
                TagEnd::BlockQuote(_) => quote -= 1,
                TagEnd::CodeBlock => {
                    if let Some((name, text)) = code.take() {
                        out.push(Block::Code(name, text.trim_end().to_owned()));
                    }
                }
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::TableCell => {
                    if let Some(row) = table.last_mut() {
                        row.push(std::mem::take(&mut spans));
                    }
                }
                TagEnd::Table => {
                    in_table = false;
                    out.push(Block::Table(std::mem::take(&mut table)));
                }
                TagEnd::Emphasis => now.italic = false,
                TagEnd::Strong => now.bold = false,
                TagEnd::Strikethrough => now.strike = false,
                TagEnd::Link => now.link = None,
                TagEnd::Image => alt = 0,
                _ => {}
            },
            Event::Text(text) => match &mut code {
                Some((_, body)) => body.push_str(&text),
                None if alt > 0 => {}
                None => spans.push(Span { text: text.into_string(), ..now.clone() }),
            },
            Event::Code(text) => {
                spans.push(Span { text: text.into_string(), code: true, ..now.clone() });
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                spans.push(Span { text: text.into_string(), code: true, ..now.clone() });
            }
            Event::SoftBreak => spans.push(Span { text: " ".into(), ..now.clone() }),
            Event::HardBreak => spans.push(Span { text: "\n".into(), ..now.clone() }),
            Event::Html(html) | Event::InlineHtml(html) => {
                if html.trim_start().starts_with("<br") {
                    spans.push(Span { text: "\n".into(), ..Span::default() });
                } else if !in_table && html.contains(|c: char| c.is_alphanumeric()) {
                    // Many read-me files begin with a few lines of HTML.
                    let text = self::html(&html, folder);
                    if text.iter().any(|b| matches!(b, Block::Picture(_) | Block::Heading(..))) {
                        out.extend(text);
                    } else {
                        for b in text {
                            if let Block::Paragraph(s) = b {
                                spans.extend(s);
                            }
                        }
                    }
                }
            }
            Event::FootnoteReference(name) => {
                spans.push(Span { text: format!("[{name}]"), ..now.clone() });
            }
            Event::Rule => out.push(Block::Rule),
            Event::TaskListMarker(done) => marker = Some(if done { "☑" } else { "☐" }.into()),
        }
    }
    end(&mut spans, &mut marker, lists.len(), quote, &mut out);
    out
}

/// A picture that is named in a text, seen from its folder. Never one with a full path:
/// `\\server\x.png` would make Windows introduce the user to that server.
fn beside(folder: &Path, url: &str) -> Option<PathBuf> {
    let name = decode_url(url).replace('/', "\\");
    let near = !name.is_empty() && !name.starts_with('\\') && !name.contains(':');
    near.then(|| folder.join(name))
}

/// `%20` and friends.
fn decode_url(url: &str) -> String {
    let b = url.split(['?', '#']).next().unwrap_or_default().as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let hex = |c: Option<&u8>| c.and_then(|c| char::from(*c).to_digit(16));
        if b[i] == b'%'
            && let (Some(a), Some(c)) = (hex(b.get(i + 1)), hex(b.get(i + 2)))
        {
            out.push((a * 16 + c) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The text of a web page. Scripts are never run, and nothing is fetched.
pub fn html(text: &str, folder: Option<&Path>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut now = Span::default();
    let (mut bold, mut italic, mut code) = (0i32, 0i32, 0i32);
    let mut lists: Vec<Option<u32>> = Vec::new();
    let mut marker: Option<String> = None;
    let mut heading = 0u8;
    let mut quote = 0;
    let mut pre = false;
    let mut table: Option<Vec<Vec<Vec<Span>>>> = None;
    let mut pictures = 0;
    let mut rest = text;
    // Ends whatever paragraph is being collected.
    macro_rules! flush {
        () => {{
            let done = tidy(std::mem::take(&mut spans));
            if !done.is_empty() {
                let depth = lists.len().saturating_sub(1) as u8;
                out.push(match () {
                    () if heading > 0 => Block::Heading(heading, done),
                    () if marker.is_some() || !lists.is_empty() => {
                        Block::Item(depth, marker.take().unwrap_or_default(), done)
                    }
                    () if quote > 0 => Block::Quote(done),
                    () => Block::Paragraph(done),
                });
            }
        }};
    }
    while !rest.is_empty() {
        let open = rest.find('<').unwrap_or(rest.len());
        if open > 0 {
            let text = entities(&rest[..open]);
            let text = if pre { text } else { squeeze(&text) };
            if !text.is_empty() {
                let span = Span {
                    text,
                    bold: bold > 0,
                    italic: italic > 0,
                    code: code > 0,
                    ..now.clone()
                };
                spans.push(span);
            }
            rest = &rest[open..];
            continue;
        }
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |e| &comment[e + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[1..close];
        rest = &rest[close + 1..];
        let (ends, tag) = tag.strip_prefix('/').map_or((false, tag), |t| (true, t));
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let step = if ends { -1 } else { 1 };
        match name.as_str() {
            "script" | "style" | "head" | "template" | "noscript" | "svg"
                if !ends && !tag.ends_with('/') =>
            {
                let close = format!("</{name}");
                let lower = crate::model::query::find(rest, &close);
                rest = lower.map_or("", |e| &rest[e..]);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                flush!();
                heading = if ends { 0 } else { name.as_bytes()[1] - b'0' };
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav"
            | "aside" | "figure" | "figcaption" | "body" | "title" | "dl" | "dt" | "dd"
            | "center" | "form" | "summary" | "details"
                if table.is_none() =>
            {
                flush!();
            }
            "br" => spans.push(Span { text: "\n".into(), ..now.clone() }),
            "hr" => {
                flush!();
                out.push(Block::Rule);
            }
            "b" | "strong" => bold += step,
            "i" | "em" | "cite" => italic += step,
            "code" | "kbd" | "tt" | "samp" => code += step,
            "pre" => {
                if ends {
                    let text: String =
                        std::mem::take(&mut spans).into_iter().map(|s| s.text).collect();
                    out.push(Block::Code(String::new(), text.trim_matches('\n').into()));
                } else {
                    flush!();
                }
                pre = !ends;
            }
            "blockquote" => {
                flush!();
                quote += step;
            }
            "ul" | "ol" => {
                flush!();
                if ends {
                    lists.pop();
                } else {
                    lists.push((name == "ol").then_some(0));
                }
            }
            "li" => {
                flush!();
                marker = (!ends).then(|| match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{n}.")
                    }
                    _ => "•".into(),
                });
            }
            "a" => {
                let to = attribute(tag, "href").filter(|h| h.contains("://"));
                now.link = if ends { None } else { to.map(Into::into) };
            }
            "table" => {
                flush!();
                if ends {
                    let rows = table.take().unwrap_or_default();
                    if !rows.is_empty() {
                        out.push(Block::Table(rows));
                    }
                } else {
                    table = Some(Vec::new());
                }
            }
            "tr" if !ends => {
                if let Some(t) = &mut table {
                    t.push(Vec::new());
                }
            }
            "td" | "th" => {
                if let Some(t) = &mut table {
                    if ends {
                        let cell = tidy(std::mem::take(&mut spans));
                        match t.last_mut() {
                            Some(row) => row.push(cell),
                            None => t.push(vec![cell]),
                        }
                    } else {
                        spans.clear();
                    }
                }
            }
            "img" | "image" => {
                let from = attribute(tag, "src").or_else(|| attribute(tag, "xlink:href"));
                let near = folder.zip(from).filter(|_| pictures < PICTURES);
                let picture = near
                    .and_then(|(f, s)| beside(f, &s))
                    .and_then(|p| super::picture::small(&p, 1400));
                if let Some(p) = picture {
                    pictures += 1;
                    flush!();
                    out.push(Block::Picture(Arc::new(p)));
                } else if let Some(alt) = attribute(tag, "alt").filter(|a| !a.is_empty()) {
                    spans.push(Span { text: format!("🖼 {alt} "), ..now.clone() });
                }
            }
            _ => {}
        }
    }
    flush!();
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = tag[from..].find(name).map(|a| from + a) {
        let rest = tag[at + name.len()..].trim_start();
        from = at + name.len();
        let before = tag[..at].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace() && c != '"' && c != '\'') {
            continue;
        }
        let Some(value) = rest.strip_prefix('=').map(str::trim_start) else { continue };
        return Some(entities(&match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next()?.to_owned(),
            _ => value.split(|c: char| c.is_whitespace()).next()?.to_owned(),
        }));
    }
    None
}

/// Any amount of space becomes one.
fn squeeze(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        let is = c.is_whitespace() && c != '\u{A0}';
        if !is {
            out.push(c);
        } else if !space {
            out.push(' ');
        }
        space = is;
    }
    out
}

/// Without space at the ends, or nothing if that is all there is.
fn tidy(mut spans: Vec<Span>) -> Vec<Span> {
    while spans.first().is_some_and(|s| s.text.trim().is_empty()) {
        spans.remove(0);
    }
    while spans.last().is_some_and(|s| s.text.trim().is_empty()) {
        spans.pop();
    }
    if let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = spans.last_mut() {
        last.text = last.text.trim_end().to_owned();
    }
    spans
}

/// `&amp;` and friends.
pub fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.as_bytes().iter().take(12).position(|&b| b == b';');
        let known = end.and_then(|end| {
            let name = &rest[1..end];
            let number = name.strip_prefix('#').and_then(|n| {
                let hex = n.strip_prefix(['x', 'X']).map(|h| u32::from_str_radix(h, 16));
                hex.unwrap_or_else(|| n.parse()).ok().and_then(char::from_u32)
            });
            let c = number.or(match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{A0}'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "hellip" => Some('…'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "bull" => Some('•'),
                "middot" => Some('·'),
                "times" => Some('×'),
                "rarr" => Some('→'),
                "larr" => Some('←'),
                "euro" => Some('€'),
                "deg" => Some('°'),
                _ => None,
            });
            c.map(|c| (c, end))
        });
        match known {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// A Jupyter notebook: text, code and what the code printed or drew.
pub fn notebook(json: &str) -> Option<Vec<Block>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let language = v["metadata"]["kernelspec"]["language"].as_str().unwrap_or("python").to_owned();
    let joined = |v: &serde_json::Value| match v {
        serde_json::Value::Array(lines) => lines.iter().filter_map(|l| l.as_str()).collect(),
        serde_json::Value::String(text) => text.clone(),
        _ => String::new(),
    };
    let mut out = Vec::new();
    let mut pictures = 0;
    for cell in v["cells"].as_array()? {
        let source = joined(&cell["source"]);
        if cell["cell_type"] == "markdown" {
            out.extend(markdown(&source, None));
            continue;
        }
        if source.trim().is_empty() {
            continue;
        }
        out.push(Block::Code(language.clone(), source));
        for output in cell["outputs"].as_array().into_iter().flatten() {
            let data = &output["data"];
            let picture = ["image/png", "image/jpeg"].iter().find_map(|t| data[t].as_str());
            if let Some(p) = picture
                .filter(|_| pictures < PICTURES)
                .and_then(|p| super::picture::small_bytes(&base64(p), 1400))
            {
                pictures += 1;
                out.push(Block::Picture(Arc::new(p)));
                continue;
            }
            let mut text = joined(&output["text"]);
            if text.is_empty() {
                text = joined(&data["text/plain"]);
            }
            if text.is_empty() && output["output_type"] == "error" {
                text = format!(
                    "{}: {}",
                    output["ename"].as_str().unwrap_or_default(),
                    output["evalue"].as_str().unwrap_or_default()
                );
            }
            if let Some((end, _)) = text.char_indices().nth(4000) {
                text.truncate(end);
                text.push('…');
            }
            if !text.trim().is_empty() {
                out.push(Block::Note(text.trim_end().into()));
            }
        }
    }
    Some(out)
}

pub fn base64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for b in text.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_keeps_its_structure() {
        let text = "---\ntitle: x\n---\n# Hi *you*\n\nSome **bold** `code` [link](http://a.b).\n\n\
            1. one\n2. two\n   - deep\n\n- [x] done\n- [ ] open\n\n> said\n\n```rs\nfn a() {}\n```\n\n\
            | a | b |\n|---|---|\n| 1 | 2 |\n\n---\n";
        let b = markdown(text, None);
        assert_eq!(b[0], Block::Code("yaml".into(), "title: x".into()));
        let Block::Heading(1, h) = &b[1] else { panic!("{b:?}") };
        assert!(h[0].text == "Hi " && h[1].italic);
        let Block::Paragraph(p) = &b[2] else { panic!("{b:?}") };
        assert!(p.iter().any(|s| s.bold && s.text == "bold") && p.iter().any(|s| s.code));
        assert!(p.iter().any(|s| s.link.as_deref() == Some("http://a.b")));
        let items: Vec<(u8, &str)> = b
            .iter()
            .filter_map(
                |b| if let Block::Item(d, m, _) = b { Some((*d, m.as_str())) } else { None },
            )
            .collect();
        assert_eq!(items, [(0, "1."), (0, "2."), (1, "•"), (0, "☑"), (0, "☐")]);
        assert!(b.contains(&Block::Quote(plain("said"))));
        assert!(b.contains(&Block::Code("rs".into(), "fn a() {}".into())));
        assert!(
            b.iter()
                .any(|b| matches!(b, Block::Table(rows) if rows.len() == 2 && rows[1].len() == 2))
        );
        assert_eq!(b.last(), Some(&Block::Rule));
    }

    #[test]
    fn only_pictures_nearby_are_opened() {
        let is = |url: &str| beside(Path::new(r"C:\a"), url);
        assert_eq!(is("b%20c/d.png?x=1"), Some(r"C:\a\b c\d.png".into()));
        assert_eq!(is("../d.png"), Some(r"C:\a\..\d.png".into()));
        for far in [
            r"\\evil\x.png",
            "//evil/x.png",
            "%5C%5Cevil%5Cx.png",
            "/x.png",
            "http://a/b.png",
            "C:/x.png",
            "",
        ] {
            assert_eq!(is(far), None, "{far}");
        }
    }

    #[test]
    fn web_pages_become_text() {
        let b = html(
            "<head><title>no</title></head><h1>A &amp; B</h1><script>if (a<b) {}</script>\
             <p>one\n  <b>two</b><br>three</p><ul><li>x<li>y</ul>\
             <table><tr><th>k</th><td>v</td></tr></table><pre>a\n b</pre>",
            None,
        );
        assert_eq!(b[0], Block::Heading(1, plain("A & B")));
        assert_eq!(words(&b[1..2]), "one two\nthree\n");
        assert_eq!(b[2], Block::Item(0, "•".into(), plain("x")));
        assert!(matches!(&b[4], Block::Table(r) if r[0].len() == 2));
        assert_eq!(b[5], Block::Code(String::new(), "a\n b".into()));
        for odd in ["<", "<a", "&", "&#xZZ;", "<table><td>x", "</ul></li>", "<!--"] {
            html(odd, None);
        }
    }

    #[test]
    fn notebooks_show_code_and_results() {
        let json = r##"{"cells":[{"cell_type":"markdown","source":["# T"]},
            {"cell_type":"code","source":"1+1","outputs":[{"output_type":"execute_result",
            "data":{"text/plain":["2"]}}]}],"metadata":{}}"##;
        let b = notebook(json).unwrap();
        assert_eq!(b[1..], [Block::Code("python".into(), "1+1".into()), Block::Note("2".into())]);
        assert_eq!(base64("aGk="), b"hi");
        assert_eq!(notebook("{}"), None);
    }
}
