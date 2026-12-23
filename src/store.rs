//! Notes on disk for one profile: its own and the shared ones, an inbox of proposals and an archive.

use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use chrono::{Days, Local, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    note::{self, Kind, Note},
    search, secret,
};

pub const SHARED: &str = "shared";
/// A note nobody used for this long comes up for culling.
pub const STALE_DAYS: u64 = 60;
const MAX_TEXT: usize = 8_000;
const MAX_ABOUT: usize = 200;

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, io::Error),
    /// The request itself is wrong; the text says what to change.
    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Io(path, e) => write!(f, "{}: {e}", path.display()),
            Self::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Refused(why.into()))
}

trait At<T> {
    fn at(self, path: &Path) -> Result<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, path: &Path) -> Result<T> {
        self.map_err(|e| Error::Io(path.into(), e))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    /// Only this profile sees it.
    #[default]
    Own,
    /// Every profile sees it.
    Shared,
}

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub space: Space,
    #[serde(flatten)]
    pub note: Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    New,
    Replace,
    Forget,
}

#[derive(Clone, Debug, Serialize)]
pub struct Proposal {
    pub change: Change,
    /// The note that is replaced or forgotten.
    pub target: Option<String>,
    pub why: String,
    pub space: Space,
    /// For a replacement or removal, the text as it was when proposed.
    #[serde(skip)]
    base: String,
    /// The name the note gets when kept; the file in the inbox may carry a number.
    #[serde(skip)]
    wanted: String,
    #[serde(flatten)]
    pub note: Note,
}

#[derive(Debug, Default)]
pub struct Draft {
    pub name: String,
    pub about: String,
    pub topics: Vec<String>,
    pub kind: Kind,
    pub text: String,
    pub space: Space,
    /// The existing note this one takes the place of.
    pub replaces: Option<String>,
    pub why: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// In the store, under this name.
    Saved(String),
    /// In the inbox, under this name.
    Waiting(String),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub count: u64,
    pub last: String,
}

pub struct Store {
    root: PathBuf,
    profile: String,
}

pub fn today() -> String {
    Local::now().date_naive().to_string()
}

impl Store {
    pub fn open(root: impl Into<PathBuf>, profile: &str) -> Result<Self> {
        if profile.is_empty() || note::slug(profile) != profile || profile == SHARED {
            return refuse(format!("not a profile name: {profile:?}"));
        }
        Ok(Self { root: root.into(), profile: profile.into() })
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }

    fn dir(&self, space: Space) -> PathBuf {
        self.root.join(if space == Space::Own { &self.profile } else { SHARED })
    }

    /// Where a note's file is or would be.
    pub fn path(&self, space: Space, name: &str) -> PathBuf {
        self.dir(space).join(format!("{name}.md"))
    }

    /// Every note this profile can see, by name; its own hides a shared one of the same name.
    pub fn notes(&self) -> Result<Vec<Entry>> {
        let mut out: BTreeMap<String, Entry> = BTreeMap::new();
        for space in [Space::Shared, Space::Own] {
            for (name, raw) in read_dir(&self.dir(space))? {
                out.insert(name.clone(), Entry { space, note: note::parse(&name, &raw) });
            }
        }
        Ok(out.into_values().collect())
    }

    pub fn get(&self, name: &str) -> Result<Entry> {
        let name = note::slug(name);
        self.notes()?
            .into_iter()
            .find(|e| e.note.name == name)
            .ok_or_else(|| Error::Refused(format!("no note {name:?}")))
    }

    /// Saves a draft when the user asked for it, otherwise leaves it in the inbox.
    pub fn remember(&self, draft: Draft, asked: bool) -> Result<Outcome> {
        let _lock = self.lock()?;
        let old = draft.replaces.as_deref().map(|name| self.get(name)).transpose()?;
        let mut note = draft.note()?;
        let space = old.as_ref().map_or(draft.space, |e| e.space);
        if let Some(old) = &old {
            note.created.clone_from(&old.note.created);
        }
        if old.as_ref().is_none_or(|e| e.note.name != note.name) && self.get(&note.name).is_ok() {
            return refuse(format!("{} exists; pass replaces to change it, or pick another name", note.name));
        }
        if asked {
            self.put(space, &note, old.as_ref())?;
            return Ok(Outcome::Saved(note.name));
        }
        let change = if old.is_some() { Change::Replace } else { Change::New };
        self.propose(change, space, note, old.as_ref(), &draft.why)
    }

    /// Archives a note when the user asked for it, otherwise proposes that.
    pub fn forget(&self, name: &str, why: &str, asked: bool) -> Result<Outcome> {
        let _lock = self.lock()?;
        let old = self.get(name)?;
        if asked {
            self.archive(&old)?;
            return Ok(Outcome::Saved(old.note.name));
        }
        self.propose(Change::Forget, old.space, old.note.clone(), Some(&old), why)
    }

    fn propose(&self, change: Change, space: Space, note: Note, old: Option<&Entry>, why: &str) -> Result<Outcome> {
        if let Some(found) = secret::find(why) {
            return refuse(format!("the reason contains {found}"));
        }
        let extra = [
            ("change", change_name(change)),
            ("name", &note.name),
            ("target", old.map_or("", |e| &e.note.name)),
            ("base", &old.map_or(String::new(), |e| digest(&e.note))),
            ("space", if space == Space::Shared { SHARED } else { "own" }),
            ("why", why),
        ]
        .map(|(k, v)| (k, v.to_string()));
        let raw = note::render_with(&note, &extra.each_ref().map(|(k, v)| (*k, v.as_str())));
        let path = create(&self.dir(Space::Own).join("inbox"), &note.name, &raw)?;
        Ok(Outcome::Waiting(stem(&path)))
    }

    pub fn inbox(&self) -> Result<Vec<Proposal>> {
        let files = read_dir(&self.dir(Space::Own).join("inbox"))?;
        Ok(files.iter().map(|(name, raw)| proposal(name, raw)).collect())
    }

    fn proposal(&self, name: &str) -> Result<Proposal> {
        let name = note::slug(name);
        self.inbox()?
            .into_iter()
            .find(|p| p.note.name == name)
            .ok_or_else(|| Error::Refused(format!("nothing called {name:?} in the inbox")))
    }

    /// Carries out a proposal. Returns the name of the note it was about.
    pub fn keep(&self, name: &str) -> Result<String> {
        let _lock = self.lock()?;
        let Proposal { change, target, space, base, wanted, mut note, .. } = self.proposal(name)?;
        let item = self.dir(Space::Own).join("inbox").join(format!("{}.md", note.name));
        let old = target.as_deref().map(|t| self.get(t)).transpose()?;
        if let Some(old) = &old
            && digest(&old.note) != base
        {
            return refuse(format!("{} changed after this was proposed; drop the proposal", old.note.name));
        }
        if change == Change::Forget {
            let old = old.ok_or_else(|| Error::Refused("the proposal names no note".into()))?;
            self.archive(&old)?;
            fs::remove_file(&item).at(&item)?;
            return Ok(old.note.name);
        }
        note.name = wanted;
        if old.as_ref().is_none_or(|e| e.note.name != note.name) && self.get(&note.name).is_ok() {
            return refuse(format!("{} exists by now; drop the proposal", note.name));
        }
        note.checked = today();
        self.put(space, &note, old.as_ref())?;
        fs::remove_file(&item).at(&item)?;
        Ok(note.name)
    }

    /// Removes a proposal and returns it.
    pub fn drop_proposal(&self, name: &str) -> Result<Proposal> {
        let _lock = self.lock()?;
        let found = self.proposal(name)?;
        let item = self.dir(Space::Own).join("inbox").join(format!("{}.md", found.note.name));
        fs::remove_file(&item).at(&item)?;
        Ok(found)
    }

    pub fn archived(&self) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        for space in [Space::Own, Space::Shared] {
            let files = read_dir(&self.dir(space).join("archive"))?;
            out.extend(files.iter().map(|(name, raw)| Entry { space, note: note::parse(name, raw) }));
        }
        Ok(out)
    }

    pub fn restore(&self, name: &str) -> Result<()> {
        let _lock = self.lock()?;
        let name = note::slug(name);
        let Some(found) = self.archived()?.into_iter().find(|e| e.note.name == name) else {
            return refuse(format!("nothing called {name:?} in the archive"));
        };
        if self.get(&name).is_ok() {
            return refuse(format!("{name} exists again"));
        }
        let from = self.dir(found.space).join("archive").join(format!("{name}.md"));
        self.put(found.space, &Note { checked: today(), ..found.note }, None)?;
        fs::remove_file(&from).at(&from)
    }

    /// Adds topic new to every note that has topic old, for a project that got another name.
    pub fn retopic(&self, old: &str, new: &str) -> Result<Vec<String>> {
        let _lock = self.lock()?;
        let (old, new) = (note::slug(old), note::slug(new));
        if new.is_empty() {
            return refuse("the new topic is empty");
        }
        let mut changed = Vec::new();
        for mut entry in self.notes()? {
            if entry.note.topics.contains(&old) && !entry.note.topics.contains(&new) {
                entry.note.topics.push(new.clone());
                write(&self.path(entry.space, &entry.note.name), &note::render(&entry.note))?;
                changed.push(entry.note.name);
            }
        }
        Ok(changed)
    }

    /// Counts one use of each note.
    pub fn used(&self, entries: &[&Entry]) -> Result<()> {
        let _lock = self.lock()?;
        for space in [Space::Own, Space::Shared] {
            let names: Vec<_> = entries.iter().filter(|e| e.space == space).map(|e| &e.note.name).collect();
            if names.is_empty() {
                continue;
            }
            let mut usage = self.usage_in(space)?;
            for name in names {
                let slot = usage.entry(name.clone()).or_default();
                slot.count += 1;
                slot.last = today();
            }
            write(&self.dir(space).join("usage.json"), &serde_json::to_string_pretty(&usage).expect("plain data"))?;
        }
        Ok(())
    }

    fn usage_in(&self, space: Space) -> Result<BTreeMap<String, Usage>> {
        let path = self.dir(space).join("usage.json");
        match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).map_err(|e| Error::Io(path, e.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(Error::Io(path, e)),
        }
    }

    pub fn usage(&self, entry: &Entry) -> Result<Usage> {
        Ok(self.usage_in(entry.space)?.remove(&entry.note.name).unwrap_or_default())
    }

    /// Notes not used, written or confirmed in the last STALE_DAYS, longest first.
    pub fn stale(&self) -> Result<Vec<(Entry, String)>> {
        let limit = Local::now().date_naive() - Days::new(STALE_DAYS);
        let usage = [self.usage_in(Space::Own)?, self.usage_in(Space::Shared)?];
        let mut out = Vec::new();
        for entry in self.notes()? {
            let used = usage[usize::from(entry.space == Space::Shared)].get(&entry.note.name).map_or("", |u| &u.last);
            let last = used.max(&entry.note.checked).to_string();
            // A date that does not parse counts as never, so a hand-made note without one shows up.
            if last.parse::<NaiveDate>().is_ok_and(|d| d >= limit) {
                continue;
            }
            out.push((entry, last));
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(out)
    }

    /// Names of up to three notes that say something close to query.
    pub fn similar(&self, query: &str) -> Result<Vec<String>> {
        let entries = self.notes()?;
        Ok(search::rank(&entries, query, &[])
            .iter()
            .filter(|h| h.strong >= 2)
            .take(3)
            .map(|h| h.entry.note.name.clone())
            .collect())
    }

    /// Writes note, and takes old away when the name changed.
    fn put(&self, space: Space, note: &Note, old: Option<&Entry>) -> Result<()> {
        write(&self.path(space, &note.name), &note::render(note))?;
        if let Some(old) = old
            && old.note.name != note.name
        {
            self.archive(old)?;
        }
        Ok(())
    }

    fn archive(&self, entry: &Entry) -> Result<()> {
        let from = self.path(entry.space, &entry.note.name);
        create(&self.dir(entry.space).join("archive"), &entry.note.name, &note::render(&entry.note))?;
        fs::remove_file(&from).at(&from)
    }

    /// Held while a change reads and writes, since several sessions share the store.
    fn lock(&self) -> Result<fs::File> {
        fs::create_dir_all(&self.root).at(&self.root)?;
        let path = self.root.join(".lock");
        let file = fs::File::create(&path).at(&path)?;
        file.lock().at(&path)?;
        Ok(file)
    }
}

/// The rules every saved note meets.
pub fn check(note: &Note) -> Result<()> {
    if note.name.is_empty() || note.name.len() > 64 {
        return refuse("name must be 1 to 64 letters, digits or hyphens");
    }
    if note.about.is_empty() || note.about.chars().count() > MAX_ABOUT {
        return refuse(format!("about must be one line of at most {MAX_ABOUT} characters"));
    }
    if note.topics.is_empty() {
        return refuse("give at least one topic: a project, device, tool or subject");
    }
    if note.text.is_empty() || note.text.chars().count() > MAX_TEXT {
        return refuse(format!("text must be 1 to {MAX_TEXT} characters"));
    }
    if let Some(found) = secret::find(&format!("{}\n{}", note.about, note.text)) {
        return refuse(format!("this contains {found}; name the variable or file that holds it instead"));
    }
    Ok(())
}

impl Draft {
    fn note(&self) -> Result<Note> {
        let note = Note {
            name: note::slug(&self.name),
            about: note::one_line(&self.about),
            topics: note::topics(&self.topics.join(",")),
            kind: self.kind,
            created: today(),
            checked: today(),
            text: self.text.trim().into(),
        };
        check(&note)?;
        Ok(note)
    }
}

fn proposal(name: &str, raw: &str) -> Proposal {
    let field = |key| note::field(raw, key).unwrap_or_default().to_string();
    Proposal {
        change: match &*field("change") {
            "replace" => Change::Replace,
            "forget" => Change::Forget,
            _ => Change::New,
        },
        target: Some(field("target")).filter(|t| !t.is_empty()),
        why: field("why"),
        space: if field("space") == SHARED { Space::Shared } else { Space::Own },
        base: field("base"),
        wanted: Some(note::slug(&field("name"))).filter(|n| !n.is_empty()).unwrap_or_else(|| name.into()),
        note: note::parse(name, raw),
    }
}

fn change_name(change: Change) -> &'static str {
    match change {
        Change::New => "new",
        Change::Replace => "replace",
        Change::Forget => "forget",
    }
}

/// FNV-1a over the rendered note, to notice a change between a proposal and its approval.
fn digest(note: &Note) -> String {
    let hash = note::render(note)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("{hash:016x}")
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into()
}

/// (name, content) of the notes in a folder, by name. A missing folder is empty.
fn read_dir(dir: &Path) -> Result<Vec<(String, String)>> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::Io(dir.into(), e)),
    };
    let mut out = Vec::new();
    for item in listing {
        let path = item.at(dir)?.path();
        let name = stem(&path);
        if path.extension().is_some_and(|e| e == "md") && note::slug(&name) == name {
            match fs::read(&path) {
                Ok(raw) => out.push((name, String::from_utf8_lossy(&raw).into_owned())),
                // Another session moved it between the listing and the read.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::Io(path, e)),
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Replaces a file in one step. A link stays a link, and the file keeps its permissions.
pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
    let path = &path.canonicalize().unwrap_or_else(|_| path.into());
    let dir = path.parent().expect("a file in a folder");
    fs::create_dir_all(dir).at(dir)?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, "").at(&tmp)?;
    if let Ok(old) = fs::metadata(path) {
        fs::set_permissions(&tmp, old.permissions()).at(&tmp)?;
    }
    fs::write(&tmp, text).at(&tmp)?;
    fs::rename(&tmp, path).at(path)
}

/// Writes a new file, numbering the name when it is taken.
fn create(dir: &Path, name: &str, text: &str) -> Result<PathBuf> {
    let taken = |n: &u32| {
        *n == 1 && dir.join(format!("{name}.md")).exists() || *n > 1 && dir.join(format!("{name}-{n}.md")).exists()
    };
    let n = (1..).find(|n| !taken(n)).expect("a free number");
    let path = dir.join(if n == 1 { format!("{name}.md") } else { format!("{name}-{n}.md") });
    write(&path, text)?;
    Ok(path)
}
