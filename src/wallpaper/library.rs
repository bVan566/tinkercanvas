//! Collections of pictures, by reference: the files stay where they are and
//! are never changed. Kept in `data/wallpapers/library.json`.

use super::cache;
use super::fit::Fit;
use super::source::{Source, is_picture};
use crate::files::write;
use engine::log;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM,
};

/// Every picture there is, and the favourites, as if they were collections.
pub const ALL: &str = "all";
pub const FAVOURITES: &str = "favourites";

/// Folders are followed this deep, and no further than this many pictures.
const DEPTH: usize = 8;
const MOST: usize = 20_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Photo {
    pub path: PathBuf,
    /// Zero until it was measured.
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub modified: u64,
    /// Could not be read as it is.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub damaged: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favourite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub path: PathBuf,
    /// What was in it when it was last looked at.
    pub found: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub folders: Vec<Folder>,
    /// Added one by one.
    pub images: Vec<PathBuf>,
    /// In one of the folders, but not wanted here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<PathBuf>,
    /// The months it plays in by itself, from the first to the last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<(u8, u8)>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    version: u32,
    collections: Vec<Collection>,
    photos: Vec<Photo>,
}

/// Windows does not tell capitals from small letters in paths, nor one slash
/// from the other.
pub fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn same(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}

pub struct Library {
    file: PathBuf,
    pub collections: Vec<Collection>,
    photos: BTreeMap<String, Photo>,
}

impl Library {
    pub fn open(file: PathBuf) -> Self {
        let read = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice::<File>(&bytes).unwrap_or_else(|e| {
                // Keep it for the user rather than write over it.
                let aside = file.with_extension("damaged.json");
                log!("wallpapers: library not readable, set aside as {}: {e}", aside.display());
                let _ = std::fs::rename(&file, aside);
                File::default()
            }),
            Err(_) => File::default(),
        };
        let photos = read.photos.into_iter().map(|p| (key(&p.path), p)).collect();
        Self { file, collections: read.collections, photos }
    }

    pub fn save(&self) {
        let photos = self.photos.values().cloned().collect();
        let file = File { version: 1, collections: self.collections.clone(), photos };
        let bytes = serde_json::to_vec_pretty(&file).unwrap_or_default();
        if let Err(e) = write(&self.file, &bytes) {
            log!("wallpapers: library not saved: {e}");
        }
    }

    pub fn photo(&self, path: &Path) -> Option<&Photo> {
        self.photos.get(&key(path))
    }

    pub fn photo_mut(&mut self, path: &Path) -> &mut Photo {
        self.photos.entry(key(path)).or_insert_with(|| Photo { path: path.to_owned(), ..Default::default() })
    }

    pub fn collection(&self, id: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn collection_mut(&mut self, id: &str) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    pub fn exists(&self, id: &str) -> bool {
        id == ALL || id == FAVOURITES || self.collection(id).is_some()
    }

    pub fn name(&self, id: &str) -> String {
        match id {
            ALL => "All pictures".into(),
            FAVOURITES => "Favourites".into(),
            id => self.collection(id).map(|c| c.name.clone()).unwrap_or_default(),
        }
    }

    /// The pictures of a collection, in order, each once.
    pub fn members(&self, id: &str) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut add = |p: &PathBuf| {
            if seen.insert(key(p)) {
                out.push(p.clone());
            }
        };
        match id {
            FAVOURITES => self.photos.values().filter(|p| p.favourite).for_each(|p| add(&p.path)),
            _ => {
                for c in self.collections.iter().filter(|c| id == ALL || c.id == id) {
                    let hidden: HashSet<_> = c.hidden.iter().map(|p| key(p)).collect();
                    let found = c.folders.iter().flat_map(|f| &f.found).filter(|p| !hidden.contains(&key(p)));
                    c.images.iter().chain(found).for_each(&mut add);
                }
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.photos.is_empty()
    }

    /// Makes a collection and returns its id.
    pub fn create(&mut self, name: &str) -> String {
        let id = (1..).map(|n| format!("c{n}")).find(|id| !self.exists(id)).unwrap_or_default();
        self.collections.push(Collection { id: id.clone(), name: name.trim().into(), ..Default::default() });
        id
    }

    pub fn remove(&mut self, id: &str) {
        self.collections.retain(|c| c.id != id);
        self.forget_strays();
    }

    pub fn add_images(&mut self, id: &str, paths: &[PathBuf]) -> usize {
        let Some(c) = self.collections.iter_mut().find(|c| c.id == id) else { return 0 };
        let before = c.images.len();
        for p in paths.iter().filter(|p| is_picture(p)) {
            c.hidden.retain(|h| !same(h, p));
            if !c.images.iter().any(|i| same(i, p)) {
                c.images.push(p.clone());
            }
        }
        let added = c.images.len() - before;
        for p in paths.iter().filter(|p| is_picture(p)) {
            self.photo_mut(p);
        }
        added
    }

    pub fn add_folder(&mut self, id: &str, path: &Path) -> bool {
        let Some(c) = self.collection_mut(id) else { return false };
        if c.folders.iter().any(|f| same(&f.path, path)) {
            return false;
        }
        c.folders.push(Folder { path: path.to_owned(), found: Vec::new() });
        true
    }

    pub fn remove_folder(&mut self, id: &str, index: usize) {
        if let Some(c) = self.collection_mut(id)
            && index < c.folders.len()
        {
            c.folders.remove(index);
        }
        self.forget_strays();
    }

    /// Takes a picture out of a collection, or out of every one.
    pub fn drop_image(&mut self, id: &str, path: &Path) {
        for c in self.collections.iter_mut().filter(|c| id == ALL || c.id == id) {
            c.images.retain(|p| !same(p, path));
            if c.folders.iter().any(|f| f.found.iter().any(|p| same(p, path)))
                && !c.hidden.iter().any(|p| same(p, path))
            {
                c.hidden.push(path.to_owned());
            }
        }
        if id == FAVOURITES || id == ALL {
            self.photo_mut(path).favourite = false;
        }
        self.forget_strays();
    }

    /// Photos of no collection, unless they are favourites.
    fn forget_strays(&mut self) {
        let kept: HashSet<_> = self.members(ALL).iter().map(|p| key(p)).collect();
        self.photos.retain(|k, p| p.favourite || kept.contains(k));
    }

    pub fn folders(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let all = self.collections.iter().flat_map(|c| &c.folders).map(|f| f.path.clone());
        all.filter(|p| seen.insert(key(p))).collect()
    }

    /// What a [`scan`] needs to know.
    pub fn survey(&self) -> Survey {
        Survey {
            folders: self.folders(),
            single: self.collections.iter().flat_map(|c| c.images.iter().cloned()).collect(),
            known: self.photos.clone(),
        }
    }

    /// Takes in what a scan found. Returns the pictures that are new, or
    /// nothing at all if everything was as before.
    pub fn take(&mut self, found: Found) -> Option<Vec<PathBuf>> {
        let before: HashSet<_> = self.members(ALL).iter().map(|p| key(p)).collect();
        let mut changed = false;
        for (path, list) in found.folders {
            for f in self.collections.iter_mut().flat_map(|c| &mut c.folders).filter(|f| same(&f.path, &path)) {
                if f.found != list {
                    f.found = list.clone();
                    changed = true;
                }
            }
        }
        for p in found.photos {
            let known = self.photo_mut(&p.path);
            // The user may have chosen something while the scan was running.
            let next = Photo { favourite: known.favourite, fit: known.fit, path: known.path.clone(), ..p };
            if *known != next {
                *known = next;
                changed = true;
            }
        }
        if changed {
            self.forget_strays();
            self.save();
        }
        changed.then(|| self.members(ALL).into_iter().filter(|p| !before.contains(&key(p))).collect())
    }

    /// A collection whose season has the month, if any.
    pub fn in_season(&self, month: u8) -> Option<&Collection> {
        self.collections.iter().find(|c| c.season.is_some_and(|s| within(s, month)))
    }
}

/// From the first to the last month, over the new year if need be.
fn within((from, to): (u8, u8), month: u8) -> bool {
    if from <= to { (from..=to).contains(&month) } else { month >= from || month <= to }
}

pub struct Survey {
    folders: Vec<PathBuf>,
    single: Vec<PathBuf>,
    known: BTreeMap<String, Photo>,
}

#[derive(Default)]
pub struct Found {
    /// Folders that could be read. Others, as on a drive that is not there, keep their pictures.
    pub folders: Vec<(PathBuf, Vec<PathBuf>)>,
    pub photos: Vec<Photo>,
    /// Pictures that were known whose file is another one now, by its size or
    /// time of change. What was prepared from them is out of date.
    pub replaced: Vec<PathBuf>,
}

/// Looks through the folders and measures what is new. Runs on a thread of its own.
pub fn scan(survey: &Survey) -> Found {
    let mut found = Found::default();
    for folder in &survey.folders {
        let mut list = Vec::new();
        if walk(folder, 0, &mut list) {
            found.folders.push((folder.clone(), list));
        }
    }
    let mut seen = HashSet::new();
    let all = found.folders.iter().flat_map(|(_, list)| list).chain(&survey.single);
    found.photos = all
        .filter(|p| seen.insert(key(p)))
        .filter_map(|p| {
            let (bytes, modified) = cache::state(p).ok()?;
            let known = survey.known.get(&key(p));
            let same = known.is_some_and(|k| (k.bytes, k.modified) == (bytes, modified) && (k.width > 0 || k.damaged));
            (!same).then(|| measure(p, bytes, modified))
        })
        .collect();
    let replaced = |p: &&Photo| {
        let known = survey.known.get(&key(&p.path));
        known.is_some_and(|k| k.bytes > 0 && (k.bytes, k.modified) != (p.bytes, p.modified))
    };
    found.replaced = found.photos.iter().filter(replaced).map(|p| p.path.clone()).collect();
    found
}

fn measure(path: &Path, bytes: u64, modified: u64) -> Photo {
    let mut photo = Photo { path: path.to_owned(), bytes, modified, ..Default::default() };
    if in_cloud(path) {
        return photo; // reading it would download it
    }
    match Source::open(path) {
        Ok(s) => (photo.width, photo.height) = s.size(),
        Err(_) => photo.damaged = true,
    }
    photo
}

/// Whether only a placeholder is on this PC, as for OneDrive's online files.
pub fn in_cloud(path: &Path) -> bool {
    let away = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_OFFLINE.0;
    std::fs::metadata(path).is_ok_and(|m| m.file_attributes() & away != 0)
}

/// Returns whether the folder could be read.
fn walk(folder: &Path, depth: usize, out: &mut Vec<PathBuf>) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else { return false };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| natural(&e.file_name().to_string_lossy()));
    for e in entries {
        let Ok(meta) = e.metadata() else { continue };
        let flags = meta.file_attributes();
        if flags & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 || out.len() >= MOST {
            continue;
        }
        let path = e.path();
        if meta.is_dir() {
            // A link could lead back here.
            let link = flags & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && meta.file_type().is_symlink();
            if depth < DEPTH && !link {
                walk(&path, depth + 1, out);
            }
        } else if is_picture(&path) && path.to_str().is_some() {
            out.push(path);
        }
    }
    true
}

/// Orders "picture 10" after "picture 9", as Explorer does.
fn natural(name: &str) -> Vec<(u64, String)> {
    let mut out = vec![(0u64, String::new())];
    let mut digits = false;
    for c in name.to_lowercase().chars() {
        if let Some(d) = c.to_digit(10) {
            if !digits {
                out.push((0, String::new()));
            }
            let last = out.last_mut().unwrap();
            last.0 = last.0.saturating_mul(10).saturating_add(d as u64);
            digits = true;
        } else {
            out.last_mut().unwrap().1.push(c);
            digits = false;
        }
    }
    out
}

/// A picture's name as people would write it.
pub fn title(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ");
    stem.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{prepare_thread, tests::png};
    use std::fs;

    fn setup(name: &str) -> PathBuf {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-library-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("pictures/more")).unwrap();
        dir
    }

    #[test]
    fn folders_are_found_again_with_what_is_new() {
        let dir = setup("folders");
        let pictures = dir.join("pictures");
        fs::write(pictures.join("b 10.png"), png(60, 40)).unwrap();
        fs::write(pictures.join("b 9.png"), png(40, 60)).unwrap();
        fs::write(pictures.join("more/c.jpg"), b"not a picture").unwrap();
        fs::write(pictures.join("notes.txt"), b"hello").unwrap();
        let mut l = Library::open(dir.join("library.json"));
        let id = l.create(" Mine ");
        assert!(l.add_folder(&id, &pictures) && !l.add_folder(&id, &pictures));
        let new = l.take(scan(&l.survey())).unwrap();
        assert_eq!(new.len(), 3);
        let names: Vec<_> = l.members(&id).iter().map(|p| title(p)).collect();
        assert_eq!(names, ["b 9", "b 10", "c"]);
        let first = l.photo(&new[0]).unwrap();
        assert_eq!((first.width, first.height, first.damaged), (40, 60, false));
        assert!(l.photo(&new[2]).unwrap().damaged);
        assert!(l.take(scan(&l.survey())).is_none(), "nothing changed");

        // Choices outlive a change of the file, and a drive that is gone.
        l.photo_mut(&new[0]).favourite = true;
        fs::write(&new[0], png(80, 60)).unwrap();
        fs::write(pictures.join("a.png"), png(10, 10)).unwrap();
        let found = scan(&l.survey());
        assert_eq!(found.replaced, [new[0].clone()], "the changed one, not the new one");
        assert_eq!(l.take(found).unwrap().len(), 1);
        assert_eq!((l.photo(&new[0]).unwrap().width, l.photo(&new[0]).unwrap().favourite), (80, true));
        fs::rename(&pictures, dir.join("away")).unwrap();
        assert!(l.take(scan(&l.survey())).is_none());
        assert_eq!(l.members(&id).len(), 4);

        let again = Library::open(dir.join("library.json"));
        assert_eq!((again.name(&id), again.members(FAVOURITES).len()), ("Mine".into(), 1));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pictures_leave_without_being_deleted() {
        let dir = setup("leave");
        let (a, b) = (dir.join("pictures/a.png"), dir.join("pictures/b.png"));
        fs::write(&a, png(10, 10)).unwrap();
        fs::write(&b, png(10, 10)).unwrap();
        let mut l = Library::open(dir.join("library.json"));
        let (one, two) = (l.create("One"), l.create("Two"));
        l.add_folder(&one, &dir.join("pictures"));
        assert_eq!(l.add_images(&two, &[a.clone(), a.clone(), dir.join("x.txt")]), 1);
        l.take(scan(&l.survey()));
        assert_eq!((l.members(ALL).len(), l.members(&two).len()), (2, 1));
        l.drop_image(&one, &a);
        l.take(scan(&l.survey()));
        assert_eq!((l.members(&one).len(), l.members(&two).len()), (1, 1), "it stays away from one only");
        assert_eq!(l.add_images(&one, std::slice::from_ref(&a)), 1);
        assert_eq!(l.members(&one).len(), 2, "until it is added again");
        l.remove(&one);
        assert!(l.photo(&b).is_none() && l.photo(&a).is_some());
        assert!(a.exists() && b.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_library_is_set_aside() {
        let dir = setup("damaged");
        let file = dir.join("library.json");
        fs::write(&file, "{ not json").unwrap();
        assert!(Library::open(file).is_empty());
        assert_eq!(fs::read_to_string(dir.join("library.damaged.json")).unwrap(), "{ not json");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seasons_go_over_the_new_year() {
        assert!(within((12, 2), 1) && within((12, 2), 12) && !within((12, 2), 3));
        assert!(within((10, 10), 10) && !within((10, 10), 11));
        assert!(natural("a2.jpg") < natural("a10.jpg") && natural("a") < natural("b"));
        assert_eq!(title(Path::new("C:/x/misty__forest_01.jpg")), "misty forest 01");
    }
}
