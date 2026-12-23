//! HTML to Markdown conversion in a single pass over the token stream.
//!
//! Pages are hostile input. DOM-based converters recurse on element depth, so a small page of
//! nested tags can overflow the stack and abort the whole process. This keeps no tree: state is
//! a few flags and counters, and time and memory stay linear in the input.

use html5gum::{DefaultEmitter, StartTag, Token, Tokenizer};
use url::Url;

const MAX_LINK_LEN: usize = 500;
const MAX_LIST_INDENT: usize = 6;
/// Below this, a `<main>` region is probably a shell, so the whole page is used instead.
const MIN_MAIN_LEN: usize = 200;

#[derive(Debug, PartialEq)]
pub struct Page {
    pub title: String,
    pub markdown: String,
}

pub fn to_markdown(html: &str, base: &Url) -> Page {
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut w = Writer {
        base,
        out: String::with_capacity(html.len() / 4),
        title: String::new(),
        in_title: false,
        skip: None,
        pre: None,
        link: None,
        lists: Vec::new(),
        table: Table::default(),
        main: Region::default(),
        article: Region::default(),
    };
    for Ok(token) in Tokenizer::new_with_emitter(html, emitter) {
        match token {
            Token::StartTag(tag) => w.start(&tag),
            Token::EndTag(tag) => w.end(&String::from_utf8_lossy(&tag.name)),
            Token::String(text) => w.text(&String::from_utf8_lossy(&text)),
            _ => {}
        }
    }
    w.finish()
}

/// Output range of one element, used to pick main content out of the site around it.
#[derive(Default)]
struct Region {
    /// Tag that opened the region; nested tags of the same name keep it open.
    tag: String,
    start: Option<usize>,
    end: Option<usize>,
    depth: usize,
}

impl Region {
    fn open(&mut self, tag: &str, at: usize, begins: bool) {
        if self.start.is_none() && begins {
            self.tag = tag.to_string();
            self.start = Some(at);
            self.depth = 1;
        } else if self.depth > 0 && self.tag == tag {
            self.depth += 1;
        }
    }

    fn close(&mut self, tag: &str, at: usize) {
        if self.depth > 0 && self.tag == tag {
            self.depth -= 1;
            if self.depth == 0 {
                self.end = Some(at);
            }
        }
    }

    fn slice<'a>(&self, out: &'a str) -> Option<&'a str> {
        let text = out.get(self.start?..self.end.unwrap_or(out.len()))?;
        (text.trim().len() >= MIN_MAIN_LEN).then_some(text)
    }
}

#[derive(Default)]
struct Table {
    in_cell: bool,
    cells: usize,
    rows: usize,
}

struct Pre {
    text: String,
    language: String,
}

struct Writer<'a> {
    base: &'a Url,
    out: String,
    title: String,
    in_title: bool,
    /// Element being dropped, with its same-name nesting depth.
    skip: Option<(String, usize)>,
    pre: Option<Pre>,
    /// Current link: output offset of its text, and its target if that is worth keeping.
    link: Option<(usize, Option<String>)>,
    /// Open lists: the next number for ordered ones, `None` for bullets.
    lists: Vec<Option<usize>>,
    table: Table,
    main: Region,
    article: Region,
}

impl Writer<'_> {
    fn start(&mut self, tag: &StartTag<()>) {
        let name = String::from_utf8_lossy(&tag.name).into_owned();
        if let Some((skipped, depth)) = &mut self.skip {
            if *skipped == name && !tag.self_closing {
                *depth += 1;
            }
            return;
        }
        if self.pre.is_some() {
            match name.as_str() {
                "br" => self.text("\n"),
                "code" => {
                    let language = language(tag);
                    if let Some(pre) = self.pre.as_mut().filter(|p| p.language.is_empty()) {
                        pre.language = language;
                    }
                }
                _ => {}
            }
            return;
        }
        let is_main = name == "main" || attr(tag, "role").is_some_and(|r| r == "main");
        if is_main || name == "article" {
            self.close_link();
            self.newlines(2);
        }
        self.main.open(&name, self.out.len(), is_main);
        self.article.open(&name, self.out.len(), name == "article");
        match name.as_str() {
            "script" | "style" | "noscript" | "template" | "svg" | "nav" | "iframe" | "object"
            | "canvas" | "button" | "select" | "textarea" => {
                if !(name == "svg" && tag.self_closing) {
                    self.skip = Some((name, 1));
                }
            }
            "title" => self.in_title = self.title.is_empty(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.newlines(2);
                let level = usize::from(name.as_bytes()[1] - b'0');
                self.out.extend(std::iter::repeat_n('#', level));
                self.out.push(' ');
            }
            "br" => self.newlines(1),
            "hr" => {
                self.newlines(2);
                self.out.push_str("---");
                self.newlines(2);
            }
            "pre" => {
                self.close_link();
                self.pre = Some(Pre {
                    text: String::new(),
                    language: language(tag),
                });
            }
            "code" => self.out.push('`'),
            "a" => {
                self.close_link();
                let target = attr(tag, "href").and_then(|h| self.resolve(&h));
                self.link = Some((self.out.len(), target));
            }
            "img" => {
                if let Some(alt) = attr(tag, "alt").filter(|a| !a.trim().is_empty()) {
                    self.text(&format!("[image: {}]", alt.trim()));
                }
            }
            "ul" | "ol" => {
                if self.lists.is_empty() {
                    self.newlines(2);
                }
                self.lists.push((name == "ol").then_some(1));
            }
            "li" => {
                self.newlines(1);
                let depth = self.lists.len().saturating_sub(1).min(MAX_LIST_INDENT);
                self.out.extend(std::iter::repeat_n("  ", depth));
                match self.lists.last_mut() {
                    Some(Some(n)) => {
                        self.out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => self.out.push_str("- "),
                }
            }
            "table" => {
                self.end_row();
                self.newlines(2);
                self.table = Table::default();
            }
            "tr" => {
                self.end_row();
                self.newlines(1);
            }
            "td" | "th" => {
                self.end_cell();
                self.out
                    .push_str(if self.table.cells == 0 { "| " } else { " | " });
                self.table.cells += 1;
                self.table.in_cell = true;
            }
            "dd" => {
                self.newlines(1);
                self.out.push_str("  ");
            }
            "blockquote" => {
                self.newlines(2);
                self.out.push_str("> ");
            }
            _ => self.newlines(block_spacing(&name)),
        }
    }

    fn end(&mut self, name: &str) {
        if let Some((skipped, depth)) = &mut self.skip {
            if skipped == name {
                *depth -= 1;
                if *depth == 0 {
                    self.skip = None;
                }
            }
            return;
        }
        if self.pre.is_some() {
            if name == "pre" {
                self.close_pre();
            }
            return;
        }
        if name == self.main.tag || name == self.article.tag {
            self.close_link();
            self.main.close(name, self.out.len());
            self.article.close(name, self.out.len());
        }
        match name {
            "title" => self.in_title = false,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" => self.newlines(2),
            "code" => self.out.push('`'),
            "a" => self.close_link(),
            "ul" | "ol" => {
                self.lists.pop();
                self.newlines(if self.lists.is_empty() { 2 } else { 1 });
            }
            "td" | "th" => self.end_cell(),
            "tr" => self.end_row(),
            "table" => {
                self.end_row();
                self.newlines(2);
            }
            _ => self.newlines(block_spacing(name)),
        }
    }

    fn text(&mut self, text: &str) {
        if self.skip.is_some() {
            return;
        }
        if self.in_title {
            self.title.push_str(text);
            return;
        }
        if let Some(pre) = &mut self.pre {
            pre.text.push_str(text);
            return;
        }
        // Collapse whitespace runs, including across token boundaries.
        for (i, word) in text.split(char::is_whitespace).enumerate() {
            if i > 0 && !self.out.is_empty() && !self.out.ends_with([' ', '\n']) {
                self.out.push(' ');
            }
            self.out.push_str(word);
        }
    }

    /// Ends the current line and pads to `n` newlines. Table cells must stay on one line.
    fn newlines(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        if self.table.in_cell {
            if !self.out.ends_with(' ') {
                self.out.push(' ');
            }
            return;
        }
        self.out.truncate(self.out.trim_end_matches(' ').len());
        if self.out.is_empty() {
            return;
        }
        let have = self
            .out
            .bytes()
            .rev()
            .take(n)
            .take_while(|&b| b == b'\n')
            .count();
        self.out.extend(std::iter::repeat_n('\n', n - have));
    }

    fn close_link(&mut self) {
        let Some((start, target)) = self.link.take() else {
            return;
        };
        // Newline handling may have trimmed output back past the start of the link.
        let start = start.min(self.out.len());
        let label = self.out[start..].trim();
        // Permalink markers beside headings are noise.
        if matches!(label, "#" | "§" | "¶" | "🔗") {
            self.out.truncate(start);
            return;
        }
        let Some(target) = target.filter(|_| !label.is_empty() && !label.contains('\n')) else {
            return;
        };
        let link = format!("[{label}]({target})");
        let trailing_space = self.out.ends_with(' ');
        self.out.truncate(start);
        self.out.push_str(&link);
        if trailing_space {
            self.out.push(' ');
        }
    }

    fn close_pre(&mut self) {
        let Some(pre) = self.pre.take() else { return };
        let text = pre.text.trim_matches('\n');
        if text.trim().is_empty() {
            return;
        }
        // The fence must be longer than any backtick run inside the block.
        let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        self.table.in_cell = false;
        self.newlines(2);
        self.out
            .push_str(&format!("{fence}{}\n{text}\n{fence}", pre.language));
        self.newlines(2);
    }

    fn end_cell(&mut self) {
        self.close_link();
        self.table.in_cell = false;
        self.out.truncate(self.out.trim_end_matches(' ').len());
    }

    fn end_row(&mut self) {
        self.end_cell();
        if self.table.cells == 0 {
            return;
        }
        self.out.push_str(" |");
        if self.table.rows == 0 {
            self.newlines(1);
            self.out.push('|');
            self.out
                .extend(std::iter::repeat_n(" --- |", self.table.cells));
        }
        self.table.rows += 1;
        self.table.cells = 0;
        self.newlines(1);
    }

    fn resolve(&self, href: &str) -> Option<String> {
        if href.starts_with('#') || href.len() > MAX_LINK_LEN {
            return None;
        }
        let url = self.base.join(href).ok()?;
        (matches!(url.scheme(), "http" | "https") && url.as_str().len() <= MAX_LINK_LEN)
            .then(|| url.into())
    }

    fn finish(mut self) -> Page {
        self.close_pre();
        self.close_link();
        self.end_row();
        let markdown = self
            .main
            .slice(&self.out)
            .or_else(|| self.article.slice(&self.out))
            .unwrap_or(&self.out)
            .trim()
            .to_string();
        Page {
            title: self.title.split_whitespace().collect::<Vec<_>>().join(" "),
            markdown,
        }
    }
}

fn block_spacing(name: &str) -> usize {
    match name {
        "p" | "section" | "aside" | "header" | "footer" | "figure" | "details" | "dl"
        | "fieldset" | "form" => 2,
        "div" | "li" | "dt" | "dd" | "summary" | "figcaption" | "address" | "option"
        | "caption" => 1,
        _ => 0,
    }
}

fn attr(tag: &StartTag<()>, name: &str) -> Option<String> {
    tag.attributes
        .iter()
        .find(|(key, _)| key.as_slice() == name.as_bytes())
        .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
}

/// Code block language from a `language-x` or `lang-x` class.
fn language(tag: &StartTag<()>) -> String {
    let class = attr(tag, "class").unwrap_or_default();
    class
        .split_whitespace()
        .find_map(|c| c.strip_prefix("language-").or(c.strip_prefix("lang-")))
        .map(|lang| {
            lang.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '#'))
                .take(20)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn md(html: &str) -> String {
        let base = Url::parse("https://docs.example/guide/").unwrap();
        to_markdown(html, &base).markdown
    }

    #[test]
    fn converts_documentation_markup() {
        let base = Url::parse("https://docs.example/guide/").unwrap();
        let page = to_markdown(
            "<html><head><title> My\n Docs </title><style>x{}</style></head><body>\
             <nav>menu</nav><script>evil('<p>')</script><h1>Title <a href='#t'>§</a></h1><!-- hidden -->\
             <p>Use <code>x</code>  and\n <a href=\"../api\">the API</a>.</p>\
             <pre><code class=\"hl language-rust\">fn main() {\n    let x = &amp;1;\n}\n</code></pre>\
             <ul><li>one<ul><li>inner</li></ul></li><li>two</ul><ol><li>a<li>b</ol>\
             <table><tr><th>A</th><th>B</th></tr><tr><td><p>1</p></td><td>2</td></tr></table>\
             <p>end</p></body></html>",
            &base,
        );
        assert_eq!(page.title, "My Docs");
        assert_eq!(
            page.markdown,
            "# Title\n\nUse `x` and [the API](https://docs.example/api).\n\n\
             ```rust\nfn main() {\n    let x = &1;\n}\n```\n\n\
             - one\n  - inner\n- two\n\n1. a\n2. b\n\n\
             | A | B |\n| --- | --- |\n| 1 | 2 |\n\nend"
        );
    }

    #[test]
    fn prefers_substantial_main_content() {
        let body = "word ".repeat(80);
        let page =
            format!("<div>sidebar</div><main><h1>T</h1><p>{body}</p></main><footer>f</footer>");
        assert!(md(&page).starts_with("# T"));
        assert!(!md(&page).contains("sidebar"));
        assert!(md("<div>sidebar</div><main>tiny</main>").contains("sidebar"));
        let sphinx =
            format!("<div>nav<div role='main'><div>{body}</div>tail</div><div>footer</div></div>");
        let text = md(&sphinx);
        assert!(text.ends_with("tail") && !text.contains("nav"), "{text}");
    }

    #[test]
    fn page_code_cannot_close_its_own_fence() {
        assert!(md("<pre>```\nescape</pre>").starts_with("````\n"));
    }

    #[test]
    fn drops_non_web_links() {
        assert_eq!(
            md("<a href='javascript:x()'>a</a> <a href='data:,x'>b</a>"),
            "a b"
        );
    }

    #[test]
    fn hostile_markup_stays_linear_and_never_overflows() {
        let started = Instant::now();
        for unit in [
            "<div>",
            "<b>",
            "<ul><li>",
            "<table><tr><td>",
            "<a href=x><p>",
            "<pre>",
            "<main>",
            "<blockquote>",
            "<svg>",
            "<nav>",
            "</ul></table></a></main>",
            "<a href=x>y ",
            "&amp;",
            "<",
            "<!--",
            "<li>x",
            "<td>",
            "<code>",
        ] {
            md(&unit.repeat(200_000 / unit.len()));
        }
        let attrs: String = (0..20_000).map(|i| format!(" a{i}=1")).collect();
        md(&format!("<p{attrs}>"));
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }
}
