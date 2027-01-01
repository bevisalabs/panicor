//! The full-screen frame of the wizard and the tuning screen (PLAN.md C39; design:
//! https://claude.ai/artifact/GEzJ7vwsj8Q5JAm6d7LKCa): a header, a progress rail on the left,
//! the page on the right (grouped rows with dot leaders and the recommendation mark), a details
//! box for the row under the cursor, and the keys in the footer.
//!
//! Lines are built from styled spans and measured by their visible text, so colours never
//! break the layout; without colour (`NO_COLOR`, tests) the same frame is plain text.

use super::term;

/// ANSI styles (SGR parameters) of the design's palette (256 colours).
pub mod style {
    pub const PLAIN: &str = "";
    pub const BOLD: &str = "1";
    pub const TITLE: &str = "1;38;5;255";
    pub const DIM: &str = "38;5;244";
    pub const FAINT: &str = "38;5;240";
    pub const ACCENT: &str = "38;5;117";
    pub const ACCENT_BOLD: &str = "1;38;5;117";
    pub const OK: &str = "38;5;114";
    pub const WARN: &str = "38;5;179";
    pub const BAD: &str = "38;5;203";
    pub const BAR: &str = "48;5;235";
    pub const FOCUS: &str = "48;5;236";
    pub const KEY: &str = "48;5;239;38;5;255";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub style: &'static str,
    pub text: String,
}

pub fn sp(style: &'static str, text: impl Into<String>) -> Span {
    Span { style, text: text.into() }
}

pub type Line = Vec<Span>;

pub fn plain(text: impl Into<String>) -> Line {
    vec![sp(style::PLAIN, text)]
}

pub fn width(l: &[Span]) -> usize {
    l.iter().map(|s| term::width(&s.text)).sum()
}

/// Cut or pad to exactly `w` visible columns.
pub fn fit(l: &[Span], w: usize) -> Line {
    let mut out = Vec::new();
    let mut left = w;
    for s in l {
        if left == 0 {
            break;
        }
        let t: String = s.text.chars().filter(|c| !c.is_control()).take(left).collect();
        left -= term::width(&t);
        out.push(Span { style: s.style, text: t });
    }
    if left > 0 {
        out.push(sp(style::PLAIN, " ".repeat(left)));
    }
    out
}

/// The line as terminal text; `bg` (a background style) is laid under every span.
pub fn paint(l: &[Span], color: bool, bg: &str) -> String {
    if !color {
        return l.iter().map(|s| s.text.as_str()).collect();
    }
    let mut out = String::new();
    for s in l {
        let st = match (s.style.is_empty(), bg.is_empty()) {
            (true, true) => String::new(),
            (true, false) => bg.to_string(),
            (false, true) => s.style.to_string(),
            (false, false) => format!("{bg};{}", s.style),
        };
        if st.is_empty() {
            out += &s.text;
        } else {
            out += &format!("\x1b[{st}m{}\x1b[0m", s.text);
        }
    }
    out
}

/// One row of a page: glyph, label, a dot leader, the value, and a mark (the recommendation)
/// right-aligned in `mark_w` columns.
pub fn leader(glyph: Option<Span>, label: &str, value: Line, mark: Option<Span>, w: usize, mark_w: usize) -> Line {
    let mut l = Vec::new();
    if let Some(g) = glyph {
        l.push(g);
        l.push(sp(style::PLAIN, " "));
    }
    l.push(sp(style::PLAIN, label));
    let mark = mark.unwrap_or_else(|| sp(style::PLAIN, ""));
    let mark_w = mark_w.max(term::width(&mark.text));
    let used = width(&l) + width(&value) + mark_w + 2;
    let dots = w.saturating_sub(used);
    if dots >= 3 {
        l.push(sp(style::PLAIN, " "));
        l.push(sp(style::FAINT, "·".repeat(dots - 2)));
        l.push(sp(style::PLAIN, " "));
    } else {
        l.push(sp(style::PLAIN, " "));
    }
    l.extend(value);
    let pad = w.saturating_sub(width(&l) + term::width(&mark.text));
    l.push(sp(style::PLAIN, " ".repeat(pad)));
    l.push(mark);
    fit(&l, w)
}

/// Wrap a line to `w` columns: a line of a label span and a text span (the details box)
/// continues indented under its text; other lines wrap their last span.
pub fn wrap_line(l: &[Span], w: usize) -> Vec<Line> {
    if width(l) <= w || l.is_empty() || w < 20 {
        return vec![l.to_vec()];
    }
    let head: Line = l[..l.len() - 1].to_vec();
    let last = &l[l.len() - 1];
    let indent = width(&head);
    if indent + 10 > w {
        return vec![l.to_vec()];
    }
    let parts = term::wrap(&last.text, w - indent);
    parts
        .into_iter()
        .enumerate()
        .map(|(k, p)| {
            let mut o = if k == 0 { head.clone() } else { vec![sp(style::PLAIN, " ".repeat(indent))] };
            o.push(Span { style: last.style, text: p });
            o
        })
        .collect()
}

/// A section heading ("WHAT IT OFFERS").
pub fn heading(t: &str) -> Line {
    vec![sp(style::DIM, t.to_uppercase())]
}

#[derive(Debug, Clone, Default)]
pub struct RailItem {
    pub title: String,
    pub done: bool,
    pub current: bool,
    /// Right-aligned after the title (the Overview's count of open steps).
    pub badge: Option<Span>,
}

/// One content line, possibly highlighted (the row under the cursor).
#[derive(Debug, Clone)]
pub struct Row {
    pub line: Line,
    pub focus: bool,
}

pub fn row(line: Line) -> Row {
    Row { line, focus: false }
}

pub struct Frame<'a> {
    /// Left part of the header ("panicor setup").
    pub title: &'a str,
    /// After the title, dim ("nagini-arch").
    pub host: &'a str,
    /// Right part of the header ("Standard · laptop · page 1 of 7").
    pub right: String,
    pub rail: Vec<RailItem>,
    pub rail_note: String,
    /// Page title and subtitle.
    pub heading: String,
    pub subtitle: String,
    pub content: Vec<Row>,
    /// The details box (title, then lines); empty: none.
    pub details: Vec<Line>,
    /// A one-line message above the footer (results, warnings).
    pub message: Line,
    /// Keys: (key, what).
    pub keys: Vec<(&'a str, &'a str)>,
    /// Keys on the right of the footer.
    pub keys_right: Vec<(&'a str, &'a str)>,
}

const RAIL_W: usize = 28;

/// Columns for a page's rows: the rail (from 90 columns, when there is one), the margins.
pub fn inner_width(w: usize, rail: bool) -> usize {
    let w = w.max(20);
    if w >= 90 && rail { w - RAIL_W - 1 - 4 } else { w - 4 }
}

/// Exactly `h` lines of exactly `w` visible columns.
pub fn render(f: &Frame, w: usize, h: usize, color: bool) -> Vec<String> {
    let w = w.max(20);
    let h = h.max(6);
    let mut out = Vec::with_capacity(h);
    // header
    let mut head = vec![sp(style::PLAIN, " "), sp(style::ACCENT_BOLD, f.title)];
    if !f.host.is_empty() {
        head.push(sp(style::FAINT, format!(" · {}", f.host)));
    }
    // too narrow: the right part keeps its end (the build), the title its start
    let room = w.saturating_sub(width(&head) + 3);
    let r: Vec<char> = format!("{} ", f.right).chars().collect();
    let right = sp(style::DIM, if r.len() > room { format!("…{}", r[r.len() + 1 - room.max(1)..].iter().collect::<String>()) } else { r.iter().collect() });
    let gap = w.saturating_sub(width(&head) + term::width(&right.text)).max(2);
    head.push(sp(style::PLAIN, " ".repeat(gap)));
    head.push(right);
    out.push(paint(&fit(&head, w), color, style::BAR));

    let body_h = h - 2;
    let rail = w >= 90 && !f.rail.is_empty();
    let cw = if rail { w - RAIL_W - 1 } else { w };
    let inner = inner_width(w, !f.rail.is_empty());
    // the page: heading, subtitle, content, then the details box at the bottom
    let mut page: Vec<(Line, bool)> = vec![(plain(""), false)];
    page.push((vec![sp(style::TITLE, f.heading.as_str())], false));
    if !f.subtitle.is_empty() {
        for l in term::wrap(&f.subtitle, inner) {
            page.push((vec![sp(style::DIM, l)], false));
        }
    }
    page.push((plain(""), false));
    let mut details: Vec<Line> = Vec::new();
    if !f.details.is_empty() {
        let bw = inner;
        details.push(vec![sp(style::FAINT, format!("┌{}┐", "─".repeat(bw.saturating_sub(2))))]);
        let tw = bw.saturating_sub(4);
        for (k, d) in f.details.iter().enumerate() {
            let text = if k == 0 { d.iter().map(|s| sp(style::TITLE, s.text.clone())).collect::<Line>() } else { d.clone() };
            for t in wrap_line(&text, tw) {
                let mut l = vec![sp(style::FAINT, "│ ")];
                l.extend(fit(&t, tw));
                l.push(sp(style::FAINT, " │"));
                details.push(l);
            }
        }
        // at most two fifths of the body: the rows above stay visible
        let cap = (body_h * 2 / 5).max(5);
        if details.len() + 1 > cap {
            details.truncate(cap - 1);
            let mut l = vec![sp(style::FAINT, "│ ")];
            l.extend(fit(&[sp(style::FAINT, "…")], tw));
            l.push(sp(style::FAINT, " │"));
            details.push(l);
        }
        details.push(vec![sp(style::FAINT, format!("└{}┘", "─".repeat(bw.saturating_sub(2))))]);
    }
    let msg_lines = usize::from(!f.message.is_empty());
    let room = body_h.saturating_sub(page.len() + details.len() + msg_lines);
    // keep the focused row visible
    let focus = f.content.iter().position(|r| r.focus).unwrap_or(0);
    let start = if f.content.len() <= room { 0 } else { focus.saturating_sub(room.saturating_sub(3)).min(f.content.len() - room) };
    for r in f.content.iter().skip(start).take(room) {
        page.push((r.line.clone(), r.focus));
    }
    while page.len() + details.len() + msg_lines < body_h {
        page.push((plain(""), false));
    }
    for d in details {
        page.push((d, false));
    }
    if msg_lines == 1 {
        page.push((f.message.clone(), false));
    }
    page.truncate(body_h);

    // the rail
    let mut rl: Vec<Line> = vec![plain("")];
    for it in &f.rail {
        let (g, gs) = if it.current { ("▸", style::ACCENT) } else if it.done { ("✓", style::OK) } else { ("○", style::FAINT) };
        let ts = if it.current { style::TITLE } else { style::DIM };
        let mut l = vec![sp(style::PLAIN, "  "), sp(gs, g), sp(style::PLAIN, " "), sp(ts, it.title.as_str())];
        if let Some(b) = &it.badge {
            let pad = (RAIL_W - 2).saturating_sub(width(&l) + term::width(&b.text));
            l.push(sp(style::PLAIN, " ".repeat(pad.max(1))));
            l.push(b.clone());
        }
        rl.push(l);
    }
    let note = term::wrap(&f.rail_note, RAIL_W - 4);
    let note_at = body_h.saturating_sub(note.len() + 1);
    while rl.len() < note_at {
        rl.push(plain(""));
    }
    for n in note {
        rl.push(vec![sp(style::PLAIN, "  "), sp(style::FAINT, n)]);
    }

    for (k, (l, focus)) in page.iter().enumerate() {
        let mut line = String::new();
        if rail {
            let r = rl.get(k).cloned().unwrap_or_default();
            let current = f.rail.iter().position(|i| i.current).map(|p| p + 1) == Some(k);
            line += &paint(&fit(&r, RAIL_W), color, if current { style::FOCUS } else { "" });
            line += &paint(&[sp(style::FAINT, "│")], color, "");
        }
        let body = fit(l, inner);
        let lead = if *focus { vec![sp(style::ACCENT, "▌"), sp(style::PLAIN, " ")] } else { vec![sp(style::PLAIN, "  ")] };
        let mut full = lead;
        full.extend(body);
        full.push(sp(style::PLAIN, "  "));
        line += &paint(&fit(&full, cw), color, if *focus { style::FOCUS } else { "" });
        out.push(line);
    }
    // footer
    let mut foot = vec![sp(style::PLAIN, " ")];
    for (k, what) in &f.keys {
        foot.push(sp(style::KEY, format!(" {k} ")));
        foot.push(sp(style::DIM, format!(" {what}  ")));
    }
    let mut right: Line = Vec::new();
    for (k, what) in &f.keys_right {
        right.push(sp(style::KEY, format!(" {k} ")));
        right.push(sp(style::DIM, format!(" {what} ")));
    }
    if width(&foot) + width(&right) > w {
        right.clear();
    }
    let gap = w.saturating_sub(width(&foot) + width(&right));
    foot.push(sp(style::PLAIN, " ".repeat(gap)));
    foot.extend(right);
    out.push(paint(&fit(&foot, w), color, style::BAR));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaders_fill_the_width_and_frames_fit() {
        let l = leader(Some(sp(style::OK, "✓")), "Secure Boot", plain("on"), Some(sp(style::OK, "✓")), 40, 6);
        assert_eq!(width(&l), 40);
        let t: String = l.iter().map(|s| s.text.as_str()).collect();
        assert!(t.starts_with("✓ Secure Boot ··") && t.contains("· on") && t.ends_with('✓'), "{t:?}");
        let f = Frame {
            title: "panicor setup",
            host: "test",
            right: "Standard · laptop · page 1 of 7".into(),
            rail: vec![RailItem { title: "1 This machine".into(), current: true, ..Default::default() }, RailItem { title: "2 Identity".into(), badge: Some(sp(style::WARN, "3")), ..Default::default() }],
            rail_note: "a note".into(),
            heading: "This machine".into(),
            subtitle: "What it offers.".into(),
            content: (0..40).map(|i| Row { line: plain(format!("row {i}")), focus: i == 30 }).collect(),
            details: vec![plain("Details"), plain("one line")],
            message: plain("a message"),
            keys: vec![("↑↓", "move"), ("Enter", "next page")],
            keys_right: vec![("x", "Expert")],
        };
        for (w, h) in [(120, 40), (80, 24), (60, 16)] {
            for color in [false, true] {
                let s = render(&f, w, h, color);
                assert_eq!(s.len(), h, "{w}x{h}");
                if !color {
                    for l in &s {
                        assert_eq!(term::width(l), w, "{w}x{h}: {l:?}");
                    }
                    let all = s.join("\n");
                    assert!(all.contains("row 30") && all.contains("Details") && all.contains("Enter"), "{all}");
                }
            }
        }
        let wide = render(&f, 120, 40, false).join("\n");
        assert!(wide.contains("▸ 1 This machine") && wide.contains("○ 2 Identity") && wide.contains("3  │"), "{wide}");
    }
}
