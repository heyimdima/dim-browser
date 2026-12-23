//! Command palette model: given what was typed, rank tabs, commands, history
//! and a direct "go to / search" action. Pure Rust, no UI.

use crate::{
    commands::{Command, PaletteMode},
    fuzzy::Query,
    omnibox::{self, Input},
    store::Visit,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Command(Command),
    SwitchTab(u32),
    Open(String),
    /// Show a downloaded file in Finder.
    Reveal(String),
    /// Stop a download that is still running (its key).
    CancelDownload(usize),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub action: Action,
    pub title: String,
    pub detail: String,
}

impl Item {
    pub fn icon(&self) -> &'static str {
        match self.action {
            Action::Command(_) => "›",
            Action::SwitchTab(_) => "⇥",
            Action::Open(_) => "↗",
            Action::Reveal(_) => "↓",
            Action::CancelDownload(_) => "×",
        }
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

pub struct TabInfo<'a> {
    pub id: u32,
    pub title: &'a str,
    pub url: &'a str,
}

/// Everything the palette can suggest from.
#[derive(Default)]
pub struct Sources<'a> {
    pub tabs: &'a [TabInfo<'a>],
    pub history: &'a [Visit],
    /// (file name, full path) of finished downloads, newest first.
    pub downloads: &'a [(String, String)],
    /// (label, key) of downloads still running.
    pub active_downloads: &'a [(String, usize)],
}

/// Something that matched. Its row is only written once it made the list:
/// a letter or two match most of a long history.
enum Found<'a> {
    Tab(&'a TabInfo<'a>),
    Command(&'static (Command, &'static str, &'static str)),
    Visit(&'a Visit),
    Running(&'a (String, usize)),
    Download(&'a (String, String)),
}

impl Found<'_> {
    fn item(&self) -> Item {
        match self {
            Found::Tab(t) => Item {
                action: Action::SwitchTab(t.id),
                title: if t.title.is_empty() { "Untitled".into() } else { t.title.into() },
                detail: omnibox::display_url(t.url),
            },
            Found::Command((cmd, title, keys)) => Item { action: Action::Command(*cmd), title: (*title).into(), detail: (*keys).into() },
            Found::Visit(v) => Item {
                action: Action::Open(v.url.clone()),
                title: if v.title.is_empty() { omnibox::display_url(&v.url) } else { v.title.clone() },
                detail: omnibox::display_url(&v.url),
            },
            Found::Running((label, key)) => Item { action: Action::CancelDownload(*key), title: cancel_title(label), detail: String::new() },
            Found::Download((name, path)) => Item { action: Action::Reveal(path.clone()), title: name.clone(), detail: "show in Finder".into() },
        }
    }
}

fn cancel_title(label: &str) -> String {
    format!("Cancel Download: {label}")
}

pub fn build(mode: PaletteMode, text: &str, src: &Sources, limit: usize, now: u64) -> Vec<Item> {
    let Sources { tabs, history, downloads, active_downloads } = *src;
    if mode == PaletteMode::Find {
        return Vec::new();
    }
    let query = Query::new(text);
    let mut scored: Vec<(f64, Found)> = Vec::new();

    // A typed URL or search is always the first suggestion in URL modes.
    let direct = (!text.trim().is_empty()).then(|| {
        let input = omnibox::classify(text);
        let title = match &input {
            Input::Url(u) => format!("Go to {}", omnibox::display_url(u)),
            Input::Search(q) => format!("Search {} for “{q}”", omnibox::search_name()),
        };
        Item { action: Action::Open(input.to_url()), title, detail: String::new() }
    });
    let direct_first = matches!(mode, PaletteMode::Navigate | PaletteMode::NewTab) || direct.as_ref().is_some_and(|d| d.title.starts_with("Go to"));

    // (To put beside the page: open tabs, then pages known from before.)
    if matches!(mode, PaletteMode::All | PaletteMode::Split) {
        let first = if mode == PaletteMode::Split && query.is_empty() { 1000.0 } else { 40.0 };
        scored.extend(tabs.iter().filter_map(|t| Some((query.score_two(t.title, t.url)? as f64 + first, Found::Tab(t)))));
    }
    if mode == PaletteMode::All {
        let bonus = if query.is_empty() { 0.0 } else { 30.0 };
        scored.extend(Command::LISTED.iter().filter_map(|c| Some((query.score(c.1)? as f64 + bonus, Found::Command(c)))));
    }
    if !query.is_empty() || mode != PaletteMode::All {
        // An open tab beats a history entry for the same page.
        let open: std::collections::HashSet<&str> = if matches!(mode, PaletteMode::All | PaletteMode::Split) { tabs.iter().map(|t| t.url).collect() } else { Default::default() };
        scored.extend(history.iter().filter_map(|v| {
            let s = query.score_two(&v.title, omnibox::short_url(&v.url))?;
            (!open.contains(v.url.as_str())).then(|| (s as f64 + v.rank(now).ln() * 6.0, Found::Visit(v)))
        }));
    }
    if mode == PaletteMode::All {
        // Running downloads lead the list, so cancelling one is a keystroke away.
        scored.extend(active_downloads.iter().filter_map(|d| Some((query.score(&cancel_title(&d.0))? as f64 + 5000.0, Found::Running(d)))));
        if !query.is_empty() {
            scored.extend(downloads.iter().filter_map(|d| Some((query.score_two(&d.0, "download")? as f64 + 10.0, Found::Download(d)))));
        }
    }

    // Only the best few are needed, in order; ties keep the order above
    // (tabs, commands, history). One more than fit, as a page that is also
    // the direct suggestion drops out.
    let mut order: Vec<usize> = (0..scored.len()).collect();
    let best = |a: &usize, b: &usize| scored[*b].0.total_cmp(&scored[*a].0).then(a.cmp(b));
    if order.len() > limit + 1 {
        order.select_nth_unstable_by(limit, best);
        order.truncate(limit + 1);
    }
    order.sort_unstable_by(best);
    let mut out: Vec<Item> = Vec::with_capacity(limit + 1);
    if let Some(d) = direct.clone().filter(|_| direct_first) {
        out.push(d);
    }
    for item in order.iter().map(|&i| scored[i].1.item()) {
        if out.len() >= limit {
            break;
        }
        if !out.iter().any(|o| matches!(o.action, Action::Open(_)) && o.action == item.action) {
            out.push(item);
        }
    }
    if let Some(d) = direct.filter(|_| !direct_first) {
        // Searches go last in ⌘K so commands/tabs win, but must stay reachable.
        if out.len() >= limit {
            out.pop();
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src<'a>(tabs: &'a [TabInfo<'a>], history: &'a [Visit]) -> Sources<'a> {
        Sources { tabs, history, ..Default::default() }
    }

    #[test]
    fn all_mode_finds_commands_and_tabs() {
        let tabs = [TabInfo { id: 7, title: "Zed — The editor", url: "https://zed.dev/" }];
        let items = build(PaletteMode::All, "reload", &src(&tabs, &[]), 9, 0);
        assert_eq!(items[0].action, Action::Command(Command::Reload));
        // Search fallback is still reachable.
        assert!(matches!(items.last().unwrap().action, Action::Open(_)));

        let items = build(PaletteMode::All, "zed", &src(&tabs, &[]), 9, 0);
        assert_eq!(items[0].action, Action::SwitchTab(7));
    }

    #[test]
    fn open_tab_hides_duplicate_history() {
        let tabs = [TabInfo { id: 1, title: "GitHub", url: "https://github.com/" }];
        let h = vec![Visit { url: "https://github.com/".into(), title: "GitHub".into(), visits: 9, last: 0 }];
        let items = build(PaletteMode::All, "github", &src(&tabs, &h), 9, 0);
        assert_eq!(items.iter().filter(|i| i.title == "GitHub").count(), 1);
        assert_eq!(items[0].action, Action::SwitchTab(1));
    }

    #[test]
    fn beside_the_page_go_tabs_and_pages_but_no_commands() {
        let tabs = [TabInfo { id: 7, title: "Reload notes", url: "https://a.com/" }];
        let h = vec![Visit { url: "https://b.com/".into(), title: "B".into(), visits: 900, last: 0 }];
        let items = build(PaletteMode::Split, "", &src(&tabs, &h), 9, 0);
        assert_eq!(items.iter().map(|i| i.action.clone()).collect::<Vec<_>>(), [Action::SwitchTab(7), Action::Open("https://b.com/".into())]);
        let items = build(PaletteMode::Split, "reload", &src(&tabs, &h), 9, 0);
        assert_eq!(items[0].action, Action::SwitchTab(7));
        assert!(!items.iter().any(|i| matches!(i.action, Action::Command(_))));
        let items = build(PaletteMode::Split, "news.ycombinator.com", &src(&tabs, &h), 9, 0);
        assert_eq!(items[0].action, Action::Open("https://news.ycombinator.com".into()));
    }

    #[test]
    fn url_first_in_navigate_mode() {
        let items = build(PaletteMode::Navigate, "news.ycombinator.com", &Sources::default(), 9, 0);
        assert_eq!(items[0].action, Action::Open("https://news.ycombinator.com".into()));
    }

    #[test]
    fn history_is_deduped() {
        let h = vec![Visit { url: "https://a.com".into(), title: "A".into(), visits: 3, last: 0 }];
        let items = build(PaletteMode::NewTab, "a.com", &src(&[], &h), 9, 0);
        assert_eq!(items.len(), 1);
    }

    /// The best of a long history, best first, and the same as sorting it all.
    #[test]
    fn best_of_many() {
        let h: Vec<Visit> = (0..3000).map(|i| Visit { url: format!("https://site.com/{i}"), title: format!("Page {i}"), visits: i % 97 + 1, last: 0 }).collect();
        let items = build(PaletteMode::All, "page", &src(&[], &h), 9, 0);
        assert_eq!(items.len(), 9);
        // The most visited, the earliest first; then the web search.
        assert_eq!(items[0].title, "Page 96");
        assert_eq!(items[1].title, "Page 193");
        assert!(items[8].title.starts_with("Search"));
    }

    /// How long a key press takes: `cargo test --release -- --ignored --nocapture speed`
    #[test]
    #[ignore = "a measurement"]
    fn speed() {
        let h: Vec<Visit> = (0..20_000).map(|i| Visit { url: format!("https://site{}.example.com/some/path/{i}", i % 400), title: format!("Article {i} about browsers and speed"), visits: i % 9 + 1, last: 0 }).collect();
        for q in ["a", "article", "browsers spe", "qzx"] {
            let t = std::time::Instant::now();
            build(PaletteMode::All, q, &src(&[], &h), 9, 0);
            println!("{q:14} {:?}", t.elapsed());
        }
    }
}
