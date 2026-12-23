//! kalam.db: opening it, its tables, and the one-time move from the table Kalam 1 wrote.
use super::history::to_json;
use crate::text::words as count_words;
use super::{search, Error, Result, RowStatus};
use crate::types::{JobKind, Mode};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row, Transaction, TransactionBehavior};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

const VERSION: i64 = 2;

/// Text lives in its own table: listing, counting and searching each touch only the bytes they need.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS history(
  id INTEGER PRIMARY KEY,
  ts REAL NOT NULL,
  kind TEXT NOT NULL,
  status TEXT NOT NULL,
  error TEXT,
  outcome TEXT,
  app TEXT NOT NULL DEFAULT '',
  app_label TEXT NOT NULL DEFAULT '',
  audio_secs REAL NOT NULL DEFAULT 0,
  words INTEGER NOT NULL DEFAULT 0,
  engine TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  live INTEGER NOT NULL DEFAULT 0,
  backup INTEGER NOT NULL DEFAULT 0,
  audio_tokens INTEGER NOT NULL DEFAULT 0,
  text_tokens INTEGER NOT NULL DEFAULT 0,
  out_tokens INTEGER NOT NULL DEFAULT 0,
  final_ms REAL,
  total_ms REAL,
  hidden INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS history_text(
  id INTEGER PRIMARY KEY,
  text TEXT,
  literal TEXT
);
CREATE TABLE IF NOT EXISTS history_search(
  id INTEGER PRIMARY KEY,
  body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS attempts(
  id INTEGER PRIMARY KEY,
  ts REAL NOT NULL,
  job INTEGER,
  engine TEXT NOT NULL,
  model TEXT NOT NULL,
  status TEXT NOT NULL,
  error TEXT,
  audio_secs REAL NOT NULL DEFAULT 0,
  audio_tokens INTEGER NOT NULL DEFAULT 0,
  text_tokens INTEGER NOT NULL DEFAULT 0,
  out_tokens INTEGER NOT NULL DEFAULT 0,
  first_ms REAL,
  final_ms REAL
);
CREATE TABLE IF NOT EXISTS learned_limits(
  model TEXT PRIMARY KEY,
  rpm INTEGER,
  rpd INTEGER,
  tpm INTEGER
);
CREATE INDEX IF NOT EXISTS history_stats ON history(status, ts, words, audio_secs);
CREATE INDEX IF NOT EXISTS history_visible ON history(id) WHERE hidden = 0;
CREATE INDEX IF NOT EXISTS history_open ON history(id) WHERE hidden = 0 AND status IN ('failed', 'pending');
CREATE INDEX IF NOT EXISTS attempts_time ON attempts(ts);
CREATE INDEX IF NOT EXISTS attempts_job ON attempts(job);
";

pub fn open(path: &Path) -> Result<Connection> {
    prepare(Connection::open(path)?)
}

/// Used when the disk refuses us: the app keeps working, without a memory.
pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

/// True when the file itself is broken, so that trying again cannot help.
pub fn is_corrupt(error: &Error) -> bool {
    let Error::Db(error) = error else { return false };
    matches!(error.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
}

fn prepare(mut db: Connection) -> Result<Connection> {
    // Kalam 1 may still be running during the upgrade and hold the file for a moment.
    db.busy_timeout(Duration::from_secs(3))?;
    db.set_prepared_statement_cache_capacity(64);
    // Deleted text is overwritten with zeros, not just unlinked.
    db.pragma_update(None, "secure_delete", true)?;
    // Not possible while another program has the file open; everything works without it, only slower.
    let _ = db.pragma_update(None, "journal_mode", "WAL");
    db.pragma_update(None, "synchronous", "NORMAL")?;
    migrate(&mut db)?;
    // Touches the tables, so that a damaged file is noticed now and not in the middle of a dictation.
    db.query_row("SELECT (SELECT max(id) FROM history), (SELECT max(id) FROM attempts)", [], |_| Ok(()))?;
    Ok(db)
}

fn migrate(db: &mut Connection) -> Result<()> {
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let old = has_v1_table(db)?;
    if version >= VERSION && !old {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(TABLES)?;
    if old {
        import_v1(&tx)?;
        tx.execute_batch("DROP TABLE requests")?;
    }
    tx.pragma_update(None, "user_version", version.max(VERSION))?;
    tx.commit()?;
    if old {
        // The old table held text; do not leave it in the log file.
        flush_log(db);
    }
    Ok(())
}

/// Moves the write-ahead log into the main file and empties it, so deleted text does not survive there.
pub fn flush_log(db: &Connection) {
    // Fails only while somebody else reads the file; the next flush does it then.
    let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}

fn has_v1_table(db: &Connection) -> Result<bool> {
    let found = db
        .query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'requests'", [], |_| Ok(()))
        .optional()?;
    Ok(found.is_some())
}

/// One request of Kalam 1. Everything may be NULL, and early versions had fewer columns.
struct V1Row {
    id: i64,
    ts: f64,
    model: String,
    mode: Mode,
    status: String,
    error: Option<String>,
    audio_secs: f64,
    audio_tokens: i64,
    text_tokens: i64,
    out_tokens: i64,
    first_ms: Option<f64>,
    final_ms: Option<f64>,
    total_ms: Option<f64>,
    app: String,
    text: String,
    words: i64,
}

/// Every old row becomes a request in `attempts`. Rows that were a finished dictation also become history; those
/// without text (deleted by the user) only count in the statistics.
fn import_v1(tx: &Transaction) -> Result<()> {
    // The old ids are kept unless Kalam 1 was started again after the move and began counting from 1 once more.
    let taken: i64 = tx.query_row("SELECT coalesce(max(id), 0) FROM history", [], |row| row.get(0))?;
    let rows = read_v1(tx)?;
    for row in &rows {
        let status = v1_status(row);
        let id = row.id.saturating_add(taken);
        let job = status.map(|_| id);
        tx.prepare_cached(
            "INSERT INTO attempts(ts, job, engine, model, status, error, audio_secs, audio_tokens, text_tokens, out_tokens,
             first_ms, final_ms) VALUES(?1, ?2, 'gemini-flash', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?
        .execute(params![
            row.ts,
            job,
            row.model,
            v1_attempt_status(&row.status),
            row.error,
            row.audio_secs,
            row.audio_tokens,
            row.text_tokens,
            row.out_tokens,
            row.first_ms,
            row.final_ms
        ])?;
        if let Some(status) = status {
            import_dictation(tx, id, row, status)?;
        }
    }
    Ok(())
}

fn import_dictation(tx: &Transaction, id: i64, row: &V1Row, status: RowStatus) -> Result<()> {
    let words = if row.text.is_empty() { row.words } else { i64::from(count_words(&row.text)) };
    tx.prepare_cached(
        "INSERT INTO history(id, ts, kind, status, app, app_label, audio_secs, words, engine, model, audio_tokens,
         text_tokens, out_tokens, final_ms, total_ms, hidden)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'gemini-flash', ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?
    .execute(params![
        id,
        row.ts,
        to_json(&JobKind::Dictate(row.mode)),
        status.name(),
        row.app,
        label_of(&row.app),
        row.audio_secs,
        words,
        row.model,
        row.audio_tokens,
        row.text_tokens,
        row.out_tokens,
        row.final_ms,
        row.total_ms,
        row.text.is_empty()
    ])?;
    if !row.text.is_empty() {
        tx.prepare_cached("INSERT INTO history_text(id, text) VALUES(?1, ?2)")?.execute(params![id, row.text])?;
        tx.prepare_cached("INSERT INTO history_search(id, body) VALUES(?1, ?2)")?
            .execute(params![id, search::normalize(&row.text)])?;
    }
    Ok(())
}

fn read_v1(tx: &Transaction) -> Result<Vec<V1Row>> {
    let columns: HashSet<String> = tx
        .prepare("SELECT name FROM pragma_table_info('requests')")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let wanted = [
        "ts", "model", "mode", "status", "error", "audio_sec", "audio_tokens", "text_tokens", "out_tokens", "ttft_ms",
        "encode_ms", "api_ms", "total_ms", "app", "text", "words",
    ];
    let list = wanted.map(|name| if columns.contains(name) { name.to_string() } else { format!("NULL AS {name}") });
    let mut query = tx.prepare(&format!("SELECT rowid AS row, {} FROM requests ORDER BY rowid", list.join(", ")))?;
    let rows = query.query_map([], v1_row)?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn v1_row(row: &Row) -> rusqlite::Result<V1Row> {
    // SQLite columns hold any type; a value of the wrong one counts as missing.
    let number = |name: &str| row.get::<_, Option<f64>>(name).ok().flatten().filter(|n| n.is_finite());
    let count = |name: &str| row.get::<_, Option<i64>>(name).ok().flatten().unwrap_or(0).max(0);
    let text = |name: &str| row.get::<_, Option<String>>(name).ok().flatten();
    let encode_ms = number("encode_ms").unwrap_or(0.0);
    Ok(V1Row {
        id: row.get("row")?,
        ts: number("ts").unwrap_or(0.0),
        model: text("model").unwrap_or_default(),
        mode: match text("mode").as_deref() {
            Some("exact") => Mode::Exact,
            Some("rewrite") => Mode::Rewrite,
            _ => Mode::Smart,
        },
        status: text("status").unwrap_or_default(),
        error: text("error"),
        audio_secs: number("audio_sec").unwrap_or(0.0).max(0.0),
        audio_tokens: count("audio_tokens"),
        text_tokens: count("text_tokens"),
        out_tokens: count("out_tokens"),
        first_ms: number("ttft_ms"),
        final_ms: number("api_ms").map(|api| api + encode_ms),
        total_ms: number("total_ms"),
        app: text("app").unwrap_or_default().to_lowercase(),
        text: text("text").unwrap_or_default().trim().to_string(),
        words: count("words"),
    })
}

/// None = only a request (a failed or duplicate one), not a dictation.
fn v1_status(row: &V1Row) -> Option<RowStatus> {
    match row.status.as_str() {
        _ if !row.text.is_empty() => Some(RowStatus::Ok),
        "ok" => Some(RowStatus::Ok),
        "empty" => Some(RowStatus::Empty),
        _ => None,
    }
}

fn v1_attempt_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "empty" => "empty",
        "rate_limited" => "rate_limited",
        "hedged" => "cancelled",
        _ => "failed",
    }
}

/// Kalam 1 saved only the file name of the app.
fn label_of(exe: &str) -> String {
    let known = match exe {
        "outlook.exe" | "olk.exe" => "Outlook",
        "winword.exe" => "Word",
        "teams.exe" | "ms-teams.exe" => "Teams",
        "whatsapp.exe" => "WhatsApp",
        "msedge.exe" => "Edge",
        "code.exe" => "VS Code",
        _ => {
            let name = exe.strip_suffix(".exe").unwrap_or(exe);
            let mut letters = name.chars();
            return letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default();
        }
    };
    known.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::{contains_bytes, save_ok, v1_database, TempDir};
    use crate::data::{Filter, History, ListQuery};
    use crate::settings::Settings;

    #[test]
    fn kalam_1_history_moves_over_without_losing_a_row() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        v1_database(&path, 1_000.0);
        let history = History::open(&path).unwrap();

        let rows = history.list(&ListQuery::default()).unwrap().rows;
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [8, 1], "same ids, newest first");
        let row = &rows[1];
        assert_eq!(row.text.as_deref(), Some("بكره عندنا الـ meeting"));
        assert_eq!((row.ts, row.status, row.kind), (1_000.0, RowStatus::Ok, JobKind::Dictate(Mode::Rewrite)));
        assert_eq!((row.app.as_str(), row.app_label.as_str(), row.words), ("whatsapp.exe", "WhatsApp", 3));
        assert_eq!((row.route.engine.as_str(), row.route.model.as_str()), ("gemini-flash", "gemini-3.5-flash-lite"));
        assert_eq!((row.audio_secs, row.final_ms, row.total_ms), (5.5, Some(1_620.0), Some(1_700.0)));
        assert_eq!((row.usage.audio_tokens, row.usage.text_tokens, row.usage.out_tokens), (170, 800, 12));
        assert_eq!(rows[0].app_label, "Notepad");
        let search = ListQuery { search: "الMEETING".into(), ..ListQuery::default() };
        assert_eq!(history.list(&search).unwrap().rows.len(), 0);
        let search = ListQuery { search: "بكرة meeting".into(), ..ListQuery::default() };
        assert_eq!(history.list(&search).unwrap().rows.len(), 1);

        let count = |sql: &str| history.db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM attempts"), 8, "every old row is a request");
        assert_eq!(count("SELECT count(*) FROM history"), 4, "ok, ok without text, empty, ok");
        assert_eq!(count("SELECT count(*) FROM sqlite_master WHERE name = 'requests'"), 0);
        assert_eq!(history.last_id().unwrap(), 8);
        // The deleted dictation has no text but its words still count, as Kalam 1 promised.
        assert_eq!(history.stats_home(1_010.0, &|_| 0).unwrap().total.words, 4 + 30 + 2);
        let failed = ListQuery { filter: Filter::Failed, ..ListQuery::default() };
        assert!(history.list(&failed).unwrap().rows.is_empty(), "nothing old to retry: there is no audio");
        let used = history.limits(1_010.0, &Settings::default()).unwrap()["gemini-3.5-flash-lite"];
        assert_eq!(used.rpm.0, 6, "all but the one refused with 429 and the one of the other model");
    }

    #[test]
    fn the_move_happens_once_and_new_rows_follow() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        v1_database(&path, 1_000.0);
        let mut history = History::open(&path).unwrap();
        history.merge(&save_ok(9, "new"), 2_000.0, true).unwrap();
        drop(history);
        let history = History::open(&path).unwrap();
        let ids: Vec<_> = history.list(&ListQuery::default()).unwrap().rows.iter().map(|row| row.id).collect();
        assert_eq!(ids, [9, 8, 1]);
    }

    #[test]
    fn deleting_a_migrated_row_leaves_no_trace_of_the_old_table() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        v1_database(&path, 1_000.0);
        assert!(contains_bytes(dir.path(), "meeting"));
        History::open(&path).unwrap().delete(1).unwrap();
        assert!(!contains_bytes(dir.path(), "meeting"));
    }

    #[test]
    fn kalam_1_started_again_after_the_move_loses_nothing() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        v1_database(&path, 1_000.0);
        drop(History::open(&path).unwrap());
        v1_database(&path, 5_000.0);
        let history = History::open(&path).unwrap();
        let rows = history.list(&ListQuery::default()).unwrap().rows;
        assert_eq!(rows.iter().map(|row| (row.id, row.ts)).collect::<Vec<_>>(), [(16, 5_007.0), (9, 5_000.0), (8, 1_007.0), (1, 1_000.0)]);
    }

    #[test]
    fn an_older_table_with_odd_values_still_moves_over() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE requests(id INTEGER PRIMARY KEY, ts REAL, model TEXT, status TEXT, audio_sec REAL, text TEXT);
             INSERT INTO requests VALUES(1, NULL, NULL, NULL, 'long', 'only text');
             INSERT INTO requests VALUES(2, 'soon', 5, 'ok', -4, 77);
             INSERT INTO requests VALUES(3, 9e999, x'00ff', 'weird', 9e999, x'ffff');",
        )
        .unwrap();
        drop(db);
        let history = History::open(&path).unwrap();
        let rows = history.list(&ListQuery::default()).unwrap().rows;
        assert_eq!(rows.iter().filter_map(|row| row.text.as_deref()).collect::<Vec<_>>(), ["77", "only text"]);
    }

    #[test]
    fn a_move_that_fails_half_way_changes_nothing() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        v1_database(&path, 1_000.0);
        // Our own table name is taken by something else, so the import breaks after it has begun.
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE history_text(wrong TEXT)").unwrap();
        assert!(History::open(&path).is_err());
        let left: i64 = db.query_row("SELECT count(*) FROM requests WHERE text IS NOT NULL", [], |row| row.get(0)).unwrap();
        assert_eq!(left, 2);
        db.execute_batch("DROP TABLE history_text").unwrap();
        assert_eq!(History::open(&path).unwrap().list(&ListQuery::default()).unwrap().rows.len(), 2);
    }

    #[test]
    fn the_file_is_opened_the_safe_and_fast_way() {
        let dir = TempDir::new();
        let db = open(&dir.join("kalam.db")).unwrap();
        let text: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0)).unwrap();
        assert_eq!(text, "wal");
        for (name, value) in [("secure_delete", 1), ("synchronous", 1), ("user_version", VERSION), ("busy_timeout", 3_000)] {
            assert_eq!(db.pragma_query_value(None, name, |row| row.get::<_, i64>(0)).unwrap(), value, "{name}");
        }
    }

    #[test]
    fn a_database_of_a_newer_kalam_is_not_downgraded() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        let mut history = History::open(&path).unwrap();
        history.merge(&save_ok(1, "a"), 1.0, true).unwrap();
        history.db.pragma_update(None, "user_version", 9).unwrap();
        drop(history);
        let history = History::open(&path).unwrap();
        assert!(history.get(1).unwrap().is_some());
        assert_eq!(history.db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap(), 9);
    }

    #[test]
    fn app_names_are_readable() {
        for (exe, label) in [("whatsapp.exe", "WhatsApp"), ("notepad.exe", "Notepad"), ("", ""), ("كلام.exe", "كلام"), ("x", "X")] {
            assert_eq!(label_of(exe), label);
        }
    }
}
