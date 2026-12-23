//! A space's ink on disk and in memory: written down behind the user's back,
//! read again before it is needed.
//!
//! Two rules. What is on disk is only given up once what replaces it is
//! there: until then `spaces.json` goes on naming the old ink. And the
//! picture of a space that cannot be reached in one step is not kept in
//! memory: unpacked, each is nine megabytes.

use super::ink_ui::{Ink, InkDef};
use super::*;
use crate::ink::{self, Dry, Sheet};
use dispatch2::{DispatchQueue, DispatchRetained, GlobalQueueIdentifier};
use objc2::rc::autoreleasepool;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// Ink as it is shown, and its average hue where the chrome is.
#[derive(Clone)]
pub struct Picture {
    pub sheet: Sheet,
    pub hue: [f64; 2],
}

/// Ink that comes with Dim, one for each color a space can have: what a space
/// shows until it is painted. (`pour_stock` below makes them.)
static STOCK: [&[u8]; SPACE_COLORS.len()] = [
    include_bytes!("../../resources/ink/1.jpg"),
    include_bytes!("../../resources/ink/2.jpg"),
    include_bytes!("../../resources/ink/3.jpg"),
    include_bytes!("../../resources/ink/4.jpg"),
    include_bytes!("../../resources/ink/5.jpg"),
    include_bytes!("../../resources/ink/6.jpg"),
    include_bytes!("../../resources/ink/7.jpg"),
    include_bytes!("../../resources/ink/8.jpg"),
];

/// Stock ink goes by its place there, from 1. (Painted ink is numbered by the
/// clock.)
fn stock(id: u64) -> Option<&'static [u8]> {
    STOCK.get((id as usize).checked_sub(1)?).copied()
}

/// The two files of an ink: as seen (`jpg`), and the ink itself (`png`).
type Files = Arc<[Vec<u8>; 2]>;
const KINDS: [&str; 2] = ["jpg", "png"];

/// Ink that is not on disk: in a private window it never will be, otherwise
/// it is being written, or could not be.
struct Loose {
    form: Form,
    /// What this space has on disk meanwhile.
    before: Option<InkDef>,
}

enum Form {
    Raw(Dry),
    Packed(Files),
}

/// The inks of one window.
#[derive(Default)]
pub struct Inks {
    ready: HashMap<u64, Picture>,
    /// Being read in the background.
    coming: HashSet<u64>,
    /// Could not be read: the files are gone or damaged.
    lost: HashSet<u64>,
    loose: HashMap<u64, Loose>,
}

/// How writing an ink went.
struct Written {
    window: isize,
    id: u64,
    /// The packed files, if they are not on disk now.
    left: Option<Files>,
    /// Why not, if they should be.
    problem: Option<String>,
}

/// Everything that touches the files, in order.
static WRITER: LazyLock<DispatchRetained<DispatchQueue>> = LazyLock::new(|| DispatchQueue::new("com.dimbrowser.dim.ink", None));
/// Results the main thread has not looked at yet.
static WRITTEN: Mutex<Vec<Written>> = Mutex::new(Vec::new());

fn written() -> std::sync::MutexGuard<'static, Vec<Written>> {
    WRITTEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn file(dir: &Path, id: u64, kind: &str) -> PathBuf {
    dir.join("ink").join(format!("{id:x}.{kind}"))
}

fn remove_files(dir: &Path, id: u64) {
    for kind in KINDS {
        let _ = std::fs::remove_file(file(dir, id, kind));
    }
}

/// Does the saved session know this ink? If saving that failed it still names
/// the one before.
fn named(dir: &Path, id: u64) -> bool {
    std::fs::read_to_string(dir.join("spaces.json")).is_ok_and(|s| s.contains(&id.to_string()))
}

fn pack(sheet: &Sheet, kind: &str) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &*sheet.picture()?);
    let quality = NSNumber::new_f64(0.92);
    let value: &AnyObject = &quality;
    let props = NSDictionary::from_slices(&[unsafe { NSImageCompressionFactor }], &[value]);
    let kind = if kind == "jpg" { NSBitmapImageFileType::JPEG } else { NSBitmapImageFileType::PNG };
    unsafe { rep.representationUsingType_properties(kind, &props) }.map(|d| d.to_vec())
}

fn unpack(bytes: &[u8]) -> Option<Sheet> {
    autoreleasepool(|_| Sheet::of(&*NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(bytes))?.CGImage()?))
}

fn unpack_stock(bytes: &[u8]) -> Option<Sheet> {
    autoreleasepool(|_| Sheet::small(&*NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(bytes))?.CGImage()?))
}

/// Stock ink ready to show. It is small (one megabyte) and every window can
/// use it, so once read it stays.
fn stock_picture(id: u64) -> Option<Picture> {
    static READ: [OnceLock<Option<Picture>>; STOCK.len()] = [const { OnceLock::new() }; STOCK.len()];
    let bytes = stock(id)?;
    READ[id as usize - 1].get_or_init(|| unpack_stock(bytes).and_then(picture)).clone()
}

fn picture(sheet: Sheet) -> Option<Picture> {
    let hue = ink::hue(&*sheet.picture()?);
    Some(Picture { sheet, hue })
}

/// Both files, or neither.
fn write(dir: &Path, id: u64, files: &Files) -> std::io::Result<()> {
    use std::io::Write;
    // Only inside a folder that is still there: the window may have been
    // closed, and its folder removed, since.
    let _ = std::fs::create_dir(dir.join("ink"));
    let one = |bytes: &[u8], kind: &str| {
        let (to, tmp) = (file(dir, id, kind), file(dir, id, "tmp"));
        let done = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all())).and_then(|_| std::fs::rename(&tmp, &to));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    };
    let done = files.iter().zip(KINDS).try_for_each(|(bytes, kind)| one(bytes, kind));
    if done.is_err() {
        remove_files(dir, id);
    }
    done
}

impl Inks {
    /// How many pictures are unpacked, for tests.
    pub fn count(&self) -> usize {
        self.ready.len()
    }

    /// Its picture could not be read.
    pub fn is_lost(&self, id: u64) -> bool {
        self.lost.contains(&id)
    }

    pub fn lose(&mut self, id: u64) {
        self.lost.insert(id);
    }
}

impl App {
    /// The picture of an ink of this window, read now if it was not yet.
    pub(super) fn ink_picture(&mut self, id: u64) -> Option<Picture> {
        if stock(id).is_some() {
            return stock_picture(id);
        }
        let inks = &self.w.ink.inks;
        if let Some(p) = inks.ready.get(&id) {
            return Some(p.clone());
        }
        let sheet = match inks.loose.get(&id).map(|l| &l.form) {
            Some(Form::Raw(dry)) => dry.seen.clone(),
            Some(Form::Packed(files)) => unpack(&files[0])?,
            None => unpack(&std::fs::read(file(self.w.dir.as_ref()?, id, KINDS[0])).ok()?)?,
        };
        let p = picture(sheet)?;
        self.w.ink.inks.ready.insert(id, p.clone());
        Some(p)
    }

    /// Is this ink still to be read? It is asked for if so, and `Ink::Ready`
    /// says when it is there.
    pub(super) fn ink_coming(&mut self, id: u64) -> bool {
        let inks = &self.w.ink.inks;
        // (Stock ink is read in no time.)
        if stock(id).is_some() || inks.ready.contains_key(&id) || inks.lost.contains(&id) {
            return false;
        }
        self.prepare_inks();
        self.w.ink.inks.coming.contains(&id)
    }

    /// The ink itself, to paint on.
    pub(super) fn ink_sheet(&self, id: u64) -> Option<Sheet> {
        match self.w.ink.inks.loose.get(&id).map(|l| &l.form) {
            Some(Form::Raw(dry)) => Some(dry.ink.clone()),
            Some(Form::Packed(files)) => unpack(&files[1]),
            None => unpack(&std::fs::read(file(self.w.dir.as_ref()?, id, KINDS[1])).ok()?),
        }
    }

    /// Have the spaces on either side of this one ready, so that switching to
    /// them is instant, and let go of the others.
    pub(super) fn prepare_inks(&mut self) {
        let at = self.w.space;
        let near: Vec<u64> = self.w.spaces.iter().enumerate().filter(|(i, _)| i.abs_diff(at) <= 1).filter_map(|(_, s)| Some(s.ink.as_ref()?.id())).collect();
        // Stock ink for them, and for the next new space.
        let next = SPACE_COLORS[self.w.spaces.len() % SPACE_COLORS.len()].1;
        let unpainted = self.w.spaces.iter().enumerate().filter(|(i, s)| i.abs_diff(at) <= 1 && s.ink.is_none()).map(|(_, s)| s.color);
        for id in unpainted.chain([next]).map(|c| InkDef::stock(c).id()) {
            DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(dispatch2::DispatchQoS::Utility)).exec_async(move || drop(stock_picture(id)));
        }
        let Inks { ready, coming, loose, lost } = &mut self.w.ink.inks;
        ready.retain(|id, _| near.contains(id));
        for id in near {
            if ready.contains_key(&id) || lost.contains(&id) || !coming.insert(id) {
                continue;
            }
            let packed = match loose.get(&id).map(|l| &l.form) {
                Some(Form::Packed(files)) => Some(files.clone()),
                Some(Form::Raw(dry)) => {
                    // Unpacked anyway while it is being written.
                    coming.remove(&id);
                    ready.extend(picture(dry.seen.clone()).map(|p| (id, p)));
                    continue;
                }
                None => None,
            };
            let from = self.w.dir.as_ref().map(|dir| file(dir, id, KINDS[0]));
            let window = self.w.id;
            DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(dispatch2::DispatchQoS::UserInitiated)).exec_async(move || {
                let p = match (packed, from) {
                    (Some(files), _) => unpack(&files[0]),
                    (None, Some(from)) => std::fs::read(from).ok().and_then(|b| unpack(&b)),
                    _ => None,
                };
                let p = p.and_then(picture);
                    DispatchQueue::main().exec_async(move || dispatch_to(Some(window), Event::Ink(Ink::Ready(id, p))));
            });
        }
    }

    /// A picture was read in the background.
    pub(super) fn ink_ready(&mut self, id: u64, picture: Option<Picture>) {
        self.w.ink.inks.coming.remove(&id);
        if picture.is_none() {
            self.w.ink.inks.lost.insert(id);
        }
        let near = self.w.spaces.iter().enumerate().any(|(i, s)| i.abs_diff(self.w.space) <= 1 && s.ink.as_ref().is_some_and(|d| d.id() == id));
        if let (true, Some(p)) = (near, picture) {
            self.w.ink.inks.ready.entry(id).or_insert(p);
        }
        if !self.painting_here() {
            self.show_ink();
        }
    }

    /// Keep freshly painted ink, in place of `old`. Written in the
    /// background: `ink_written` hears how that went.
    pub(super) fn keep_ink(&mut self, id: u64, dry: Dry, old: Option<InkDef>) {
        // What `old` stood in for, if that never got to the disk itself.
        let before = match old {
            Some(o) => match self.w.ink.inks.loose.remove(&o.id) {
                Some(loose) => loose.before,
                None => Some(o),
            },
            None => None,
        };
        self.w.ink.inks.loose.insert(id, Loose { form: Form::Raw(dry.clone()), before });
        let (dir, window) = (self.w.dir.clone(), self.w.id);
        WRITER.exec_async(move || {
            let files = autoreleasepool(|_| Some(Arc::new([pack(&dry.seen, KINDS[0])?, pack(&dry.ink, KINDS[1])?])));
            let (left, problem) = match (files, dir) {
                (None, _) => (None, Some("a picture could not be packed".into())),
                (Some(files), None) => (Some(files), None),
                (Some(files), Some(dir)) => match write(&dir, id, &files) {
                    Ok(()) => (None, None),
                    Err(e) => (Some(files), Some(e.to_string())),
                },
            };
            written().push(Written { window, id, left, problem });
            DispatchQueue::main().exec_async(|| dispatch(Event::Ink(Ink::Written)));
        });
    }

    /// Some ink was written, or could not be. Only now does the ink before it
    /// go, first from `spaces.json` and then from the disk.
    pub(super) fn ink_written(&mut self) {
        let here = self.w.id;
        let done = std::mem::take(&mut *written());
        for Written { window, id, left, problem } in done {
            if !self.focus(window) {
                continue; // closed since, which waits for these
            }
            let Some(loose) = self.w.ink.inks.loose.get_mut(&id) else {
                // Painted over or removed before it got there.
                self.remove_ink_files(id);
                continue;
            };
            let kept_here = left.is_some();
            if let Some(files) = left {
                loose.form = Form::Packed(files);
            }
            if let Some(problem) = problem {
                eprintln!("dim: ink: {problem}");
                self.set_notice("the ink could not be saved: it will last until Dim quits");
            } else if !kept_here {
                let before = loose.before.take();
                self.w.ink.inks.loose.remove(&id);
                self.save_window();
                if let (Some(old), Some(dir)) = (before, self.w.dir.clone()) {
                    WRITER.exec_async(move || {
                        store::finish();
                        if named(&dir, id) {
                            remove_files(&dir, old.id);
                        }
                    });
                }
            }
        }
        self.focus(here);
    }

    /// The spaces as they can be written down: a space whose ink is not on
    /// disk yet still has the one before it there.
    pub(super) fn spaces_on_disk(&self) -> Vec<SpaceDef> {
        let mut spaces = self.w.spaces.clone();
        for s in &mut spaces {
            if let Some(loose) = s.ink.as_ref().and_then(|d| self.w.ink.inks.loose.get(&d.id)) {
                s.ink = loose.before.clone();
            }
        }
        spaces
    }

    /// Forget ink that no space uses any more.
    pub(super) fn drop_ink(&mut self, def: &InkDef) {
        self.save_window();
        self.w.ink.inks.ready.remove(&def.id);
        let before = self.w.ink.inks.loose.remove(&def.id).and_then(|l| l.before);
        for id in std::iter::once(def.id).chain(before.map(|b| b.id)) {
            self.remove_ink_files(id);
        }
    }

    fn remove_ink_files(&self, id: u64) {
        if let Some(dir) = self.w.dir.clone() {
            WRITER.exec_async(move || {
                // What is on disk must no longer refer to it once it is gone.
                store::finish();
                remove_files(&dir, id);
            });
        }
    }

    /// Dim is quitting or a window closing: see to it that every ink is on
    /// disk.
    pub(super) fn finish_inks(&mut self) {
        WRITER.exec_sync(|| {});
        self.ink_written();
        WRITER.exec_sync(|| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::{Studio, lab};

    fn dry() -> Option<Dry> {
        objc2_metal::MTLCreateSystemDefaultDevice()?;
        let mut s = Studio::new(None, lab(0x1A1D3F), false, 5).unwrap();
        s.pour(&[1, 6, 0]);
        s.settle(60);
        s.finish()
    }

    #[test]
    fn what_is_written_reads_back() {
        let Some(dry) = dry() else { return };
        let dir = std::env::temp_dir().join(format!("dim-ink-{}", std::process::id()));
        let files = Arc::new([pack(&dry.seen, "jpg").unwrap(), pack(&dry.ink, "png").unwrap()]);
        assert!(write(&dir, 7, &files).is_err(), "not into a folder that is gone");
        assert!(!dir.exists());
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, 7, &files).unwrap();
        let back = unpack(&std::fs::read(file(&dir, 7, "png")).unwrap()).unwrap();
        assert!(back.pixels() == dry.ink.pixels(), "the ink itself is kept exactly");
        let seen = unpack(&std::fs::read(file(&dir, 7, "jpg")).unwrap()).unwrap();
        let off = seen.pixels().iter().zip(dry.seen.pixels()).map(|(a, b)| a.abs_diff(b) as f64).sum::<f64>() / seen.pixels().len() as f64;
        assert!(off < 2.0, "and its picture nearly: off by {off}");
        // One of the two cannot be written: neither is left.
        std::fs::create_dir(file(&dir, 8, "png")).unwrap();
        assert!(write(&dir, 8, &files).is_err());
        assert!(!file(&dir, 8, "jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_color_has_its_stock() {
        for (i, (name, color)) in SPACE_COLORS.iter().enumerate() {
            assert_eq!(InkDef::stock(*color).id(), i as u64 + 1, "{name}");
            assert!(stock_picture(i as u64 + 1).is_some(), "{name}");
        }
    }

    /// Makes the pictures in `resources/ink` anew:
    /// `cargo test pour_stock -- --ignored`
    #[test]
    #[ignore]
    fn pour_stock() {
        for (i, (name, color)) in SPACE_COLORS.iter().enumerate() {
            let (back, inks) = super::super::ink_ui::starting(*color);
            // Mostly the space's own color, and as bright as light text allows.
            let [own, second, third, _] = inks[..] else { panic!() };
            let dry = [0.5, 0.4, 0.3, 0.2, 0.1].iter().find_map(|light| {
                let mut s = Studio::new(None, back, false, 11 + 7 * i as u64).unwrap();
                s.set_light(*light);
                s.pour(&[own, second, own]);
                s.pour(&[own, 9, third, own]);
                s.settle(240);
                s.finish().filter(|_| !s.want_day)
            });
            let dry = dry.unwrap_or_else(|| panic!("{name} is too bright for light text"));
            let small = Sheet::small(&dry.seen.picture().unwrap()).unwrap();
            std::fs::write(format!("resources/ink/{}.jpg", i + 1), pack(&small, "jpg").unwrap()).unwrap();
        }
    }

    #[test]
    fn a_damaged_picture_is_no_picture() {
        assert!(unpack(b"").is_none());
        assert!(unpack(b"\xff\xd8\xff\xe0 not really").is_none());
    }
}
