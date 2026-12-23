//! What is kept of a window between launches: its tabs, spaces and folders.

use super::*;
use std::path::Path;

/// `spaces.json`: a window's spaces and folders, and its tabs. Everything
/// about a tab is here, in one file, so it cannot come apart; `session.json`
/// has the addresses too, for the versions of Dim that look there.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct SpacesFile {
    pub(super) spaces: Vec<SpaceDef>,
    pub(super) active: usize,
    /// Which space each saved tab is in.
    pub(super) tab_spaces: Vec<usize>,
    /// Icon address of each saved tab, so a sleeping tab keeps its icon.
    pub(super) tab_icons: Vec<String>,
    pub(super) folders: Vec<FolderDef>,
    /// Folder id, kept address and its title of each saved tab.
    pub(super) tab_folders: Vec<Option<u32>>,
    pub(super) tab_homes: Vec<Option<String>>,
    pub(super) tab_home_titles: Vec<Option<String>>,
    /// A tab shown beside the one before it: how much of the width that has.
    pub(super) tab_beside: Vec<Option<f64>>,
    /// Missing in files from 0.6.9 and before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tab_urls: Option<Vec<String>>,
    pub(super) tab_titles: Vec<String>,
    pub(super) tab_active: usize,
}

/// One tab, as it is written down.
#[derive(Clone, Default, Debug, PartialEq)]
pub(super) struct KeptTab {
    pub(super) url: String,
    pub(super) title: String,
    pub(super) icon: String,
    pub(super) space: usize,
    pub(super) folder: Option<u32>,
    pub(super) home: Option<String>,
    pub(super) home_title: Option<String>,
    pub(super) beside: Option<f64>,
}

/// All that is kept of a window.
#[derive(Clone, Default)]
pub(super) struct Kept {
    pub(super) tabs: Vec<KeptTab>,
    pub(super) active: usize,
    pub(super) spaces: Vec<SpaceDef>,
    /// The space on show.
    pub(super) space: usize,
    pub(super) folders: Vec<FolderDef>,
    pub(super) bounds: Option<[i32; 4]>,
}

impl Kept {
    /// Whether this folder has a window in it.
    pub(super) fn is_in(dir: &Path) -> bool {
        dir.join("session.json").is_file() || dir.join("spaces.json").is_file()
    }

    pub(super) fn load(dir: &Path) -> Self {
        let session = store::load(&dir.join("session.json")).unwrap_or_default();
        Self::from_files(session, store::load(&dir.join("spaces.json")).unwrap_or_default())
    }

    /// Put together what the files say, with anything that does not fit
    /// (they can be edited, or come from another version) made to fit.
    fn from_files(session: Session, file: SpacesFile) -> Self {
        let mut spaces = file.spaces;
        if spaces.is_empty() {
            spaces.push(SpaceDef::home());
        }
        let last = spaces.len() - 1;
        let mut folders: Vec<FolderDef> = Vec::new();
        for mut f in file.folders {
            if !folders.iter().any(|g| g.id == f.id) {
                f.space = f.space.min(last);
                folders.push(f);
            }
        }
        let (urls, titles, active) = match file.tab_urls {
            Some(urls) => (urls, file.tab_titles, file.tab_active),
            None => (session.urls, session.titles, session.active),
        };
        let mut tabs: Vec<KeptTab> = urls
            .into_iter()
            .enumerate()
            .map(|(i, url)| {
                let space = file.tab_spaces.get(i).copied().unwrap_or(0).min(last);
                // A tab whose folder is in another space would not show at all.
                let folder = file.tab_folders.get(i).copied().flatten().filter(|id| folders.iter().any(|f| f.id == *id && f.space == space));
                let of_folder = |list: &[Option<String>]| folder.and(list.get(i).cloned().flatten());
                KeptTab {
                    url,
                    title: titles.get(i).cloned().unwrap_or_default(),
                    icon: file.tab_icons.get(i).cloned().unwrap_or_default(),
                    space,
                    folder,
                    home: of_folder(&file.tab_homes),
                    home_title: of_folder(&file.tab_home_titles),
                    beside: file.tab_beside.get(i).copied().flatten().filter(|share| (0.0..=1.0).contains(share)),
                }
            })
            .collect();
        for i in 0..tabs.len() {
            // Two at a time, and both in one place.
            let fits = i.checked_sub(1).map(|p| &tabs[p]).is_some_and(|p| p.beside.is_none() && (p.space, p.folder) == (tabs[i].space, tabs[i].folder));
            tabs[i].beside = tabs[i].beside.filter(|_| fits);
        }
        Self { active: active.min(tabs.len().saturating_sub(1)), tabs, space: file.active.min(last), spaces, folders, bounds: session.bounds }
    }

    /// Tabs without an address (start pages) are not worth keeping.
    fn without_blanks(mut self) -> Self {
        self.active = active_without_blanks(&self.tabs, self.active, self.space);
        for i in 1..self.tabs.len() {
            if self.tabs[i - 1].url.is_empty() {
                self.tabs[i].beside = None;
            }
        }
        self.tabs.retain(|t| !t.url.is_empty());
        self
    }

    fn into_files(self) -> (Session, SpacesFile) {
        let kept = self.without_blanks();
        let of = |get: fn(&KeptTab) -> String| -> Vec<String> { kept.tabs.iter().map(get).collect() };
        let (urls, titles) = (of(|t| t.url.clone()), of(|t| t.title.clone()));
        let file = SpacesFile {
            active: kept.space,
            tab_spaces: kept.tabs.iter().map(|t| t.space).collect(),
            tab_icons: of(|t| t.icon.clone()),
            tab_folders: kept.tabs.iter().map(|t| t.folder).collect(),
            tab_homes: kept.tabs.iter().map(|t| t.home.clone()).collect(),
            tab_home_titles: kept.tabs.iter().map(|t| t.home_title.clone()).collect(),
            tab_beside: kept.tabs.iter().map(|t| t.beside).collect(),
            tab_urls: Some(urls.clone()),
            tab_titles: titles.clone(),
            tab_active: kept.active,
            spaces: kept.spaces,
            folders: kept.folders,
        };
        (Session { urls, titles, active: kept.active, bounds: kept.bounds }, file)
    }

    fn save(self, dir: &Path) {
        let (session, spaces) = self.into_files();
        store::save(dir.join("spaces.json"), spaces);
        store::save(dir.join("session.json"), session);
    }

    /// The tab to open with: the one that was active, or when that was a
    /// blank one the first of its space. `None`: the space has none.
    pub(super) fn first_shown(&self) -> Option<usize> {
        let here = |i: &usize| self.tabs[*i].space == self.space;
        Some(self.active).filter(|&i| i < self.tabs.len()).filter(here).or_else(|| (0..self.tabs.len()).find(here))
    }

    /// Whether it has spaces, folders or ink: things made to last, which
    /// closing a window must not take away.
    pub(super) fn lasting(&self) -> bool {
        let home = SpaceDef::home();
        !self.folders.is_empty() || self.spaces.len() > 1 || self.spaces.iter().any(|s| s.ink.is_some() || s.name != home.name || s.color != home.color)
    }

    /// Nothing in it that a new window would not have.
    pub(super) fn blank(&self) -> bool {
        !self.lasting() && self.tabs.iter().all(|t| t.url.is_empty())
    }
}

/// Where the active tab ends up once the blank ones are left out. When it is
/// blank itself: its neighbour to the right in the space on show, else to
/// the left.
fn active_without_blanks(tabs: &[KeptTab], active: usize, space: usize) -> usize {
    let kept = |i: &usize| !tabs[*i].url.is_empty();
    let near = |i: &usize| kept(i) && tabs[*i].space == space;
    let i = Some(active).filter(|&i| i < tabs.len()).filter(kept);
    let i = i.or_else(|| (active..tabs.len()).find(near)).or_else(|| (0..active.min(tabs.len())).rev().find(near));
    i.map_or(0, |i| (0..i).filter(kept).count())
}

impl App {
    /// The current window as it would be saved.
    pub(super) fn kept(&self) -> Kept {
        let f = self.w.window.frame();
        Kept {
            tabs: self.w.tabs.iter().map(|t| KeptTab { url: t.url.clone(), title: t.title.clone(), icon: t.icon_url.clone(), space: t.space, folder: t.folder, home: t.home.clone(), home_title: t.home_title.clone(), beside: self.w.splits.iter().find(|s| s.right == t.id).map(|s| s.share) }).collect(),
            active: self.w.active,
            spaces: self.spaces_on_disk(),
            space: self.w.space,
            folders: self.w.folders.clone(),
            bounds: Some([f.origin.x as i32, f.origin.y as i32, f.size.width as i32, f.size.height as i32]),
        }
    }

    /// Something worth keeping changed in the current window: save it within
    /// a second, together with whatever else changes until then.
    pub(super) fn save_session(&mut self) {
        self.w.unsaved = true;
        self.save_later();
    }

    fn save_later(&mut self) {
        if !std::mem::replace(&mut self.save_due, true) {
            let when = dispatch2::DispatchTime::NOW.time(1_000_000_000);
            let _ = dispatch2::DispatchQueue::main().after(when, || dispatch(Event::Save));
        }
    }

    /// Hand the current window's files to the queue right away. A private
    /// window is never written down, and a closed one has been.
    pub(super) fn save_window(&mut self) {
        self.w.unsaved = false;
        if let (Some(dir), false) = (&self.w.dir, self.w.gone) {
            self.kept().save(dir);
        }
    }

    /// `Event::Save`: the second is over.
    pub(super) fn save_changed(&mut self) {
        self.save_due = false;
        self.each_win(|a| {
            if a.w.unsaved {
                a.save_window();
            }
        });
        if !self.history.save_rested() {
            self.save_later();
        }
    }

    /// Dim is quitting or goes to the background: save everything now.
    pub(super) fn save_all(&mut self) {
        self.each_win(|a| a.save_window());
        self.history.save();
        self.save_downloads();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(url: &str, space: usize) -> KeptTab {
        KeptTab { url: url.into(), title: url.to_uppercase(), space, ..Default::default() }
    }

    fn space(name: &str) -> SpaceDef {
        SpaceDef { name: name.into(), ..SpaceDef::home() }
    }

    fn folder(id: u32, space: usize) -> FolderDef {
        FolderDef { id, name: format!("f{id}"), space, open: true }
    }

    /// Through the files and back, as a relaunch would.
    fn relaunch(k: Kept) -> Kept {
        let (session, spaces) = k.into_files();
        let spaces = serde_json::from_slice(&serde_json::to_vec(&spaces).unwrap()).unwrap();
        Kept::from_files(session, spaces)
    }

    #[test]
    fn blank_tabs_do_not_shift_the_active_one() {
        for (urls, active, want) in [(["", "a", "b"], 2, "b"), (["", "a", "b"], 1, "a"), (["a", "", "b"], 1, "b"), (["a", "b", ""], 2, "b")] {
            let k = relaunch(Kept { tabs: urls.map(|u| tab(u, 0)).to_vec(), active, ..Default::default() });
            assert_eq!(k.tabs[k.first_shown().unwrap()].url, want, "{urls:?} {active}");
        }
    }

    #[test]
    fn a_blank_tab_keeps_its_space_on_show() {
        // Alone in its space: that space comes back, with a new blank tab.
        let k = relaunch(Kept { tabs: vec![tab("a", 0), tab("", 1)], active: 1, spaces: vec![space("A"), space("B")], space: 1, ..Default::default() });
        assert_eq!((k.space, k.first_shown(), k.tabs.len()), (1, None, 1));
        // Beside another: that one, not one from elsewhere.
        let k = relaunch(Kept { tabs: vec![tab("a", 0), tab("b", 1), tab("", 1), tab("c", 0)], active: 2, spaces: vec![space("A"), space("B")], space: 1, ..Default::default() });
        assert_eq!(k.first_shown().map(|i| k.tabs[i].url.as_str()), Some("b"));
        // Nothing at all.
        let k = relaunch(Kept { tabs: vec![tab("", 0)], ..Default::default() });
        assert_eq!((k.first_shown(), k.active, k.blank()), (None, 0, true));
    }

    #[test]
    fn everything_about_a_tab_stays_with_it() {
        let filed = KeptTab { icon: "i".into(), folder: Some(4), home: Some("home".into()), home_title: Some("Home".into()), ..tab("b", 1) };
        let k = relaunch(Kept { tabs: vec![tab("", 0), tab("a", 0), tab("", 1), filed.clone()], active: 3, spaces: vec![space("A"), space("B")], space: 1, folders: vec![folder(4, 1)], bounds: Some([1, 2, 3, 4]) });
        assert_eq!(k.tabs, [tab("a", 0), filed]);
        assert_eq!((k.active, k.space, k.bounds, k.folders.len()), (1, 1, Some([1, 2, 3, 4]), 1));
    }

    #[test]
    fn a_split_comes_back_whole_or_not_at_all() {
        let beside = |url: &str, space| KeptTab { beside: Some(0.4), ..tab(url, space) };
        let shares = |tabs: Vec<KeptTab>| relaunch(Kept { tabs, spaces: vec![space("A"), space("B")], ..Default::default() }).tabs.iter().map(|t| t.beside).collect::<Vec<_>>();
        assert_eq!(shares(vec![tab("a", 0), beside("b", 0), tab("c", 0)]), [None, Some(0.4), None]);
        // One of the two was blank: it is not kept, and the other is alone.
        assert_eq!(shares(vec![tab("x", 0), tab("", 0), beside("b", 0)]), [None, None]);
        assert_eq!(shares(vec![tab("a", 0), beside("", 0), tab("c", 0)]), [None, None]);
        // Nothing before it, in another space, or beside one that is itself.
        assert_eq!(shares(vec![beside("a", 0), tab("b", 0), beside("c", 1)]), [None, None, None]);
        assert_eq!(shares(vec![tab("a", 0), beside("b", 0), beside("c", 0)]), [None, Some(0.4), None]);
    }

    #[test]
    fn files_from_before_and_odd_ones_are_read() {
        // Up to 0.6.9 the addresses were in session.json only.
        let old: SpacesFile = serde_json::from_str(r#"{"spaces":[{"name":"A","color":1},{"name":"B","color":2}],"active":1,"tab_spaces":[0,1],"tab_icons":["",""],"folders":[{"id":7,"name":"F","space":1,"open":false}],"tab_folders":[null,7],"tab_homes":[null,"h"]}"#).unwrap();
        let k = Kept::from_files(Session { urls: vec!["a".into(), "b".into()], titles: vec![], active: 1, bounds: None }, old);
        assert_eq!((k.tabs[1].folder, k.tabs[1].home.as_deref(), k.first_shown()), (Some(7), Some("h"), Some(1)));
        // Indexes that point nowhere, a folder twice, one in another space.
        let file = SpacesFile { spaces: vec![space("A"), space("B")], active: 9, tab_spaces: vec![5, 0], folders: vec![folder(1, 8), folder(1, 0)], tab_folders: vec![Some(1), Some(1), Some(3)], ..Default::default() };
        let k = Kept::from_files(Session { urls: vec!["a".into(), "b".into(), "c".into()], active: 77, ..Default::default() }, file);
        assert_eq!(k.tabs.iter().map(|t| (t.space, t.folder)).collect::<Vec<_>>(), [(1, Some(1)), (0, None), (0, None)]);
        assert_eq!((k.space, k.active, k.folders.len()), (1, 2, 1));
        // Only session.json, or nothing.
        let k = Kept::from_files(Session { urls: vec!["a".into()], ..Default::default() }, SpacesFile::default());
        assert_eq!((k.spaces.len(), k.first_shown(), k.lasting(), k.blank()), (1, Some(0), false, false));
        assert!(Kept::from_files(Session::default(), SpacesFile::default()).blank());
    }

    #[test]
    fn what_is_made_to_last() {
        let plain = Kept { spaces: vec![SpaceDef::home()], tabs: vec![tab("a", 0)], ..Default::default() };
        assert!(!plain.lasting() && !plain.blank());
        assert!(Kept { folders: vec![folder(1, 0)], ..plain.clone() }.lasting());
        assert!(Kept { spaces: vec![SpaceDef::home(), space("B")], ..plain.clone() }.lasting());
        assert!(Kept { spaces: vec![space("Renamed")], tabs: vec![], ..plain }.lasting());
    }
}
