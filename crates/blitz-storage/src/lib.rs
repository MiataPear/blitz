//! SQLite-backed persistent storage for bookmarks, browsing history, and lazy session restore.

use std::path::Path;

use rusqlite::{Connection, params};
use thiserror::Error;

/// Errors emitted by the persistent SQLite storage layer.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error preparing storage directory: {0}")]
    Io(#[from] std::io::Error),
}

/// A saved bookmark entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub folder: String,
    pub created_at: i64,
}

/// A recorded browsing history entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
    pub visit_count: i64,
}

/// Lightweight persisted metadata for restoring tabs lazily on startup.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedSessionTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub scroll_y: f32,
    pub position: i64,
    /// Per-tab navigation stack (oldest to newest) so Back/Forward survive restarts.
    pub history: Vec<String>,
    /// Index of the active URL within `history`.
    pub history_index: usize,
}

/// A saved chat, without its messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    /// `false` while the title is only a stand-in taken from the first message.
    pub named: bool,
    /// When its last message was sent, in Unix seconds.
    pub updated_at: i64,
}

/// One message of a saved chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub from_user: bool,
    pub text: String,
    /// What was sent about shared tabs along with it.
    pub tabs: String,
    /// A question that was stopped before any answer came.
    pub stopped: bool,
    /// A reply that also says what a task did.
    pub has_record: bool,
}

/// Persistent storage handle backed by SQLite via `rusqlite`.
#[derive(Debug)]
pub struct Storage {
    conn: Connection,
}

impl Storage {
    /// Open or create a persistent SQLite database on disk and run migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::initialize(conn)
    }

    /// Open an ephemeral in-memory SQLite database (useful for tests and private mode).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn)
    }

    fn initialize(conn: Connection) -> Result<Self, StorageError> {
        // Keep SQLite memory bounded (~2 MiB page cache, no mmap RSS bloat, 4 MiB WAL cap).
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA secure_delete = ON;
            PRAGMA cache_size = -2000;
            PRAGMA mmap_size = 0;
            PRAGMA journal_size_limit = 4194304;
            PRAGMA temp_store = MEMORY;
            ",
        )?;

        let storage = Self { conn };
        storage.migrate()?;
        Ok(storage)
    }

    fn migrate(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS bookmarks (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                url        TEXT NOT NULL UNIQUE,
                title      TEXT NOT NULL,
                folder     TEXT NOT NULL DEFAULT 'default',
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                url         TEXT NOT NULL UNIQUE,
                title       TEXT NOT NULL,
                visited_at  INTEGER NOT NULL,
                visit_count INTEGER NOT NULL DEFAULT 1
            );

            CREATE INDEX IF NOT EXISTS idx_history_visited_at
                ON history (visited_at DESC);

            CREATE TABLE IF NOT EXISTS session_tabs (
                position        INTEGER PRIMARY KEY,
                url             TEXT NOT NULL,
                title           TEXT NOT NULL,
                pinned          INTEGER NOT NULL DEFAULT 0,
                scroll_y        REAL NOT NULL DEFAULT 0.0,
                history_entries TEXT NOT NULL DEFAULT '',
                history_index   INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS chats (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                title      TEXT NOT NULL,
                named      INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS chat_messages (
                chat_id   INTEGER NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
                position  INTEGER NOT NULL,
                from_user INTEGER NOT NULL,
                text      TEXT NOT NULL,
                tabs      TEXT NOT NULL DEFAULT '',
                stopped   INTEGER NOT NULL DEFAULT 0,
                has_record INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (chat_id, position)
            ) WITHOUT ROWID;
            ",
        )?;
        self.ensure_column(
            "session_tabs",
            "history_entries",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        self.ensure_column(
            "session_tabs",
            "history_index",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        self.ensure_column("chat_messages", "has_record", "INTEGER NOT NULL DEFAULT 0")?;
        Ok(())
    }

    fn ensure_column(
        &self,
        table: &str,
        column: &str,
        definition: &str,
    ) -> Result<(), StorageError> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let exists = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .any(|name| name == column);
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
        Ok(())
    }

    /// Insert or update a bookmark by URL.
    pub fn upsert_bookmark(
        &self,
        url: &str,
        title: &str,
        folder: &str,
        created_at: i64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "
            INSERT INTO bookmarks (url, title, folder, created_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(url) DO UPDATE SET
                title = excluded.title,
                folder = excluded.folder
            ",
            params![url, title, folder, created_at],
        )?;
        Ok(())
    }

    /// Delete a bookmark by URL. Returns `true` if a row was removed.
    pub fn remove_bookmark(&self, url: &str) -> Result<bool, StorageError> {
        let rows = self
            .conn
            .execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?;
        Ok(rows > 0)
    }

    /// List all bookmarks ordered by creation time descending.
    pub fn list_bookmarks(&self) -> Result<Vec<Bookmark>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, folder, created_at
             FROM bookmarks
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                folder: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Record a URL visit, incrementing `visit_count` if already present.
    pub fn record_visit(
        &self,
        url: &str,
        title: &str,
        visited_at: i64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "
            INSERT INTO history (url, title, visited_at, visit_count)
            VALUES (?1, ?2, ?3, 1)
            ON CONFLICT(url) DO UPDATE SET
                title = excluded.title,
                visited_at = excluded.visited_at,
                visit_count = history.visit_count + 1
            ",
            params![url, title, visited_at],
        )?;
        Ok(())
    }

    /// Fetch the most recent history entries up to `limit`.
    pub fn recent_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, visited_at, visit_count
             FROM history
             ORDER BY visited_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
                visit_count: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Search history entries by URL or title substring.
    pub fn search_history(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StorageError> {
        let pattern = format!("%{query}%");
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, visited_at, visit_count
             FROM history
             WHERE url LIKE ?1 OR title LIKE ?1
             ORDER BY visit_count DESC, visited_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit_i64], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
                visit_count: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Keep history storage bounded by removing oldest entries past `max_rows`.
    pub fn prune_history(&self, max_rows: usize) -> Result<usize, StorageError> {
        let max_rows_i64 = i64::try_from(max_rows).unwrap_or(i64::MAX);
        let removed = self.conn.execute(
            "
            DELETE FROM history
            WHERE id NOT IN (
                SELECT id FROM history
                ORDER BY visited_at DESC, id DESC
                LIMIT ?1
            )
            ",
            params![max_rows_i64],
        )?;
        Ok(removed)
    }

    /// Release cached SQLite heap pages back to the allocator and passively checkpoint WAL.
    pub fn reclaim_memory(&self) -> Result<(), StorageError> {
        self.conn
            .execute_batch("PRAGMA shrink_memory; PRAGMA wal_checkpoint(PASSIVE);")?;
        Ok(())
    }

    /// Replace persisted session tabs for lazy restoration on next launch.
    pub fn save_session_tabs(&mut self, tabs: &[SavedSessionTab]) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM session_tabs", [])?;
        for tab in tabs {
            let encoded_history = encode_history(&tab.history);
            let history_index = i64::try_from(tab.history_index).unwrap_or(0);
            tx.execute(
                "INSERT INTO session_tabs (position, url, title, pinned, scroll_y, history_entries, history_index)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    tab.position,
                    tab.url,
                    tab.title,
                    i64::from(tab.pinned),
                    f64::from(tab.scroll_y),
                    encoded_history,
                    history_index,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Load previously persisted session tabs ordered by position.
    pub fn load_session_tabs(&self) -> Result<Vec<SavedSessionTab>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT position, url, title, pinned, scroll_y, history_entries, history_index
             FROM session_tabs
             ORDER BY position ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let pinned: i64 = row.get(3)?;
            let scroll_y: f64 = row.get(4)?;
            let url: String = row.get(1)?;
            let raw_history: String = row.get(5)?;
            let raw_index: i64 = row.get(6)?;
            let history = decode_history(&raw_history, &url);
            let max_idx = history.len().saturating_sub(1);
            let history_index = usize::try_from(raw_index).unwrap_or(0).min(max_idx);
            Ok(SavedSessionTab {
                position: row.get(0)?,
                url,
                title: row.get(2)?,
                pinned: pinned != 0,
                scroll_y: scroll_y as f32,
                history,
                history_index,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Start a chat under a stand-in title. Returns its id.
    pub fn create_chat(&self, title: &str, now: i64) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO chats (title, updated_at) VALUES (?1, ?2)",
            params![title, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replace a chat's messages. `sent_at` moves it to the top of the list.
    pub fn save_chat(
        &mut self,
        id: i64,
        messages: &[ChatMessage],
        sent_at: Option<i64>,
    ) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE chats SET updated_at = COALESCE(?2, updated_at) WHERE id = ?1",
            params![id, sent_at],
        )?;
        tx.execute("DELETE FROM chat_messages WHERE chat_id = ?1", params![id])?;
        for (message, position) in messages.iter().zip(0_i64..) {
            tx.execute(
                "INSERT INTO chat_messages (chat_id, position, from_user, text, tabs, stopped,
                                            has_record)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    position,
                    message.from_user,
                    message.text,
                    message.tabs,
                    message.stopped,
                    message.has_record
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Give a chat its real title.
    pub fn name_chat(&self, id: i64, title: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE chats SET title = ?2, named = 1 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    /// Delete a chat and its messages.
    pub fn delete_chat(&self, id: i64) -> Result<(), StorageError> {
        self.conn
            .execute("DELETE FROM chats WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Every chat, the most recently used first.
    pub fn list_chats(&self) -> Result<Vec<Chat>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, named, updated_at FROM chats ORDER BY updated_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Chat {
                id: row.get(0)?,
                title: row.get(1)?,
                named: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// A chat's messages, oldest first.
    pub fn load_chat(&self, id: i64) -> Result<Vec<ChatMessage>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT from_user, text, tabs, stopped, has_record
             FROM chat_messages WHERE chat_id = ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map(params![id], |row| {
            Ok(ChatMessage {
                from_user: row.get(0)?,
                text: row.get(1)?,
                tabs: row.get(2)?,
                stopped: row.get(3)?,
                has_record: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}

fn encode_history(entries: &[String]) -> String {
    entries
        .iter()
        .map(|entry| entry.replace(['\r', '\n'], ""))
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_history(raw: &str, fallback_url: &str) -> Vec<String> {
    let entries: Vec<String> = raw
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    if entries.is_empty() {
        vec![fallback_url.to_string()]
    } else {
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_crud_works() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        storage
            .upsert_bookmark("https://servo.org", "Servo", "dev", 100)
            .expect("insert bookmark");
        storage
            .upsert_bookmark("https://rust-lang.org", "Rust", "dev", 200)
            .expect("insert second bookmark");

        let bookmarks = storage.list_bookmarks().expect("list bookmarks");
        assert_eq!(bookmarks.len(), 2);
        assert_eq!(bookmarks[0].url, "https://rust-lang.org");

        assert!(
            storage
                .remove_bookmark("https://servo.org")
                .expect("remove")
        );
        assert_eq!(storage.list_bookmarks().expect("list").len(), 1);
    }

    #[test]
    fn history_records_searches_and_prunes() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        storage
            .record_visit("https://servo.org", "Servo Engine", 10)
            .expect("visit 1");
        storage
            .record_visit("https://servo.org", "Servo Engine", 20)
            .expect("visit 2");
        storage
            .record_visit("https://example.com", "Example", 30)
            .expect("visit 3");

        let matches = storage.search_history("Servo", 10).expect("search");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].visit_count, 2);

        let removed = storage.prune_history(1).expect("prune");
        assert_eq!(removed, 1);
        let recent = storage.recent_history(10).expect("recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].url, "https://example.com");
    }

    #[test]
    fn chats_are_kept_named_and_deleted_with_their_messages() {
        let mut storage = Storage::open_in_memory().expect("open in-memory db");
        let message = |from_user, text: &str| ChatMessage {
            from_user,
            text: text.to_string(),
            tabs: String::new(),
            stopped: false,
            has_record: !from_user,
        };
        let first = storage.create_chat("Why is the", 10).expect("create");
        let second = storage.create_chat("Hello", 20).expect("create");
        let messages = [message(true, "Why?"), message(false, "Because.")];
        storage.save_chat(first, &messages, Some(30)).expect("save");
        storage.name_chat(first, "Blue skies").expect("name");
        storage.save_chat(first, &messages, None).expect("save");

        let chats = storage.list_chats().expect("list");
        let ids: Vec<i64> = chats.iter().map(|chat| chat.id).collect();
        assert_eq!(ids, [first, second], "the last one used comes first");
        assert_eq!(
            (chats[0].title.as_str(), chats[0].named),
            ("Blue skies", true)
        );
        assert_eq!(chats[0].updated_at, 30);
        assert!(!chats[1].named);
        assert_eq!(storage.load_chat(first).expect("load"), messages);

        storage.delete_chat(first).expect("delete");
        assert_eq!(storage.list_chats().expect("list").len(), 1);
        assert!(storage.load_chat(first).expect("load").is_empty());
    }

    #[test]
    fn a_chat_saved_before_there_were_records_still_opens() {
        let conn = Connection::open_in_memory().expect("open raw db");
        conn.execute_batch(
            "
            CREATE TABLE chats (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                title      TEXT NOT NULL,
                named      INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE chat_messages (
                chat_id   INTEGER NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
                position  INTEGER NOT NULL,
                from_user INTEGER NOT NULL,
                text      TEXT NOT NULL,
                tabs      TEXT NOT NULL DEFAULT '',
                stopped   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (chat_id, position)
            ) WITHOUT ROWID;
            INSERT INTO chats (title, updated_at) VALUES ('Sky', 1);
            INSERT INTO chat_messages (chat_id, position, from_user, text)
            VALUES (1, 0, 1, 'Why?'), (1, 1, 0, 'Because.');
            ",
        )
        .expect("seed older schema");

        let mut storage = Storage::initialize(conn).expect("migrate older db");
        let mut messages = storage.load_chat(1).expect("load");
        assert_eq!(messages.len(), 2);
        assert_eq!(
            (messages[1].text.as_str(), messages[1].has_record),
            ("Because.", false)
        );
        messages[1].has_record = true;
        storage.save_chat(1, &messages, None).expect("save");
        assert_eq!(storage.load_chat(1).expect("load"), messages);
    }

    #[test]
    fn session_tabs_roundtrip() {
        let mut storage = Storage::open_in_memory().expect("open in-memory db");
        let tabs = vec![
            SavedSessionTab {
                url: "https://servo.org".to_string(),
                title: "Servo".to_string(),
                pinned: true,
                scroll_y: 120.5,
                position: 0,
                history: vec!["about:newtab".to_string(), "https://servo.org".to_string()],
                history_index: 1,
            },
            SavedSessionTab {
                url: "https://rust-lang.org".to_string(),
                title: "Rust".to_string(),
                pinned: false,
                scroll_y: 0.0,
                position: 1,
                history: vec!["https://rust-lang.org".to_string()],
                history_index: 0,
            },
        ];

        storage.save_session_tabs(&tabs).expect("save session");
        let loaded = storage.load_session_tabs().expect("load session");
        assert_eq!(loaded, tabs);
    }

    #[test]
    fn migrates_legacy_session_tabs_table_without_history_columns() {
        let conn = Connection::open_in_memory().expect("open raw db");
        conn.execute_batch(
            "
            CREATE TABLE session_tabs (
                position INTEGER PRIMARY KEY,
                url      TEXT NOT NULL,
                title    TEXT NOT NULL,
                pinned   INTEGER NOT NULL DEFAULT 0,
                scroll_y REAL NOT NULL DEFAULT 0.0
            );
            INSERT INTO session_tabs (position, url, title, pinned, scroll_y)
            VALUES (0, 'https://example.com', 'Example', 0, 42.0);
            ",
        )
        .expect("seed legacy schema");

        let storage = Storage::initialize(conn).expect("migrate legacy db");
        let loaded = storage.load_session_tabs().expect("load migrated session");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].url, "https://example.com");
        assert_eq!(loaded[0].history, vec!["https://example.com".to_string()]);
        assert_eq!(loaded[0].history_index, 0);
    }
}
