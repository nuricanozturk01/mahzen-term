//! HTML to readable terminal text for `tf browse`.
//!
//! The page is untrusted: scripts and styles are never run or shown, control characters (and with them every terminal
//! escape sequence) and bidirectional overrides are removed from the text, and the size of the result is capped.
//! Links get numbers (`[3]`) so the reader can follow them from the keyboard; images are listed so they can be shown.

use std::collections::HashMap;

use ego_tree::NodeRef;
use scraper::node::Node;
use scraper::Html;
use unicode_width::UnicodeWidthChar;
use url::Url;

/// Most lines kept from one page.
const MAX_LINES: usize = 30_000;
/// Most links and images numbered.
const MAX_REFS: usize = 5_000;
/// Deepest element nesting followed; deeper content is skipped.
const MAX_DEPTH: usize = 200;

/// An image found on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub url: Url,
    pub alt: String,
}

/// A page ready to show.
#[derive(Debug, Default)]
pub struct Page {
    pub title: String,
    /// Lines of text, with ANSI styling when colour was asked for.
    pub lines: Vec<String>,
    /// Link targets; link `[n]` is `links[n - 1]`.
    pub links: Vec<Url>,
    /// Images; image `n` is `images[n - 1]`.
    pub images: Vec<ImageRef>,
}

/// Remove what must never reach the terminal from page text: control characters, bidirectional overrides and
/// zero-width characters. Tabs become a space.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            c if c.is_control() => None,
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => None,
            c => Some(c),
        })
        .collect()
}

fn display_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Style switches that are on while walking the tree.
#[derive(Default, Clone, Copy)]
struct Style {
    bold: u32,
    italic: u32,
    underline: u32,
    dim: u32,
}

impl Style {
    fn sgr(self) -> String {
        let mut codes = Vec::new();
        if self.bold > 0 {
            codes.push("1");
        }
        if self.dim > 0 {
            codes.push("2");
        }
        if self.italic > 0 {
            codes.push("3");
        }
        if self.underline > 0 {
            codes.push("4");
        }
        if codes.is_empty() {
            String::new()
        } else {
            format!("\x1b[{}m", codes.join(";"))
        }
    }
}

struct Renderer<'a> {
    base: &'a Url,
    width: usize,
    color: bool,
    page: Page,
    link_ids: HashMap<String, usize>,
    style: Style,
    line: String,
    line_w: usize,
    /// Space wanted before the next word.
    space: bool,
    /// Columns of indentation (lists), and block quote depth.
    indent: usize,
    quote: usize,
    /// Marker for the first line of a list item.
    bullet: Option<String>,
    /// Lists being walked: `Some(next number)` for ordered lists.
    lists: Vec<Option<usize>>,
    /// The line count has reached [`MAX_LINES`].
    full: bool,
}

impl<'a> Renderer<'a> {
    fn new(base: &'a Url, width: usize, color: bool) -> Self {
        Self {
            base,
            width: width.max(20),
            color,
            page: Page::default(),
            link_ids: HashMap::new(),
            style: Style::default(),
            line: String::new(),
            line_w: 0,
            space: false,
            indent: 0,
            quote: 0,
            bullet: None,
            lists: Vec::new(),
            full: false,
        }
    }

    fn prefix(&mut self) -> (String, usize) {
        let mut p = "\u{2502} ".repeat(self.quote);
        let mut w = self.quote * 2;
        if let Some(b) = self.bullet.take() {
            let pad = self.indent.saturating_sub(display_width(&b));
            p.push_str(&" ".repeat(pad));
            p.push_str(&b);
            w += pad + display_width(&b);
        } else {
            p.push_str(&" ".repeat(self.indent));
            w += self.indent;
        }
        (p, w)
    }

    fn push_line(&mut self, text: String) {
        if self.page.lines.len() >= MAX_LINES {
            if !self.full {
                self.full = true;
                self.page
                    .lines
                    .push("[the page is longer than this browser shows]".into());
            }
            return;
        }
        self.page.lines.push(text);
    }

    /// End the current line, if it has anything on it.
    fn flush(&mut self) {
        if self.line_w > 0 {
            let line = std::mem::take(&mut self.line);
            self.push_line(line);
        }
        self.line_w = 0;
        self.space = false;
    }

    /// End the line and leave one empty line (never two in a row).
    fn blank(&mut self) {
        self.flush();
        if !self.page.lines.is_empty() && self.page.lines.last().is_some_and(|l| !l.is_empty()) {
            self.push_line(String::new());
        }
    }

    fn start_line_if_needed(&mut self) {
        if self.line_w == 0 {
            let (p, w) = self.prefix();
            self.line = p;
            self.line_w = w;
            // Width counted so far is only the prefix: a word may always be placed on a fresh line.
            self.space = false;
        }
    }

    fn word(&mut self, w: &str) {
        if w.is_empty() {
            return;
        }
        let ww = display_width(w);
        let prefix_w = self.quote * 2 + self.indent;
        let at_start = self.line_w == 0 || self.line_w <= prefix_w;
        let need = ww + usize::from(self.space && !at_start);
        if !at_start && self.line_w + need > self.width {
            self.flush();
        }
        self.start_line_if_needed();
        let at_start = self.line_w <= prefix_w;
        if self.space && !at_start {
            self.line.push(' ');
            self.line_w += 1;
        }
        self.space = false;
        // A word longer than the line is cut into pieces.
        let mut chunk = String::new();
        let mut cw = 0;
        for c in w.chars() {
            let w1 = c.width().unwrap_or(0);
            if self.line_w + cw + w1 > self.width && !chunk.is_empty() {
                self.emit(&chunk);
                self.line_w += cw;
                self.flush();
                self.start_line_if_needed();
                chunk.clear();
                cw = 0;
            }
            chunk.push(c);
            cw += w1;
        }
        self.emit(&chunk);
        self.line_w += cw;
    }

    fn emit(&mut self, s: &str) {
        let sgr = if self.color {
            self.style.sgr()
        } else {
            String::new()
        };
        if sgr.is_empty() {
            self.line.push_str(s);
        } else {
            self.line.push_str(&sgr);
            self.line.push_str(s);
            self.line.push_str("\x1b[0m");
        }
    }

    fn text(&mut self, raw: &str) {
        let t = clean(raw);
        if t.is_empty() {
            return;
        }
        if t.starts_with(char::is_whitespace) {
            self.space = true;
        }
        for w in t.split_whitespace() {
            self.word(w);
            self.space = true;
        }
        if !t.ends_with(char::is_whitespace) {
            self.space = false;
        }
    }

    fn pre_text(&mut self, raw: &str) {
        let t: String = raw
            .replace("\r\n", "\n")
            .chars()
            .filter_map(|c| match c {
                '\t' => Some(' '),
                '\n' => Some('\n'),
                c => clean(&c.to_string()).chars().next(),
            })
            .collect();
        let t = t.strip_prefix('\n').unwrap_or(&t);
        let t = t.strip_suffix('\n').unwrap_or(t);
        for l in t.split('\n') {
            self.flush();
            self.start_line_if_needed();
            let mut cw = 0;
            let mut chunk = String::new();
            for c in l.chars() {
                let w1 = c.width().unwrap_or(0);
                if self.line_w + cw + w1 > self.width && !chunk.is_empty() {
                    self.emit(&chunk);
                    self.line_w += cw;
                    self.flush();
                    self.start_line_if_needed();
                    chunk.clear();
                    cw = 0;
                }
                chunk.push(c);
                cw += w1;
            }
            self.emit(&chunk);
            // An empty source line still takes a row.
            self.line_w += cw.max(1);
            self.flush();
        }
    }

    fn link_number(&mut self, href: &str) -> Option<usize> {
        let href = href.trim();
        if href.is_empty() || href.starts_with('#') {
            return None;
        }
        let url = self.base.join(href).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let key = url.as_str().to_owned();
        if let Some(n) = self.link_ids.get(&key) {
            return Some(*n);
        }
        if self.page.links.len() >= MAX_REFS {
            return None;
        }
        self.page.links.push(url);
        let n = self.page.links.len();
        self.link_ids.insert(key, n);
        Some(n)
    }

    fn walk_children(&mut self, node: NodeRef<'_, Node>, depth: usize) {
        for child in node.children() {
            self.walk(child, depth);
        }
    }

    fn walk(&mut self, node: NodeRef<'_, Node>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match node.value() {
            Node::Text(t) => self.text(t),
            Node::Element(el) => {
                let name = el.name();
                if matches!(
                    name,
                    "script"
                        | "style"
                        | "noscript"
                        | "template"
                        | "head"
                        | "svg"
                        | "iframe"
                        | "object"
                        | "embed"
                        | "canvas"
                        | "select"
                        | "textarea"
                        | "input"
                        | "datalist"
                        | "audio"
                        | "video"
                        | "math"
                        | "dialog"
                ) {
                    return;
                }
                if el.attr("hidden").is_some()
                    || el.attr("aria-hidden") == Some("true")
                    || el.attr("style").is_some_and(|s| {
                        s.replace(' ', "")
                            .to_ascii_lowercase()
                            .contains("display:none")
                    })
                {
                    return;
                }
                self.element(name, el, node, depth);
            }
            Node::Document | Node::Fragment => self.walk_children(node, depth + 1),
            _ => {}
        }
    }

    fn element(
        &mut self,
        name: &str,
        el: &scraper::node::Element,
        node: NodeRef<'_, Node>,
        depth: usize,
    ) {
        let d = depth + 1;
        match name {
            "br" => {
                self.flush();
                if self.line_w == 0 {
                    // A second <br> is an empty line.
                }
            }
            "hr" => {
                self.blank();
                let w = self
                    .width
                    .saturating_sub(self.quote * 2 + self.indent)
                    .min(60);
                self.word(&"\u{2500}".repeat(w));
                self.blank();
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.blank();
                self.style.bold += 1;
                if name == "h1" {
                    self.style.underline += 1;
                }
                self.walk_children(node, d);
                if name == "h1" {
                    self.style.underline -= 1;
                }
                self.style.bold -= 1;
                self.blank();
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside"
            | "nav" | "form" | "fieldset" | "figure" | "figcaption" | "address" | "details"
            | "summary" | "dl" | "table" | "thead" | "tbody" | "tfoot" | "caption" | "center" => {
                // `div` and friends only break the line; paragraphs and real sections leave a gap.
                if matches!(
                    name,
                    "p" | "table" | "figure" | "dl" | "address" | "details"
                ) {
                    self.blank();
                } else {
                    self.flush();
                }
                if name == "caption" {
                    self.style.bold += 1;
                }
                self.walk_children(node, d);
                if name == "caption" {
                    self.style.bold -= 1;
                }
                if matches!(
                    name,
                    "p" | "table" | "figure" | "dl" | "address" | "details"
                ) {
                    self.blank();
                } else {
                    self.flush();
                }
            }
            "dt" => {
                self.flush();
                self.style.bold += 1;
                self.walk_children(node, d);
                self.style.bold -= 1;
                self.flush();
            }
            "dd" => {
                self.flush();
                self.indent += 4;
                self.walk_children(node, d);
                self.flush();
                self.indent -= 4;
            }
            "tr" => {
                self.flush();
                self.walk_children(node, d);
                self.flush();
            }
            "td" | "th" => {
                // Cells of one row sit on one line, divided by a bar.
                if self.line_w > self.quote * 2 + self.indent {
                    self.space = true;
                    self.style.dim += 1;
                    self.word("\u{2502}");
                    self.style.dim -= 1;
                    self.space = true;
                }
                if name == "th" {
                    self.style.bold += 1;
                }
                self.walk_children(node, d);
                if name == "th" {
                    self.style.bold -= 1;
                }
            }
            "blockquote" => {
                self.blank();
                self.quote += 1;
                self.walk_children(node, d);
                self.flush();
                self.quote -= 1;
                self.blank();
            }
            "ul" | "ol" => {
                self.blank();
                let start = if name == "ol" {
                    Some(
                        el.attr("start")
                            .and_then(|s| s.trim().parse().ok())
                            .unwrap_or(1),
                    )
                } else {
                    None
                };
                self.lists.push(start);
                self.indent += 4;
                self.walk_children(node, d);
                self.flush();
                self.indent -= 4;
                self.lists.pop();
                self.blank();
            }
            "li" => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "\u{2022} ".to_owned(),
                };
                self.bullet = Some(marker);
                self.walk_children(node, d);
                self.flush();
                self.bullet = None;
            }
            "pre" => {
                self.blank();
                self.style.dim += 1;
                let text: String = node
                    .descendants()
                    .filter_map(|n| match n.value() {
                        Node::Text(t) => Some(&**t),
                        _ => None,
                    })
                    .collect();
                self.pre_text(&text);
                self.style.dim -= 1;
                self.blank();
            }
            "a" => {
                let n = el.attr("href").and_then(|h| self.link_number(h));
                if n.is_some() {
                    self.style.underline += 1;
                }
                self.walk_children(node, d);
                if let Some(n) = n {
                    self.style.underline -= 1;
                    self.style.dim += 1;
                    self.space = false;
                    self.word(&format!("[{n}]"));
                    self.style.dim -= 1;
                    self.space = true;
                }
            }
            "img" => {
                let alt = clean(el.attr("alt").unwrap_or("").trim());
                let url = el
                    .attr("src")
                    .and_then(|s| self.base.join(s.trim()).ok())
                    .filter(|u| matches!(u.scheme(), "http" | "https"));
                match url {
                    Some(url) if self.page.images.len() < MAX_REFS => {
                        self.page.images.push(ImageRef {
                            url,
                            alt: alt.clone(),
                        });
                        let n = self.page.images.len();
                        self.style.dim += 1;
                        let label = if alt.is_empty() {
                            format!("[image {n}]")
                        } else {
                            format!("[image {n}: {alt}]")
                        };
                        self.text(&format!(" {label} "));
                        self.style.dim -= 1;
                    }
                    _ if !alt.is_empty() => self.text(&format!(" [{alt}] ")),
                    _ => {}
                }
            }
            "button" => {
                self.text(" [");
                self.space = false;
                self.walk_children(node, d);
                self.space = false;
                self.text("] ");
            }
            "strong" | "b" => {
                self.style.bold += 1;
                self.walk_children(node, d);
                self.style.bold -= 1;
            }
            "em" | "i" | "cite" | "var" | "dfn" => {
                self.style.italic += 1;
                self.walk_children(node, d);
                self.style.italic -= 1;
            }
            "u" | "ins" => {
                self.style.underline += 1;
                self.walk_children(node, d);
                self.style.underline -= 1;
            }
            "code" | "kbd" | "samp" | "tt" => {
                self.style.dim += 1;
                self.walk_children(node, d);
                self.style.dim -= 1;
            }
            _ => self.walk_children(node, d),
        }
    }
}

/// The text of the first `<title>`.
fn title_of(doc: &Html) -> String {
    for n in doc.tree.nodes() {
        if let Node::Element(el) = n.value() {
            if el.name() == "title" {
                let t: String = n
                    .descendants()
                    .filter_map(|c| match c.value() {
                        Node::Text(t) => Some(&**t),
                        _ => None,
                    })
                    .collect();
                return clean(&t).split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
    }
    String::new()
}

/// Turn an HTML document into lines of text at most `width` columns wide. `base` resolves relative links.
pub fn render(html: &str, base: &Url, width: usize, color: bool) -> Page {
    let doc = Html::parse_document(html);
    let mut r = Renderer::new(base, width, color);
    r.walk(doc.tree.root(), 0);
    r.flush();
    let mut page = r.page;
    page.title = title_of(&doc);
    while page.lines.last().is_some_and(String::is_empty) {
        page.lines.pop();
    }
    page
}

/// Plain text as a page (`text/plain` answers): wrapped by hard cuts only, nothing numbered.
pub fn render_plain(text: &str, width: usize) -> Page {
    let base = Url::parse("about:blank").expect("constant address is valid");
    let mut r = Renderer::new(&base, width, false);
    r.pre_text(text);
    r.flush();
    Page {
        lines: r.page.lines,
        ..Page::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com/dir/page.html").expect("url")
    }

    fn plain(html: &str, width: usize) -> Page {
        render(html, &base(), width, false)
    }

    #[test]
    fn paragraphs_wrap_and_are_separated() {
        let p = plain("<p>one two three four five six</p><p>seven</p>", 20);
        assert_eq!(p.lines, ["one two three four", "five six", "", "seven"]);
    }

    #[test]
    fn links_are_numbered_and_resolved_once_per_target() {
        let p = plain(
            r##"<a href="/a">first</a> <a href="b.html">second</a> <a href="/a">again</a> <a href="#top">skip</a>
               <a href="mailto:x@y.z">mail</a> <a href="javascript:alert(1)">js</a>"##,
            80,
        );
        assert_eq!(p.lines, ["first[1] second[2] again[1] skip mail js"]);
        assert_eq!(p.links[0].as_str(), "https://example.com/a");
        assert_eq!(p.links[1].as_str(), "https://example.com/dir/b.html");
        assert_eq!(p.links.len(), 2);
    }

    #[test]
    fn scripts_styles_and_hidden_things_are_not_shown() {
        let p = plain(
            r#"<script>alert(1)</script><style>p{}</style><p hidden>no</p><div style="display: none">no</div>
               <noscript>no</noscript><p>yes</p>"#,
            80,
        );
        assert_eq!(p.lines, ["yes"]);
    }

    #[test]
    fn escape_sequences_and_overrides_never_get_through() {
        let p = plain(
            "<p>a\u{1b}]52;c;ZXZpbA==\u{7}b \u{202e}evil\u{200b}</p><pre>x\u{1b}[31my</pre>",
            80,
        );
        let all = p.lines.join("\n");
        assert!(!all.contains('\u{1b}') && !all.contains('\u{7}'));
        assert!(!all.contains('\u{202e}') && !all.contains('\u{200b}'));
        assert!(all.contains("a]52;c;ZXZpbA==b") && all.contains("x[31my"));
        // The title is page text too.
        let t = plain("<title>t\u{1b}[2Jx</title>", 80).title;
        assert_eq!(t, "t[2Jx");
    }

    #[test]
    fn lists_quotes_and_rules() {
        let p = plain(
            "<ul><li>a</li><li>b</li></ul><ol start=3><li>c</li></ol><blockquote>q</blockquote>",
            40,
        );
        assert_eq!(
            p.lines,
            [
                "  \u{2022} a",
                "  \u{2022} b",
                "",
                " 3. c",
                "",
                "\u{2502} q"
            ]
        );
    }

    #[test]
    fn table_rows_stay_on_one_line() {
        let p = plain(
            "<table><tr><th>k</th><th>v</th></tr><tr><td>a</td><td>b</td></tr></table>",
            40,
        );
        assert_eq!(p.lines, ["k \u{2502} v", "a \u{2502} b"]);
    }

    #[test]
    fn preformatted_text_keeps_its_lines_and_spaces() {
        let p = plain("<pre>\nfn main() {\n    run();\n}\n</pre>", 40);
        assert_eq!(p.lines, ["fn main() {", "    run();", "}"]);
    }

    #[test]
    fn images_are_listed() {
        let p = plain(
            r#"<img src="/i.png" alt="logo"><img src="data:image/png;base64,AAAA" alt="inline">"#,
            80,
        );
        assert_eq!(p.images.len(), 1);
        assert_eq!(p.images[0].url.as_str(), "https://example.com/i.png");
        assert!(p.lines[0].contains("[image 1: logo]") && p.lines[0].contains("[inline]"));
    }

    #[test]
    fn long_words_are_cut_and_depth_is_bounded() {
        let p = plain(&format!("<p>{}</p>", "x".repeat(25)), 20);
        assert_eq!(p.lines, ["x".repeat(20), "x".repeat(5)]);
        let deep = format!("{}deep{}", "<div>".repeat(5000), "</div>".repeat(5000));
        let p = plain(&deep, 20); // must not overflow the stack
        assert!(p.lines.len() <= 1);
    }

    #[test]
    fn colour_is_only_added_when_asked() {
        let on = render("<b>x</b>", &base(), 40, true);
        assert_eq!(on.lines, ["\x1b[1mx\x1b[0m"]);
        assert_eq!(plain("<b>x</b>", 40).lines, ["x"]);
    }

    #[test]
    fn the_title_is_found() {
        assert_eq!(plain("<title> A  b </title><p>x</p>", 40).title, "A b");
    }
}
