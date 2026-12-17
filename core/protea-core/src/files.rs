//! File manager core: listing, naming rules, copy names and a Trash that
//! follows the freedesktop.org Trash specification, so files deleted in
//! Protea can be restored by other Linux tools and vice versa.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

/// Lists a folder: folders first, then files, each by name ignoring case.
/// Hidden entries (starting with `.`) are left out unless asked for.
pub fn list_dir(path: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let meta = item.metadata()?;
        entries.push(Entry {
            name,
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.name.cmp(&b.name))
    });
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Reserved,
    HasSlash,
    TooLong,
    ControlCharacter,
}

impl std::fmt::Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NameError::Empty => "a name cannot be empty",
            NameError::Reserved => "\".\" and \"..\" cannot be used as names",
            NameError::HasSlash => "a name cannot contain \"/\"",
            NameError::TooLong => "a name can be at most 255 bytes",
            NameError::ControlCharacter => "a name cannot contain control characters",
        })
    }
}

/// Rules for a new or renamed file or folder name.
pub fn validate_name(name: &str) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if name == "." || name == ".." {
        return Err(NameError::Reserved);
    }
    if name.contains('/') {
        return Err(NameError::HasSlash);
    }
    if name.len() > 255 {
        return Err(NameError::TooLong);
    }
    if name.chars().any(char::is_control) {
        return Err(NameError::ControlCharacter);
    }
    Ok(())
}

/// Splits `report.final.pdf` into (`report.final`, `.pdf`). Hidden files
/// with no other dot (`.bashrc`) have no extension.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(i) => (&name[..i], &name[i..]),
    }
}

/// A name not already in `taken`: `photo.jpg`, then `photo (2).jpg`, ...
pub fn unique_name(taken: &BTreeSet<String>, wanted: &str) -> String {
    if !taken.contains(wanted) {
        return wanted.to_string();
    }
    let (stem, ext) = split_extension(wanted);
    (2..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !taken.contains(candidate))
        .expect("an unused name always exists")
}

/// The folders from `/` down to `path`, as (label, full path) pairs.
pub fn breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut crumbs = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        let label = match component {
            std::path::Component::RootDir => "/".to_string(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        };
        crumbs.push((label, current.clone()));
    }
    crumbs
}

/// Converts Unix seconds to `YYYY-MM-DDThh:mm:ss` (UTC).
pub fn iso_datetime(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

/// Percent-encodes a path for a `.trashinfo` file (RFC 2396 style, `/`
/// kept).
fn percent_encode(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A Trash folder (normally `~/.local/share/Trash`).
pub struct Trash {
    root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashedItem {
    /// Name inside the Trash (unique there).
    pub trash_name: String,
    pub original_path: PathBuf,
    pub deleted_at: String,
}

impl Trash {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn files_dir(&self) -> PathBuf {
        self.root.join("files")
    }

    fn info_dir(&self) -> PathBuf {
        self.root.join("info")
    }

    /// Moves `path` (absolute) into the Trash and records where it came
    /// from. Returns the name it has inside the Trash.
    pub fn trash(&self, path: &Path, now_unix: u64) -> io::Result<String> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "trash needs an absolute path",
            ));
        }
        fs::create_dir_all(self.files_dir())?;
        fs::create_dir_all(self.info_dir())?;
        let wanted = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
            .to_string_lossy()
            .into_owned();
        let taken: BTreeSet<String> = fs::read_dir(self.info_dir())?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                e.file_name()
                    .to_string_lossy()
                    .strip_suffix(".trashinfo")
                    .map(str::to_string)
            })
            .collect();
        let trash_name = unique_name(&taken, &wanted);
        let info = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            percent_encode(&path.to_string_lossy()),
            iso_datetime(now_unix)
        );
        // The info file is written first, as the specification requires, so
        // a crash never leaves a trashed file with no record of its origin.
        let info_path = self.info_dir().join(format!("{trash_name}.trashinfo"));
        fs::write(&info_path, info)?;
        if let Err(error) = fs::rename(path, self.files_dir().join(&trash_name)) {
            let _ = fs::remove_file(&info_path);
            return Err(error);
        }
        Ok(trash_name)
    }

    /// Everything in the Trash, sorted by name.
    pub fn list(&self) -> io::Result<Vec<TrashedItem>> {
        let mut items = Vec::new();
        let dir = match fs::read_dir(self.info_dir()) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(items),
            Err(e) => return Err(e),
        };
        for entry in dir {
            let entry = entry?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(trash_name) = file_name.strip_suffix(".trashinfo") else {
                continue;
            };
            let text = fs::read_to_string(entry.path())?;
            let mut original = None;
            let mut deleted_at = String::new();
            for line in text.lines() {
                if let Some(value) = line.strip_prefix("Path=") {
                    original = percent_decode(value).map(PathBuf::from);
                } else if let Some(value) = line.strip_prefix("DeletionDate=") {
                    deleted_at = value.to_string();
                }
            }
            if let Some(original_path) = original {
                items.push(TrashedItem {
                    trash_name: trash_name.to_string(),
                    original_path,
                    deleted_at,
                });
            }
        }
        items.sort_by(|a, b| a.trash_name.cmp(&b.trash_name));
        Ok(items)
    }

    /// Puts an item back where it came from. If that name is taken now, the
    /// restored copy gets a "(2)" style name. Returns where it went.
    pub fn restore(&self, trash_name: &str) -> io::Result<PathBuf> {
        let item = self
            .list()?
            .into_iter()
            .find(|i| i.trash_name == trash_name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in the Trash"))?;
        let parent = item
            .original_path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad original path"))?;
        fs::create_dir_all(parent)?;
        let taken: BTreeSet<String> = fs::read_dir(parent)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let wanted = item
            .original_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| trash_name.to_string());
        let target = parent.join(unique_name(&taken, &wanted));
        fs::rename(self.files_dir().join(trash_name), &target)?;
        fs::remove_file(self.info_dir().join(format!("{trash_name}.trashinfo")))?;
        Ok(target)
    }

    /// Deletes everything in the Trash for good.
    pub fn empty(&self) -> io::Result<()> {
        for dir in [self.files_dir(), self.info_dir()] {
            match fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "protea-files-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names() {
        assert!(validate_name("notes.txt").is_ok());
        assert_eq!(validate_name(" "), Err(NameError::Empty));
        assert_eq!(validate_name(".."), Err(NameError::Reserved));
        assert_eq!(validate_name("a/b"), Err(NameError::HasSlash));
        assert_eq!(validate_name(&"x".repeat(256)), Err(NameError::TooLong));
        assert_eq!(validate_name("a\nb"), Err(NameError::ControlCharacter));
    }

    #[test]
    fn unique_names() {
        let taken: BTreeSet<String> = ["photo.jpg", "photo (2).jpg", ".bashrc", "notes"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(unique_name(&taken, "new.txt"), "new.txt");
        assert_eq!(unique_name(&taken, "photo.jpg"), "photo (3).jpg");
        assert_eq!(unique_name(&taken, ".bashrc"), ".bashrc (2)");
        assert_eq!(unique_name(&taken, "notes"), "notes (2)");
    }

    #[test]
    fn dates() {
        assert_eq!(iso_datetime(0), "1970-01-01T00:00:00");
        assert_eq!(iso_datetime(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(iso_datetime(1_765_629_296), "2025-12-13T12:34:56");
    }

    #[test]
    fn percent_round_trip() {
        let path = "/home/thandi/My Files/rand 100%.txt";
        let encoded = percent_encode(path);
        assert_eq!(encoded, "/home/thandi/My%20Files/rand%20100%25.txt");
        assert_eq!(percent_decode(&encoded).as_deref(), Some(path));
    }

    #[test]
    fn breadcrumbs_walk_down() {
        let crumbs = breadcrumbs(Path::new("/home/thandi/Music"));
        let labels: Vec<_> = crumbs.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["/", "home", "thandi", "Music"]);
        assert_eq!(
            crumbs.last().unwrap().1,
            PathBuf::from("/home/thandi/Music")
        );
    }

    #[test]
    fn listing_sorts_folders_first_and_hides_dotfiles() {
        let dir = temp_dir("list");
        fs::create_dir(dir.join("zeta")).unwrap();
        fs::write(dir.join("Alpha.txt"), "abc").unwrap();
        fs::write(dir.join("beta.txt"), "").unwrap();
        fs::write(dir.join(".hidden"), "").unwrap();
        let names: Vec<_> = list_dir(&dir, false)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["zeta", "Alpha.txt", "beta.txt"]);
        assert_eq!(list_dir(&dir, true).unwrap().len(), 4);
        assert_eq!(list_dir(&dir, false).unwrap()[1].size, 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trash_and_restore() {
        let dir = temp_dir("trash");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let trash = Trash::new(dir.join("Trash"));

        let file = home.join("song.mp3");
        fs::write(&file, "one").unwrap();
        assert_eq!(trash.trash(&file, 0).unwrap(), "song.mp3");
        fs::write(&file, "two").unwrap();
        assert_eq!(trash.trash(&file, 60).unwrap(), "song (2).mp3");
        assert!(!file.exists());

        let items = trash.list().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.original_path == file));
        let second = items.iter().find(|i| i.trash_name == "song (2).mp3");
        assert_eq!(second.unwrap().deleted_at, "1970-01-01T00:01:00");

        assert_eq!(trash.restore("song.mp3").unwrap(), file);
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
        // The original name is taken now, so the second copy gets a new one.
        let second = trash.restore("song (2).mp3").unwrap();
        assert_eq!(second, home.join("song (2).mp3"));
        assert_eq!(fs::read_to_string(second).unwrap(), "two");
        assert!(trash.list().unwrap().is_empty());

        fs::write(&file, "three").unwrap();
        trash.trash(&file, 0).unwrap();
        trash.empty().unwrap();
        assert!(trash.list().unwrap().is_empty());
        assert!(trash.trash(Path::new("relative"), 0).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
