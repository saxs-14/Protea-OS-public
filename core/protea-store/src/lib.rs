//! Protea's local database.
//!
//! One SQLite file per user (`~/.local/share/protea/protea.db`) holds
//! settings, the Mmino music library and a file index, with FTS5 full-text
//! search over both. The schema is versioned with `PRAGMA user_version`:
//! each entry in [`MIGRATIONS`] moves the database up one version inside a
//! transaction, so a crash mid-upgrade leaves the old version intact.
//! Migrations are append-only: never edit one that has shipped.

use protea_core::{AudioFormat, AudioTrack};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::path::Path;

pub use rusqlite::Error;

/// Schema migrations, oldest first. Index + 1 is the version each produces.
pub const MIGRATIONS: &[&str] = &[
    // 1: settings and the music library with full-text search.
    "CREATE TABLE settings (
         key   TEXT PRIMARY KEY NOT NULL,
         value TEXT NOT NULL
     );
     CREATE TABLE tracks (
         id            TEXT PRIMARY KEY NOT NULL,
         title         TEXT NOT NULL,
         artist        TEXT NOT NULL,
         album         TEXT,
         genre         TEXT,
         year          INTEGER,
         duration_secs INTEGER NOT NULL,
         file_path     TEXT NOT NULL
     );
     CREATE VIRTUAL TABLE tracks_fts USING fts5(
         title, artist, album, genre,
         content='tracks', content_rowid='rowid',
         tokenize='unicode61 remove_diacritics 2'
     );
     CREATE TRIGGER tracks_ai AFTER INSERT ON tracks BEGIN
         INSERT INTO tracks_fts(rowid, title, artist, album, genre)
         VALUES (new.rowid, new.title, new.artist, new.album, new.genre);
     END;
     CREATE TRIGGER tracks_ad AFTER DELETE ON tracks BEGIN
         INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, genre)
         VALUES ('delete', old.rowid, old.title, old.artist, old.album, old.genre);
     END;
     CREATE TRIGGER tracks_au AFTER UPDATE ON tracks BEGIN
         INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, genre)
         VALUES ('delete', old.rowid, old.title, old.artist, old.album, old.genre);
         INSERT INTO tracks_fts(rowid, title, artist, album, genre)
         VALUES (new.rowid, new.title, new.artist, new.album, new.genre);
     END;",
    // 2: the file index used by search in the launcher and file manager.
    "CREATE TABLE files (
         path     TEXT PRIMARY KEY NOT NULL,
         name     TEXT NOT NULL,
         is_dir   INTEGER NOT NULL,
         modified INTEGER NOT NULL
     );
     CREATE VIRTUAL TABLE files_fts USING fts5(
         name, path,
         content='files', content_rowid='rowid',
         tokenize='unicode61 remove_diacritics 2'
     );
     CREATE TRIGGER files_ai AFTER INSERT ON files BEGIN
         INSERT INTO files_fts(rowid, name, path) VALUES (new.rowid, new.name, new.path);
     END;
     CREATE TRIGGER files_ad AFTER DELETE ON files BEGIN
         INSERT INTO files_fts(files_fts, rowid, name, path)
         VALUES ('delete', old.rowid, old.name, old.path);
     END;
     CREATE TRIGGER files_au AFTER UPDATE ON files BEGIN
         INSERT INTO files_fts(files_fts, rowid, name, path)
         VALUES ('delete', old.rowid, old.name, old.path);
         INSERT INTO files_fts(rowid, name, path) VALUES (new.rowid, new.name, new.path);
     END;",
];

pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

pub struct Store {
    conn: Connection,
}

/// Refuses a database that someone other than its owner could have
/// written. The folder and every existing file of the database (`.db`,
/// `-wal`, `-shm`) must belong to the folder's owner and must not be
/// writable by group or others.
///
/// This is the mitigation for CVE-2026-119375 (RUSTSEC-2026-0459): the
/// bundled SQLite before 3.54 can leak memory when it opens a database
/// together with a crafted `-wal` file. The fix ships in rusqlite 0.41,
/// which needs Rust 1.89; the PC image builds with Rust 1.82 until
/// Buildroot updates. The attack needs files written by a less trusted
/// party, which this check rules out.
#[cfg(unix)]
pub fn check_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir_meta = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let owner = dir_meta.uid();
    if dir_meta.mode() & 0o022 != 0 {
        return Err(format!("{} is writable by other users", dir.display()));
    }
    let name = path.as_os_str().to_string_lossy();
    for file in [
        name.to_string(),
        format!("{name}-wal"),
        format!("{name}-shm"),
    ] {
        match std::fs::symlink_metadata(&file) {
            Ok(meta) => {
                if !meta.is_file() || meta.uid() != owner || meta.mode() & 0o022 != 0 {
                    return Err(format!("{file} is not a private file of its owner"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{file}: {e}")),
        }
    }
    Ok(())
}

/// Non-Unix development builds have no owner/mode bits to check.
#[cfg(not(unix))]
pub fn check_private(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Turns what a person typed into a safe FTS5 query: each word becomes a
/// quoted prefix term, so `bey hal` finds "Beyoncé – Halo" and characters
/// with meaning in FTS5 syntax (`"`, `*`, `:`, `-`, `NEAR`) are just text.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}\"*"))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

impl Store {
    /// Opens (creating if needed) and migrates the database.
    pub fn open(path: &Path) -> Result<Self, Error> {
        check_private(path).map_err(Error::InvalidParameterName)?;
        Self::setup(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, Error> {
        Self::setup(Connection::open_in_memory()?)
    }

    fn setup(conn: Connection) -> Result<Self, Error> {
        // WAL keeps readers (search) from blocking the indexer; NORMAL sync
        // is safe with WAL and much faster on slow disks.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut store = Store { conn };
        store.migrate()?;
        Ok(store)
    }

    pub fn version(&self) -> Result<u32, Error> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
    }

    /// Applies every migration newer than the database. Returns the
    /// versions applied. A database newer than this build is refused rather
    /// than guessed at.
    pub fn migrate(&mut self) -> Result<Vec<u32>, Error> {
        let current = self.version()?;
        if current > SCHEMA_VERSION {
            return Err(Error::InvalidParameterName(format!(
                "database version {current} is newer than this Protea ({SCHEMA_VERSION})"
            )));
        }
        let mut applied = Vec::new();
        for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
            let version = index as u32 + 1;
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
            applied.push(version);
        }
        Ok(applied)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), Error> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>, Error> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
    }

    fn upsert_track_in(tx: &Transaction<'_>, track: &AudioTrack) -> Result<(), Error> {
        tx.execute(
            "INSERT INTO tracks(id, title, artist, album, genre, year, duration_secs, file_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                 title = excluded.title, artist = excluded.artist,
                 album = excluded.album, genre = excluded.genre,
                 year = excluded.year, duration_secs = excluded.duration_secs,
                 file_path = excluded.file_path",
            params![
                track.id,
                track.title,
                track.artist,
                track.album,
                track.genre,
                track.year,
                track.duration_secs,
                track.file_path
            ],
        )?;
        Ok(())
    }

    /// Adds or updates tracks in one transaction (a library scan).
    pub fn upsert_tracks(&mut self, tracks: &[AudioTrack]) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        for track in tracks {
            Self::upsert_track_in(&tx, track)?;
        }
        tx.commit()
    }

    pub fn remove_track(&self, id: &str) -> Result<bool, Error> {
        Ok(self
            .conn
            .execute("DELETE FROM tracks WHERE id = ?1", [id])?
            > 0)
    }

    pub fn track_count(&self) -> Result<u64, Error> {
        self.conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
    }

    fn track_from_row(row: &rusqlite::Row<'_>) -> Result<AudioTrack, Error> {
        let file_path: String = row.get(7)?;
        let extension = Path::new(&file_path)
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(AudioTrack {
            id: row.get(0)?,
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            genre: row.get(4)?,
            year: row.get(5)?,
            duration_secs: row.get(6)?,
            format: AudioFormat::from_extension(&extension),
            file_path,
        })
    }

    /// Full-text search over title, artist, album and genre, best match
    /// first (BM25, with title weighted highest).
    pub fn search_tracks(&self, input: &str, limit: u32) -> Result<Vec<AudioTrack>, Error> {
        let Some(query) = fts_query(input) else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.title, t.artist, t.album, t.genre, t.year, t.duration_secs, t.file_path
             FROM tracks_fts JOIN tracks t ON t.rowid = tracks_fts.rowid
             WHERE tracks_fts MATCH ?1
             ORDER BY bm25(tracks_fts, 10.0, 5.0, 2.0, 1.0), t.title
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![query, limit], Self::track_from_row)?;
        rows.collect()
    }

    pub fn index_file(&self, path: &str, is_dir: bool, modified: u64) -> Result<(), Error> {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.conn.execute(
            "INSERT INTO files(path, name, is_dir, modified) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET
                 name = excluded.name, is_dir = excluded.is_dir, modified = excluded.modified",
            params![path, name, is_dir, modified as i64],
        )?;
        Ok(())
    }

    /// Removes a path and everything indexed under it.
    pub fn unindex(&self, path: &str) -> Result<usize, Error> {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.conn.execute(
            "DELETE FROM files WHERE path = ?1 OR substr(path, 1, length(?2)) = ?2",
            params![path, prefix],
        )
    }

    /// File paths matching the search, name matches ranked above folder
    /// matches.
    pub fn search_files(&self, input: &str, limit: u32) -> Result<Vec<String>, Error> {
        let Some(query) = fts_query(input) else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            "SELECT f.path FROM files_fts JOIN files f ON f.rowid = files_fts.rowid
             WHERE files_fts MATCH ?1
             ORDER BY bm25(files_fts, 10.0, 1.0), f.path
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![query, limit], |row| row.get(0))?;
        rows.collect()
    }

    /// Checks the database file and the search indexes for corruption.
    pub fn integrity_ok(&self) -> Result<bool, Error> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        self.conn.execute(
            "INSERT INTO tracks_fts(tracks_fts) VALUES ('integrity-check')",
            [],
        )?;
        self.conn.execute(
            "INSERT INTO files_fts(files_fts) VALUES ('integrity-check')",
            [],
        )?;
        Ok(result == "ok")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder only this user can write (like ~/.local/share/protea).
    fn private_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("protea-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        dir
    }

    #[cfg(unix)]
    #[test]
    fn refuses_files_others_could_have_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_dir("shared");
        let path = dir.join("protea.db");
        drop(Store::open(&path).unwrap());
        // A -wal file the group could write is refused.
        let wal = dir.join("protea.db-wal");
        std::fs::write(&wal, b"").unwrap();
        std::fs::set_permissions(&wal, std::fs::Permissions::from_mode(0o664)).unwrap();
        assert!(Store::open(&path).is_err());
        std::fs::remove_file(&wal).unwrap();
        assert!(Store::open(&path).is_ok());
        // So is a folder others can write to.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Store::open(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn track(id: &str, title: &str, artist: &str, album: Option<&str>) -> AudioTrack {
        let mut t = AudioTrack::new(
            id,
            title,
            artist,
            format!("/music/{id}.flac"),
            AudioFormat::Flac,
            200,
        );
        t.album = album.map(str::to_string);
        t
    }

    #[test]
    fn fresh_database_runs_every_migration_once() {
        let mut store = Store::open_in_memory().unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        assert!(store.migrate().unwrap().is_empty());
        assert!(store.integrity_ok().unwrap());
    }

    #[test]
    fn upgrades_an_old_database_and_keeps_its_data() {
        let path = private_dir("upgrade").join("protea.db");
        let _ = std::fs::remove_file(&path);
        {
            // Build a version-1 database by hand, as an older Protea would.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO settings(key, value) VALUES ('mode', 'gaming')",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.version().unwrap(), 2);
        assert_eq!(store.setting("mode").unwrap().as_deref(), Some("gaming"));
        store.index_file("/home/a/notes.txt", false, 1).unwrap();
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn refuses_a_database_from_the_future() {
        let path = private_dir("future").join("protea.db");
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }
        assert!(Store::open(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn settings_round_trip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.setting("glass").unwrap(), None);
        store.set_setting("glass", "glass-lite").unwrap();
        store.set_setting("glass", "solid").unwrap();
        assert_eq!(store.setting("glass").unwrap().as_deref(), Some("solid"));
    }

    #[test]
    fn music_search_ranks_and_follows_updates() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .upsert_tracks(&[
                track("1", "Halo", "Beyoncé", Some("I Am... Sasha Fierce")),
                track("2", "Pata Pata", "Miriam Makeba", None),
                track("3", "Jerusalema", "Master KG", Some("Jerusalema")),
                track("4", "Master Blaster", "Stevie Wonder", None),
            ])
            .unwrap();
        assert_eq!(store.track_count().unwrap(), 4);

        // Accent-insensitive prefix search across fields.
        let hits = store.search_tracks("beyonce hal", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].format, AudioFormat::Flac);

        // A title match ranks above an artist match.
        let hits = store.search_tracks("master", 10).unwrap();
        let ids: Vec<_> = hits.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["4", "3"]);

        // Updates and deletes reach the index.
        let mut renamed = track("2", "Click Song", "Miriam Makeba", None);
        renamed.genre = Some("Afro-jazz".into());
        store.upsert_tracks(&[renamed]).unwrap();
        assert!(store.search_tracks("pata", 10).unwrap().is_empty());
        assert_eq!(store.search_tracks("afro", 10).unwrap().len(), 1);
        assert!(store.remove_track("3").unwrap());
        assert!(store.search_tracks("jerusalema", 10).unwrap().is_empty());
        assert!(store.integrity_ok().unwrap());
    }

    #[test]
    fn hostile_search_text_is_just_text() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .upsert_tracks(&[track("1", "Halo", "B", None)])
            .unwrap();
        for input in [
            "\"",
            "*",
            "NEAR(",
            "title:halo",
            "a AND OR NOT",
            "   ",
            "'); DROP TABLE tracks; --",
        ] {
            store.search_tracks(input, 10).unwrap();
        }
        assert_eq!(store.track_count().unwrap(), 1);
        assert_eq!(fts_query(" !! "), None);
        assert_eq!(
            fts_query("title:halo").as_deref(),
            Some("\"title\"* \"halo\"*")
        );
    }

    #[test]
    fn file_index_search_and_subtree_removal() {
        let store = Store::open_in_memory().unwrap();
        store.index_file("/home/a/Documents", true, 1).unwrap();
        store
            .index_file("/home/a/Documents/budget-2026.ods", false, 2)
            .unwrap();
        store
            .index_file("/home/a/Documents/tax/budget-old.ods", false, 3)
            .unwrap();
        store
            .index_file("/home/a/Documents2/budget.txt", false, 4)
            .unwrap();
        let hits = store.search_files("budget", 10).unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!(
            store.search_files("documents", 10).unwrap()[0],
            "/home/a/Documents"
        );

        // Removing a folder removes what is under it, but not a sibling
        // whose name merely starts the same way.
        assert_eq!(store.unindex("/home/a/Documents").unwrap(), 3);
        assert_eq!(
            store.search_files("budget", 10).unwrap(),
            ["/home/a/Documents2/budget.txt"]
        );
    }
}
