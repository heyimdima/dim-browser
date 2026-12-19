//! Command palette model: given what was typed, rank tabs, commands, history
//! and a direct "go to / search" action. Pure Rust, no UI.

use crate::{
    commands::{Command, PaletteMode},
    fuzzy::Query,
    omnibox::{self, Input},
    store::{Bookmark, Visit},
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
    /// A bookmarked page (shown with ★).
    pub starred: bool,
}

impl Item {
    pub fn icon(&self) -> &'static str {
        match self.action {
            _ if self.starred => "★",
            Action::Command(_) => "›",
            Action::SwitchTab(_) => "⇥",
            Action::Open(_) => "↗",
            Action::Reveal(_) => "↓",
            Action::CancelDownload(_) => "×",
        }
    }

    /// One palette row for a monospace font `cols` wide:
    /// "› Title ........................ detail"
    pub fn label(&self, cols: usize) -> String {
        let icon = self.icon();
        let detail = truncate(&self.detail, (cols / 2).saturating_sub(4));
        let room = cols.saturating_sub(4 + detail.chars().count() + 2);
        let title = truncate(&self.title, room.max(8));
        if detail.is_empty() {
            return format!("{icon}  {title}");
        }
        let pad = cols.saturating_sub(3 + title.chars().count() + detail.chars().count()).max(2);
        format!("{icon}  {title}{}{detail}", " ".repeat(pad))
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
    pub bookmarks: &'a [Bookmark],
    /// (file name, full path) of finished downloads, newest first.
    pub downloads: &'a [(String, String)],
    /// (label, key) of downloads still running.
    pub active_downloads: &'a [(String, usize)],
}

pub fn build(mode: PaletteMode, text: &str, src: &Sources, limit: usize, now: u64) -> Vec<Item> {
    let Sources { tabs, history, bookmarks, downloads, active_downloads } = *src;
    if mode == PaletteMode::Find {
        return Vec::new();
    }
    let query = Query::new(text);
    let mut scored: Vec<(f64, Item)> = Vec::new();

    // A typed URL or search is always the first suggestion in URL modes.
    let direct = (!text.trim().is_empty()).then(|| {
        let input = omnibox::classify(text);
        let title = match &input {
            Input::Url(u) => format!("Go to {}", omnibox::display_url(u)),
            Input::Search(q) => format!("Search {} for “{q}”", omnibox::search_name()),
        };
        Item {
            action: Action::Open(input.to_url()),
            title,
            detail: String::new(),
            starred: false,
        }
    });
    let direct_first = matches!(mode, PaletteMode::Navigate | PaletteMode::NewTab)
        || direct
            .as_ref()
            .is_some_and(|d| d.title.starts_with("Go to"));

    if mode == PaletteMode::All {
        for t in tabs {
            let hay = format!("{} {}", t.title, t.url);
            if let Some(s) = query.score(&hay) {
                scored.push((
                    s as f64 + 40.0,
                    Item {
                        action: Action::SwitchTab(t.id),
                        title: if t.title.is_empty() { "Untitled".into() } else { t.title.into() },
                        detail: omnibox::display_url(t.url),
                        starred: false,
                    },
                ));
            }
        }
        for (cmd, title, keys) in Command::LISTED {
            if let Some(s) = query.score(title) {
                let bonus = if query.is_empty() { 0.0 } else { 30.0 };
                scored.push((
                    s as f64 + bonus,
                    Item {
                        action: Action::Command(*cmd),
                        title: (*title).into(),
                        detail: (*keys).into(),
                        starred: false,
                    },
                ));
            }
        }
    }

    if !query.is_empty() || mode != PaletteMode::All {
        // An open tab beats a history entry for the same page.
        let open: std::collections::HashSet<&str> = if mode == PaletteMode::All {
            tabs.iter().map(|t| t.url).collect()
        } else {
            Default::default()
        };
        for v in history.iter().filter(|v| !open.contains(v.url.as_str())) {
            let hay = format!("{} {}", v.title, omnibox::display_url(&v.url));
            if let Some(s) = query.score(&hay) {
                scored.push((
                    s as f64 + v.rank(now).ln() * 6.0,
                    Item {
                        action: Action::Open(v.url.clone()),
                        title: if v.title.is_empty() {
                            omnibox::display_url(&v.url)
                        } else {
                            v.title.clone()
                        },
                        detail: omnibox::display_url(&v.url),
                        starred: false,
                    },
                ));
            }
        }
        // Bookmarks outrank plain history.
        for b in bookmarks.iter().filter(|b| !open.contains(b.url.as_str())) {
            let hay = format!("{} {}", b.title, omnibox::display_url(&b.url));
            if let Some(s) = query.score(&hay) {
                scored.push((
                    s as f64 + 28.0,
                    Item {
                        action: Action::Open(b.url.clone()),
                        title: if b.title.is_empty() { omnibox::display_url(&b.url) } else { b.title.clone() },
                        detail: omnibox::display_url(&b.url),
                        starred: true,
                    },
                ));
            }
        }
    }
    // Running downloads lead the list, so cancelling one is a keystroke away.
    if mode == PaletteMode::All {
        for (label, key) in active_downloads {
            let title = format!("Cancel Download: {label}");
            let score = if query.is_empty() { Some(0) } else { query.score(&title) };
            if let Some(s) = score {
                scored.push((
                    s as f64 + 5000.0,
                    Item { action: Action::CancelDownload(*key), title, detail: String::new(), starred: false },
                ));
            }
        }
    }
    if mode == PaletteMode::All && !query.is_empty() {
        for (name, path) in downloads {
            if let Some(s) = query.score(&format!("{name} download")) {
                scored.push((
                    s as f64 + 10.0,
                    Item {
                        action: Action::Reveal(path.clone()),
                        title: name.clone(),
                        detail: "show in Finder".into(),
                        starred: false,
                    },
                ));
            }
        }
    }

    // Stable: ties keep insertion order (tabs, commands, history).
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<Item> = Vec::with_capacity(limit);
    if let Some(d) = direct.clone().filter(|_| direct_first) {
        out.push(d);
    }
    for (_, item) in scored {
        if out.len() >= limit {
            break;
        }
        if let Action::Open(u) = &item.action {
            if out.iter().any(|o| o.action == Action::Open(u.clone())) {
                continue;
            }
        }
        out.push(item);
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
    fn bookmarks_outrank_history_and_are_starred() {
        let h = vec![Visit { url: "https://docs.rs/".into(), title: "Docs.rs".into(), visits: 1, last: 0 }];
        let b = vec![Bookmark { url: "https://docs.rs/".into(), title: "Docs.rs".into() }];
        let s = Sources { history: &h, bookmarks: &b, ..Default::default() };
        let items = build(PaletteMode::All, "docs", &s, 9, 0);
        let hits: Vec<_> = items.iter().filter(|i| i.title == "Docs.rs").collect();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].starred);
    }

    #[test]
    fn all_mode_finds_commands_and_tabs() {
        let tabs = [TabInfo { id: 7, title: "Zed — The editor", url: "https://zed.dev/" }];
        let items = build(PaletteMode::All, "reload", &src(&tabs, &[]), 9, 0);
        assert_eq!(items[0].action, Action::Command(Command::Reload));
        // Search fallback is still reachable.
        assert!(matches!(items.last().unwrap().action, Action::Open(_)));
        // Rows are padded so details line up on the right.
        assert_eq!(items[0].label(40).chars().count(), 40);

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
}
