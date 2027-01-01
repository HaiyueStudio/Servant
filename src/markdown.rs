//! Native RichEdit document. Only the formatting below is generated as RTF;
//! model text, including embedded HTML and RTF control words, is always escaped.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::fmt::Write;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub struct Reveal {
    buf: String,
    shown: usize,
    remaining_ticks: Option<usize>,
}
impl Reveal {
    pub fn push(&mut self, chunk: &str) {
        if chunk.is_empty() {
            *self = Self::default()
        } else {
            self.buf.push_str(chunk)
        }
    }
    pub fn finish(&mut self, text: &str) {
        if !text.starts_with(self.visible()) {
            self.shown = 0
        }
        self.buf = text.to_owned();
        self.remaining_ticks = Some(20);
    }
    pub fn visible(&self) -> &str {
        &self.buf[..self.shown]
    }
    // Avoid flashing incomplete Markdown control runs on the last line.
    pub fn preview(&self) -> std::borrow::Cow<'_, str> {
        let s = self.visible();
        let line = s.rsplit('\n').next().unwrap_or_default();
        if line.chars().all(|ch| ch == '#') || line == "-" || line == ">" {
            return s[..s.len() - line.len()].into();
        }
        for mark in ["**", "~~", "`"] {
            if line.matches(mark).count() % 2 == 1 {
                if let Some(prefix) = s.strip_suffix(mark) {
                    return prefix.into();
                }
                if !line.contains("```") {
                    return format!(
                        "{}{}",
                        s.trim_end_matches(mark.chars().next().unwrap()),
                        mark
                    )
                    .into();
                }
            }
        }
        if s.ends_with('*') && !s.ends_with("**") && line.matches('*').count() % 2 == 1 {
            return s.trim_end_matches('*').into();
        }
        s.into()
    }
    pub fn active(&self) -> bool {
        self.shown < self.buf.len()
    }
    pub fn tick(&mut self) -> bool {
        if !self.active() {
            return false;
        }
        // One grapheme for normal chunks. Catch up in small batches on bursts.
        let tail = &self.buf[self.shown..];
        let pending = tail.chars().count();
        let count = if let Some(n) = self.remaining_ticks.as_mut() {
            let k = pending.div_ceil((*n).max(1));
            *n = n.saturating_sub(1);
            k
        } else {
            pending.div_ceil(20)
        };
        let count = count.max(1);
        self.shown += tail
            .graphemes(true)
            .take(count)
            .map(str::len)
            .sum::<usize>();
        true
    }
}

fn escape(out: &mut String, s: &str) {
    for u in s.encode_utf16() {
        match u {
            10 => out.push_str(r"\line "),
            9 => out.push_str(r"\tab "),
            92 | 123 | 125 => {
                out.push('\\');
                out.push(u as u8 as char)
            }
            32..=126 => out.push(u as u8 as char),
            0..=31 => {}
            _ => {
                let _ = write!(out, r"\u{}?", u as i16);
            }
        }
    }
}

fn header() -> String {
    String::from(
        r"{\rtf1\ansi\deff0\uc1{\fonttbl{\f0\fnil\fcharset134 Microsoft YaHei UI;}{\f1\fmodern Consolas;}}{\colortbl ;\red35\green51\blue84;\red48\green87\blue165;\red235\green241\blue255;\red84\green106\blue142;}\pard\sa80\f0\fs23\cf1 ",
    )
}

/// Read-only local data, never interpreted as Markdown, HTML or RTF.
pub fn literal(text: &str) -> Vec<u8> {
    let mut out = header();
    escape(&mut out, text);
    out.push_str("}\0");
    out.into_bytes()
}

pub fn rtf(text: &str) -> Vec<u8> {
    let mut out = header();
    let mut lists = Vec::new();
    let mut cell = 0;
    let mut block_break = false;
    for ev in Parser::new_ext(
        text,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES,
    ) {
        if block_break && !matches!(ev, Event::End(_)) {
            out.push_str(r"\par ");
            block_break = false;
        }
        match ev {
            Event::Start(tag) => match tag {
                Tag::Strong => out.push_str(r"{\b "),
                Tag::Emphasis => out.push_str(r"{\i "),
                Tag::Strikethrough => out.push_str(r"{\strike "),
                Tag::Heading { level, .. } => {
                    let size = match level as usize {
                        1 => 32,
                        2 => 29,
                        _ => 26,
                    };
                    let _ = write!(out, r"{{\b\cf2\fs{size} ");
                }
                Tag::Link { .. } | Tag::Image { .. } => out.push_str(r"{\ul\cf2 "),
                Tag::BlockQuote(_) => {
                    out.push_str(r"{\cf4\i ");
                    escape(&mut out, "▏ ")
                }
                Tag::CodeBlock(_) => out.push_str(r"{\f1\fs22\highlight3 "),
                Tag::List(start) => lists.push(start),
                Tag::Item => {
                    for _ in 1..lists.len() {
                        out.push_str("   ")
                    }
                    if let Some(Some(n)) = lists.last_mut() {
                        let _ = write!(out, "{n}.  ");
                        *n = n.saturating_add(1)
                    } else {
                        escape(&mut out, "•  ")
                    }
                }
                Tag::TableRow => cell = 0,
                Tag::TableHead => {
                    cell = 0;
                    out.push_str(r"{\b\cf2 ")
                }
                Tag::TableCell => {
                    if cell > 0 {
                        escape(&mut out, "   │   ")
                    }
                    cell += 1
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::TableHead => {
                    out.push('}');
                    block_break = true
                }
                TagEnd::Paragraph | TagEnd::Item | TagEnd::TableRow | TagEnd::Table => {
                    block_break = true
                }
                TagEnd::List(_) => {
                    lists.pop();
                    block_break = true
                }
                TagEnd::Link
                | TagEnd::Image
                | TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough => out.push('}'),
                _ => {}
            },
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => escape(&mut out, &s),
            Event::Code(s) => {
                out.push_str(r"{\f1\highlight3\cf2 ");
                escape(&mut out, &s);
                out.push('}')
            }
            Event::TaskListMarker(done) => escape(&mut out, if done { "☑ " } else { "☐ " }),
            Event::SoftBreak | Event::HardBreak => out.push_str(r"\line "),
            Event::Rule => {
                escape(&mut out, "────────────");
                block_break = true
            }
            _ => {}
        }
    }
    out.push_str("}\0");
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_duplicate_final_or_broken_cluster() {
        let mut r = Reveal::default();
        r.push("鲸👩‍💻e\u{301}");
        assert!(r.tick());
        assert_eq!(r.visible(), "鲸");
        r.finish("鲸👩‍💻e\u{301}。");
        r.tick();
        assert_eq!(r.visible(), "鲸👩‍💻");
        r.tick();
        assert_eq!(r.visible(), "鲸👩‍💻e\u{301}");
        r.tick();
        assert_eq!(r.visible(), "鲸👩‍💻e\u{301}。");
        assert!(!r.tick());
        r.push("");
        assert!(r.visible().is_empty());
    }
    #[test]
    fn large_burst_finishes_within_twenty_ticks() {
        let mut stream = Reveal::default();
        let answer = "鲸".repeat(16000);
        stream.finish(&answer);
        for _ in 0..20 {
            stream.tick();
        }
        assert_eq!(stream.visible(), answer);
    }
    #[test]
    fn format_and_escape() {
        let doc=String::from_utf8(rtf("# hello\n\n**one** and *two*\n\n- [x] hi\n\n[site](https://invalid.test)\n\n~~~\n{\\object bad}\n~~~")).unwrap();
        for key in [
            r"\fs32 hello",
            r"\b one",
            r"\i two",
            r"\u9745?",
            r"\ul\cf2 site",
            r"\{\\object bad\}",
        ] {
            assert!(doc.contains(key), "{doc}")
        }
        assert!(!doc.contains("invalid.test"));
    }
}
