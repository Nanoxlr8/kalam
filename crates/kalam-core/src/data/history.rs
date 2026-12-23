//! The history database: one row per dictation. Statistics, requests and limits are in the neighbouring files.
use super::{schema, search, Error, HistoryRow, Result, RowStatus};
use crate::orchestrator::SaveRow;
use crate::types::*;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::Path;

/// Ids travel through JavaScript, which counts exactly only up to here. Larger ones are not ours.
pub(super) const MAX_ID: JobId = (1 << 53) - 1;
const PAGE: u32 = 50;
const MAX_PAGE: u32 = 500;

const COLUMNS: &str = "h.id, h.ts, h.kind, h.status, t.text, t.literal, h.error, h.outcome, h.app, h.app_label, \
    h.audio_secs, h.words, h.engine, h.model, h.live, h.backup, h.audio_tokens, h.text_tokens, h.out_tokens, \
    h.final_ms, h.total_ms, h.hidden";

pub struct History {
    pub(super) db: Connection,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    #[default]
    All,
    /// Still waiting to become text: failed or not sent yet.
    Failed,
}

/// Arguments of `history.list`, as the page sends them.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ListQuery {
    pub search: String,
    /// Id of the last row the page has.
    pub before: Option<JobId>,
    /// 0 = the usual page size.
    pub limit: u32,
    pub filter: Filter,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Page {
    pub rows: Vec<HistoryRow>,
    pub more: bool,
}

/// A row and whether it was removed from the visible history (it then only counts in the statistics).
struct Stored {
    row: HistoryRow,
    hidden: bool,
}

impl History {
    pub fn open(path: &Path) -> Result<History> {
        Ok(History { db: schema::open(path)? })
    }

    pub fn open_in_memory() -> Result<History> {
        Ok(History { db: schema::open_in_memory()? })
    }

    /// The highest id in use, 0 for a new database.
    pub fn last_id(&self) -> Result<JobId> {
        let sql = "SELECT max(coalesce((SELECT max(id) FROM history WHERE id < ?1), 0),
                              coalesce((SELECT max(job) FROM attempts WHERE job < ?1), 0))";
        let id: i64 = self.db.query_row(sql, [MAX_ID as i64], |row| row.get(0))?;
        Ok(id.max(0) as JobId)
    }

    /// Creates the row or updates the known fields. With `keep_text` off nothing that was said reaches the disk: the row
    /// stays, without words, until the text is delivered. None = the user deleted this row in the meantime; only its
    /// numbers are saved and there is nothing to show.
    pub fn merge(&mut self, save: &SaveRow, now: f64, keep_text: bool) -> Result<Option<HistoryRow>> {
        let id = db_id(save.id)?;
        let tx = self.db.transaction()?;
        let Stored { mut row, mut hidden } =
            read(&tx, id)?.unwrap_or_else(|| Stored { row: blank(save.id, now), hidden: false });
        let deleted = hidden;
        let keep_text = !deleted && (keep_text || row.text.is_some());
        apply(&mut row, save);
        if !keep_text {
            (row.text, row.literal) = (None, None);
            hidden |= is_delivered(&row);
        }
        if hidden {
            strip(&mut row);
        }
        write(&tx, id, &row, hidden)?;
        write_text(&tx, id, &row)?;
        tx.commit()?;
        Ok((!deleted).then_some(row))
    }

    /// The user fixed the text by hand. The literal words stay as the engine heard them.
    pub fn correct(&mut self, id: JobId, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Err(Error::Invalid("an empty text cannot be saved; delete the row instead".into()));
        }
        let mut row = self.get(id)?.ok_or(Error::NotFound)?;
        set_text(&mut row, text);
        let tx = self.db.transaction()?;
        write(&tx, db_id(id)?, &row, false)?;
        write_text(&tx, db_id(id)?, &row)?;
        Ok(tx.commit()?)
    }

    pub fn get(&self, id: JobId) -> Result<Option<HistoryRow>> {
        Ok(read(&self.db, db_id(id)?)?.filter(|stored| !stored.hidden).map(|stored| stored.row))
    }

    /// Newest first.
    pub fn list(&self, query: &ListQuery) -> Result<Page> {
        let limit = if query.limit == 0 { PAGE } else { query.limit.min(MAX_PAGE) } as usize;
        let before = query.before.and_then(|id| i64::try_from(id).ok()).unwrap_or(i64::MAX);
        let words = search::words(&query.search);
        // One more than fits, to know whether there is another page.
        let mut ids = if words.is_empty() {
            self.newest(before, query.filter, limit + 1)?
        } else {
            self.matching(&words, before, query.filter, limit + 1)?
        };
        let more = ids.len() > limit;
        ids.truncate(limit);
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            rows.extend(read(&self.db, id)?.map(|stored| stored.row));
        }
        Ok(Page { rows, more })
    }

    fn newest(&self, before: i64, filter: Filter, count: usize) -> Result<Vec<i64>> {
        let mut query = self.db.prepare_cached(match filter {
            Filter::All => "SELECT id FROM history WHERE hidden = 0 AND id < ?1 ORDER BY id DESC LIMIT ?2",
            // Left alone, SQLite collects and sorts every failed row for each page.
            Filter::Failed => {
                "SELECT id FROM history INDEXED BY history_open
                 WHERE hidden = 0 AND status IN ('failed', 'pending') AND id < ?1 ORDER BY id DESC LIMIT ?2"
            }
        })?;
        let ids = query.query_map(params![before, count as i64], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads the search texts from the newest back and stops when the page is full. No word index: those need
    /// three letters or more, and here one letter has to be enough.
    fn matching(&self, words: &[String], before: i64, filter: Filter, count: usize) -> Result<Vec<i64>> {
        let mut query = self.db.prepare_cached(match filter {
            Filter::All => "SELECT id, body FROM history_search WHERE id < ?1 ORDER BY id DESC",
            Filter::Failed => {
                "SELECT s.id, s.body FROM history h INDEXED BY history_open CROSS JOIN history_search s ON s.id = h.id
                 WHERE h.hidden = 0 AND h.status IN ('failed', 'pending') AND h.id < ?1 ORDER BY h.id DESC"
            }
        })?;
        let mut rows = query.query([before])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let body = row.get_ref(1)?.as_str().unwrap_or_default();
            if words.iter().all(|word| body.contains(word.as_str())) {
                ids.push(row.get(0)?);
                if ids.len() == count {
                    break;
                }
            }
        }
        Ok(ids)
    }

    /// Rows whose speech is not text yet, oldest first.
    pub fn pending(&self) -> Result<Vec<JobId>> {
        self.ids("SELECT id FROM history WHERE status = 'pending' AND hidden = 0 ORDER BY id")
    }

    /// Rows whose recording is the only copy of what was said: failed or still waiting.
    pub fn undelivered(&self) -> Result<Vec<JobId>> {
        self.ids("SELECT id FROM history WHERE status IN ('failed', 'pending') AND hidden = 0")
    }

    /// Rows removed from the history; a recording that still exists for one of them has to go.
    pub fn is_removed(&self, id: JobId) -> Result<bool> {
        Ok(read(&self.db, db_id(id)?)?.is_some_and(|stored| stored.hidden))
    }

    /// Removes everything that was said, and where. The numbers stay for the statistics.
    pub fn delete(&mut self, id: JobId) -> Result<()> {
        self.remove(&format!("id = {}", db_id(id)?))
    }

    /// Like `delete` for all rows except those being recorded right now. The file is rewritten without the old text.
    pub fn clear(&mut self, except: &[JobId]) -> Result<()> {
        self.remove(&format!("hidden = 0 AND id NOT IN ({})", id_list(except)))?;
        self.db.execute_batch("VACUUM")?;
        schema::flush_log(&self.db);
        Ok(())
    }

    /// Finished rows that have no words to show. Once their recording is gone too, there is nothing left to do with them.
    pub fn finished_without_text(&self) -> Result<Vec<JobId>> {
        self.ids(
            "SELECT id FROM history WHERE hidden = 0 AND status IN ('ok', 'empty', 'cancelled')
             AND NOT EXISTS (SELECT 1 FROM history_text t WHERE t.id = history.id)",
        )
    }

    /// Several rows at once, see `delete`.
    pub fn delete_all(&mut self, ids: &[JobId]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.remove(&format!("id IN ({})", id_list(ids)))
    }

    fn remove(&mut self, which: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE IF NOT EXISTS going(id INTEGER PRIMARY KEY);
             DELETE FROM going;
             INSERT INTO going SELECT id FROM history WHERE {which};
             UPDATE attempts SET error = NULL WHERE error IS NOT NULL AND job IN going;
             DELETE FROM history_text WHERE id IN going;
             DELETE FROM history_search WHERE id IN going;
             UPDATE history SET hidden = 1, error = NULL, app = '', app_label = '',
               status = CASE status WHEN 'pending' THEN 'cancelled' ELSE status END WHERE id IN going;"
        ))?;
        tx.commit()?;
        schema::flush_log(&self.db);
        Ok(())
    }

    fn ids(&self, sql: &str) -> Result<Vec<JobId>> {
        let mut statement = self.db.prepare_cached(sql)?;
        let ids = statement.query_map([], |row| row.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.into_iter().filter_map(|id| JobId::try_from(id).ok()).collect())
    }
}

/// Words the way people count them: separated by spaces.
pub fn count_words(text: &str) -> u32 {
    u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX)
}

/// JSON for a database cell. The types used here always serialize; an empty cell reads back as "unknown".
pub(super) fn to_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn from_json<T: DeserializeOwned>(cell: Option<String>) -> Option<T> {
    serde_json::from_str(&cell?).ok()
}

pub(super) fn db_id(id: JobId) -> Result<i64> {
    if id > MAX_ID {
        return Err(Error::Invalid(format!("impossible id {id}")));
    }
    Ok(id as i64)
}

/// Ids are numbers, so there is nothing to escape.
fn id_list(ids: &[JobId]) -> String {
    ids.iter().map(JobId::to_string).collect::<Vec<_>>().join(", ")
}

fn blank(id: JobId, ts: f64) -> HistoryRow {
    HistoryRow {
        id,
        ts,
        kind: JobKind::Dictate(Mode::default()),
        status: RowStatus::Pending,
        text: None,
        literal: None,
        error: None,
        outcome: None,
        app: String::new(),
        app_label: String::new(),
        audio_secs: 0.0,
        words: 0,
        route: Route::default(),
        usage: Usage::default(),
        final_ms: None,
        total_ms: None,
        has_audio: false,
    }
}

fn apply(row: &mut HistoryRow, save: &SaveRow) {
    if let Some(kind) = save.kind {
        row.kind = kind;
    }
    if let Some(target) = &save.target {
        row.app.clone_from(&target.exe);
        row.app_label.clone_from(&target.label);
    }
    if let Some(transcript) = &save.transcript {
        row.literal.clone_from(&transcript.literal);
        row.route.clone_from(&transcript.route);
        row.usage = transcript.usage;
        row.final_ms = finite(transcript.final_ms);
        if save.text.is_none() && row.text.is_none() {
            set_text(row, &transcript.text);
        }
    }
    if let Some(text) = &save.text {
        set_text(row, text);
    }
    if let Some(status) = save.status {
        row.status = status;
        // What went wrong the time before no longer matters.
        if !matches!(status, RowStatus::Failed | RowStatus::Empty) {
            row.error = None;
        }
    }
    if let Some(error) = &save.error {
        row.error = Some(error.clone());
    }
    if let Some(outcome) = &save.outcome {
        row.outcome = Some(outcome.clone());
    }
    if let Some(secs) = save.audio_secs.and_then(finite) {
        row.audio_secs = secs.max(0.0);
    }
    if let Some(ms) = save.total_ms.and_then(finite) {
        row.total_ms = Some(ms);
    }
}

fn set_text(row: &mut HistoryRow, text: &str) {
    row.words = count_words(text);
    row.text = (!text.is_empty()).then(|| text.to_string());
}

/// SQLite stores NaN as NULL, which the columns do not accept.
fn finite(value: f32) -> Option<f32> {
    value.is_finite().then_some(value)
}

/// The text reached its place: the app, or the clipboard where the user wants it only there.
pub(super) fn is_delivered(row: &HistoryRow) -> bool {
    use InsertOutcome::{Delivered, Held, Sent, Verified};
    row.status == RowStatus::Ok
        && matches!(row.outcome, Some(Verified | Delivered | Sent | Held(HoldReason::CopyOnly)))
}

fn strip(row: &mut HistoryRow) {
    row.error = None;
    row.app.clear();
    row.app_label.clear();
}

fn read(db: &Connection, id: i64) -> Result<Option<Stored>> {
    let sql = format!("SELECT {COLUMNS} FROM history h LEFT JOIN history_text t ON t.id = h.id WHERE h.id = ?1");
    Ok(db.prepare_cached(&sql)?.query_row([id], from_db).optional()?)
}

fn from_db(row: &Row) -> rusqlite::Result<Stored> {
    let count = |index: usize| row.get::<_, i64>(index).map(|n| u32::try_from(n).unwrap_or(0));
    let hidden = row.get(21)?;
    let history = HistoryRow {
        id: row.get::<_, i64>(0)?.max(0) as JobId,
        ts: row.get(1)?,
        kind: from_json(row.get(2)?).unwrap_or(JobKind::Dictate(Mode::default())),
        status: RowStatus::from_name(row.get_ref(3)?.as_str()?),
        text: row.get(4)?,
        literal: row.get(5)?,
        error: from_json(row.get(6)?),
        outcome: from_json(row.get(7)?),
        app: row.get(8)?,
        app_label: row.get(9)?,
        audio_secs: row.get(10)?,
        words: count(11)?,
        route: Route { engine: row.get(12)?, model: row.get(13)?, live: row.get(14)?, backup: row.get(15)? },
        usage: Usage { audio_tokens: count(16)?, text_tokens: count(17)?, out_tokens: count(18)? },
        final_ms: row.get(19)?,
        total_ms: row.get(20)?,
        has_audio: false,
    };
    Ok(Stored { row: history, hidden })
}

fn write(db: &Connection, id: i64, row: &HistoryRow, hidden: bool) -> Result<()> {
    db.prepare_cached(
        "INSERT OR REPLACE INTO history(id, ts, kind, status, error, outcome, app, app_label, audio_secs, words, engine,
         model, live, backup, audio_tokens, text_tokens, out_tokens, final_ms, total_ms, hidden)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
    )?
    .execute(params![
        id,
        row.ts,
        to_json(&row.kind),
        row.status.name(),
        row.error.as_ref().map(to_json),
        row.outcome.as_ref().map(to_json),
        row.app,
        row.app_label,
        row.audio_secs,
        row.words,
        row.route.engine,
        row.route.model,
        row.route.live,
        row.route.backup,
        row.usage.audio_tokens,
        row.usage.text_tokens,
        row.usage.out_tokens,
        row.final_ms,
        row.total_ms,
        hidden
    ])?;
    Ok(())
}

fn write_text(db: &Connection, id: i64, row: &HistoryRow) -> Result<()> {
    let Some(text) = &row.text else {
        db.prepare_cached("DELETE FROM history_text WHERE id = ?1")?.execute([id])?;
        db.prepare_cached("DELETE FROM history_search WHERE id = ?1")?.execute([id])?;
        return Ok(());
    };
    db.prepare_cached("INSERT OR REPLACE INTO history_text(id, text, literal) VALUES(?1, ?2, ?3)")?
        .execute(params![id, text, row.literal])?;
    db.prepare_cached("INSERT OR REPLACE INTO history_search(id, body) VALUES(?1, ?2)")?
        .execute(params![id, search::normalize(text)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::attempts::{AttemptEnd, AttemptStatus};
    use crate::data::testing::{contains_bytes, save_ok, TempDir};

    const SENTENCES: [&str; 6] = [
        "بكره عندنا meeting مع العميل الساعة 10:30",
        "ابعتلي الـ trial balance والـ invoice قبل ما أمشي",
        "أحمد قال إن الـ VAT return لازم يتقدم النهارده",
        "Please review the journal entry بتاع شهر نوفمبر",
        "الفاتورة رقم ٢٠٢٦ لسه ما اتدفعتش",
        "تمام 👍🏽 هنكلم ZATCA بكره إن شاء الله",
    ];

    fn filled() -> History {
        let mut history = History::open_in_memory().unwrap();
        for (i, text) in SENTENCES.iter().enumerate() {
            history.merge(&save_ok(i as JobId + 1, text), 1_000.0 + i as f64, true).unwrap();
        }
        history
    }

    fn ids(history: &History, search: &str) -> Vec<JobId> {
        let query = ListQuery { search: search.into(), ..ListQuery::default() };
        history.list(&query).unwrap().rows.iter().map(|row| row.id).collect()
    }

    fn target() -> Target {
        Target { exe: "whatsapp.exe".into(), label: "WhatsApp".into(), title: "منى - secret title".into(), ..Target::default() }
    }

    #[test]
    fn a_dictation_is_saved_step_by_step_and_reads_back_whole() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        let mut history = History::open(&path).unwrap();
        let start = SaveRow {
            id: 7,
            kind: Some(JobKind::Dictate(Mode::Rewrite)),
            status: Some(RowStatus::Pending),
            target: Some(target()),
            ..SaveRow::default()
        };
        let row = history.merge(&start, 1_000.5, true).unwrap().unwrap();
        assert_eq!((row.ts, row.status, row.text), (1_000.5, RowStatus::Pending, None));
        history.merge(&SaveRow { id: 7, audio_secs: Some(4.5), ..SaveRow::default() }, 1_005.0, true).unwrap();
        let route = Route { engine: "gemini-live".into(), model: "m".into(), live: true, backup: false };
        let usage = Usage { audio_tokens: 112, text_tokens: 3, out_tokens: 20 };
        let transcript = Transcript {
            text: "raw".into(),
            literal: Some("امم بكره meeting".into()),
            route: route.clone(),
            usage,
            first_ms: 200.0,
            final_ms: 410.0,
        };
        let done = SaveRow { text: Some("بكره meeting.".into()), transcript: Some(transcript), ..save_ok(7, "") };
        history.merge(&done, 1_006.0, true).unwrap();
        let end = SaveRow { id: 7, outcome: Some(InsertOutcome::Verified), total_ms: Some(480.0), ..SaveRow::default() };
        let returned = history.merge(&end, 1_007.0, true).unwrap().unwrap();

        let row = History::open(&path).unwrap().get(7).unwrap().unwrap();
        assert_eq!(format!("{row:?}"), format!("{returned:?}"));
        assert_eq!((row.id, row.ts, row.kind, row.status), (7, 1_000.5, JobKind::Dictate(Mode::Rewrite), RowStatus::Ok));
        assert_eq!((row.text.as_deref(), row.literal.as_deref()), (Some("بكره meeting."), Some("امم بكره meeting")));
        assert_eq!((row.app.as_str(), row.app_label.as_str(), row.words), ("whatsapp.exe", "WhatsApp", 2));
        assert_eq!((row.audio_secs, row.final_ms, row.total_ms), (4.5, Some(410.0), Some(480.0)));
        assert_eq!((row.route, row.usage, row.outcome), (route, usage, Some(InsertOutcome::Verified)));
        assert!(!contains_bytes(dir.path(), "secret title"), "window titles are never stored");
    }

    #[test]
    fn a_correction_changes_the_text_and_the_search_but_not_the_literal_words() {
        let mut history = filled();
        let transcript = Transcript { literal: Some("امم ابعت الريبورت".into()), ..Transcript::default() };
        history.merge(&SaveRow { transcript: Some(transcript), ..save_ok(7, "ابعت الريبورت") }, 9.0, true).unwrap();
        let before = history.get(7).unwrap().unwrap();
        history.correct(7, "ابعت الـ report دلوقتي").unwrap();
        let row = history.get(7).unwrap().unwrap();
        assert_eq!((row.text.as_deref(), row.words), (Some("ابعت الـ report دلوقتي"), 4));
        assert_eq!(row.literal.as_deref(), Some("امم ابعت الريبورت"));
        assert_eq!((row.ts, row.status, row.route), (before.ts, before.status, before.route));
        assert_eq!((ids(&history, "الريبورت"), ids(&history, "report")), (vec![], vec![7]));
        for blank in ["", " \n"] {
            assert!(matches!(history.correct(7, blank), Err(Error::Invalid(_))));
        }
        history.delete(7).unwrap();
        for gone in [7, 99] {
            assert!(matches!(history.correct(gone, "x"), Err(Error::NotFound)));
        }
        assert!(ids(&history, "x").is_empty());
    }

    #[test]
    fn failures_keep_their_reason_until_a_retry_works_r16() {
        let mut history = History::open_in_memory().unwrap();
        for reason in [
            FailReason::RateLimited(30),
            FailReason::Offline,
            FailReason::Server("503: \"overloaded\" \\ مشغول".into()),
            FailReason::NoSpeech,
        ] {
            let fail = SaveRow { id: 1, status: Some(RowStatus::Failed), error: Some(reason.clone()), ..SaveRow::default() };
            assert_eq!(history.merge(&fail, 1.0, true).unwrap().unwrap().error, Some(reason.clone()));
            assert_eq!(history.get(1).unwrap().unwrap().error, Some(reason));
        }
        let retry = SaveRow { id: 1, status: Some(RowStatus::Pending), ..SaveRow::default() };
        assert_eq!(history.merge(&retry, 2.0, true).unwrap().unwrap().error, None);
        let row = history.merge(&save_ok(1, "تمام"), 3.0, true).unwrap().unwrap();
        assert_eq!((row.status, row.error, row.ts), (RowStatus::Ok, None, 1.0));
    }

    #[test]
    fn every_outcome_and_kind_round_trips() {
        let mut history = History::open_in_memory().unwrap();
        let held = [HoldReason::Elevated, HoldReason::CopyOnly, HoldReason::UserMovedOn].map(InsertOutcome::Held);
        let outcomes = [InsertOutcome::Sent, InsertOutcome::Delivered, InsertOutcome::Verified].into_iter().chain(held);
        for (i, outcome) in outcomes.enumerate() {
            let id = i as JobId + 1;
            let save = SaveRow { outcome: Some(outcome.clone()), kind: Some(JobKind::EditSelection), ..save_ok(id, "x") };
            history.merge(&save, 1.0, true).unwrap();
            let row = history.get(id).unwrap().unwrap();
            assert_eq!((row.outcome, row.kind), (Some(outcome), JobKind::EditSelection));
        }
    }

    #[test]
    fn the_raw_transcript_is_kept_when_no_finished_text_came_yet() {
        let mut history = History::open_in_memory().unwrap();
        let transcript = Transcript { text: "كلام خام".into(), ..Transcript::default() };
        let row = history.merge(&SaveRow { id: 1, transcript: Some(transcript.clone()), ..SaveRow::default() }, 1.0, true);
        assert_eq!(row.unwrap().unwrap().text.as_deref(), Some("كلام خام"));
        history.merge(&save_ok(1, "كلام نهائي"), 1.0, true).unwrap();
        let late = SaveRow { id: 1, transcript: Some(transcript), ..SaveRow::default() };
        assert_eq!(history.merge(&late, 1.0, true).unwrap().unwrap().text.as_deref(), Some("كلام نهائي"));
    }

    #[test]
    fn strange_numbers_and_ids_are_harmless() {
        let mut history = History::open_in_memory().unwrap();
        let odd = SaveRow { audio_secs: Some(f32::NAN), total_ms: Some(f32::INFINITY), ..save_ok(1, "a") };
        let row = history.merge(&odd, 1.0, true).unwrap().unwrap();
        assert_eq!((row.audio_secs, row.total_ms), (0.0, None));
        assert_eq!(history.merge(&SaveRow { audio_secs: Some(-3.0), ..save_ok(1, "a") }, 1.0, true).unwrap().unwrap().audio_secs, 0.0);
        for id in [u64::MAX, 1 << 53, i64::MAX as u64 + 1] {
            assert!(matches!(history.merge(&save_ok(id, "a"), 1.0, true), Err(Error::Invalid(_))));
            assert!(history.delete(id).is_err());
        }
        assert!(history.get(999).unwrap().is_none());
        history.delete(999).unwrap();
    }

    #[test]
    fn very_long_and_strange_texts_come_back_unchanged() {
        let mut history = History::open_in_memory().unwrap();
        let long = "كلمة word 👨‍👩‍👧 ".repeat(40_000);
        for text in [long.as_str(), "؟!،", "\u{200f}\u{202b}RTL\u{202c}", "'; DROP TABLE history; --", "a\0b", " سطر\n\tسطر "] {
            history.merge(&save_ok(1, text), 1.0, true).unwrap();
            assert_eq!(history.get(1).unwrap().unwrap().text.as_deref(), Some(text));
        }
    }

    #[test]
    fn search_forgives_arabic_spelling_and_letter_case() {
        let history = filled();
        for (query, expected) in [
            ("احمد", vec![3]),
            ("أحمد", vec![3]),
            ("فاتوره", vec![5]),
            ("الفاتورة", vec![5]),
            ("2026", vec![5]),
            ("vat", vec![3]),
            ("zatca", vec![6]),
            ("MEETING", vec![1]),
            ("ان شاء الله", vec![6]),
            ("بَكْره", vec![6, 1]),
            ("👍", vec![6]),
            ("invoice trial", vec![2]),
            ("invoice VAT", vec![]),
            ("10:30", vec![1]),
            ("%", vec![]),
            ("_", vec![]),
            ("'", vec![]),
            ("\"", vec![]),
        ] {
            assert_eq!(ids(&history, query), expected, "{query}");
        }
    }

    #[test]
    fn one_and_two_letter_searches_work() {
        let history = filled();
        assert_eq!(ids(&history, "ا"), [6, 5, 4, 3, 2, 1]);
        assert_eq!(ids(&history, "بت"), [4]);
        assert_eq!(ids(&history, "j"), [4]);
        assert_eq!(ids(&history, "V"), [4, 3, 2]);
        assert_eq!(ids(&history, "zq"), [] as [JobId; 0]);
    }

    #[test]
    fn a_search_for_nothing_visible_lists_everything() {
        let history = filled();
        for blank in ["", "  \n", "\u{200f}", "ـ"] {
            assert_eq!(ids(&history, blank).len(), 6, "{blank:?}");
        }
    }

    #[test]
    fn paging_visits_every_row_once() {
        let mut history = History::open_in_memory().unwrap();
        for id in 1..=25 {
            history.merge(&save_ok(id, if id % 2 == 0 { "report" } else { "تقرير" }), id as f64, true).unwrap();
        }
        for (search, expected) in [("", (1..=25).rev().collect::<Vec<JobId>>()), ("rep", (1..=12).rev().map(|i| i * 2).collect())] {
            let mut query = ListQuery { search: search.into(), limit: 5, ..ListQuery::default() };
            let mut seen = Vec::new();
            loop {
                let page = history.list(&query).unwrap();
                seen.extend(page.rows.iter().map(|row| row.id));
                query.before = seen.last().copied();
                if !page.more {
                    break;
                }
                assert_eq!(page.rows.len(), 5);
            }
            assert_eq!(seen, expected);
        }
        let exact = history.list(&ListQuery { limit: 25, ..ListQuery::default() }).unwrap();
        assert!(exact.rows.len() == 25 && !exact.more);
        assert!(history.list(&ListQuery { before: Some(u64::MAX), ..ListQuery::default() }).unwrap().rows.len() == 25);
        assert!(history.list(&ListQuery { before: Some(1), ..ListQuery::default() }).unwrap().rows.is_empty());
    }

    #[test]
    fn the_page_can_send_any_subset_of_the_query() {
        let query: ListQuery = serde_json::from_str(r#"{"search":"x","before":null,"limit":10,"filter":"failed"}"#).unwrap();
        assert_eq!((query.before, query.limit, query.filter), (None, 10, Filter::Failed));
        assert_eq!(serde_json::from_str::<ListQuery>("{}").unwrap().filter, Filter::All);
    }

    #[test]
    fn the_failed_filter_shows_what_still_needs_attention() {
        let mut history = filled();
        for (id, status) in [
            (10, RowStatus::Failed),
            (11, RowStatus::Pending),
            (12, RowStatus::Cancelled),
            (13, RowStatus::Empty),
        ] {
            history.merge(&SaveRow { id, status: Some(status), ..SaveRow::default() }, 1.0, true).unwrap();
        }
        history.merge(&SaveRow { text: Some("half a report".into()), id: 10, ..SaveRow::default() }, 1.0, true).unwrap();
        for (search, before, expected) in [
            ("", None, vec![11, 10]),
            ("", Some(11), vec![10]),
            ("REPORT", None, vec![10]),
            ("report", Some(10), vec![]),
            ("meeting", None, vec![]),
        ] {
            let query = ListQuery { search: search.into(), before, filter: Filter::Failed, ..ListQuery::default() };
            let rows = history.list(&query).unwrap().rows;
            assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), expected, "{search} {before:?}");
        }
        assert_eq!(history.pending().unwrap(), [11]);
        assert_eq!(ids(&history, "").len(), 10, "nothing is hidden from the full list (R16, R17)");
    }

    #[test]
    fn deleted_text_is_gone_from_the_files_too() {
        let dir = TempDir::new();
        let mut history = History::open(&dir.join("kalam.db")).unwrap();
        history.merge(&SaveRow { target: Some(target()), ..save_ok(1, "Confidential salary رواتب") }, 1.0, true).unwrap();
        history.merge(&save_ok(2, "stays"), 2.0, true).unwrap();
        let end = AttemptEnd {
            status: AttemptStatus::Failed,
            usage: Usage::default(),
            error: Some("Rejected: Confidential".into()),
            first_ms: None,
            final_ms: None,
        };
        history.attempt_ended(1.0, 1, "e", "m", 1.0, &end).unwrap();
        assert!(contains_bytes(dir.path(), "Confidential"));
        history.delete(1).unwrap();
        for word in ["Confidential", "confidential", "رواتب", "whatsapp"] {
            assert!(!contains_bytes(dir.path(), word), "{word} is still on disk");
        }
        assert!(contains_bytes(dir.path(), "stays"));
        assert!(history.get(1).unwrap().is_none());
        assert_eq!(ids(&history, ""), [2]);
    }

    #[test]
    fn clearing_removes_all_text_but_keeps_the_statistics() {
        let dir = TempDir::new();
        let path = dir.join("kalam.db");
        let mut history = History::open(&path).unwrap();
        for id in 1..=500 {
            history.merge(&save_ok(id, &format!("Confidential نص سري رقم {id}")), id as f64, true).unwrap();
        }
        history.merge(&SaveRow { id: 501, status: Some(RowStatus::Pending), ..SaveRow::default() }, 501.0, true).unwrap();
        history.clear(&[501]).unwrap();
        for word in ["Confidential", "confidential", "سري"] {
            assert!(!contains_bytes(dir.path(), word), "{word} is still on disk");
        }
        assert_eq!(ids(&history, ""), [501], "the dictation being recorded is not touched");
        let stats = history.stats_home(501.0, &|_| 0).unwrap();
        assert_eq!((stats.total.dictations, stats.total.words), (500, 2_500));
        history.clear(&[]).unwrap();
        assert!(ids(&history, "").is_empty() && history.pending().unwrap().is_empty());
        assert_eq!(history.last_id().unwrap(), 501, "old ids are not given out again");
    }

    #[test]
    fn a_result_that_arrives_after_its_row_was_deleted_stays_deleted() {
        let mut history = History::open_in_memory().unwrap();
        history.merge(&SaveRow { id: 1, status: Some(RowStatus::Pending), ..SaveRow::default() }, 1.0, true).unwrap();
        history.delete(1).unwrap();
        let late = SaveRow { target: Some(target()), ..save_ok(1, "سر") };
        assert!(history.merge(&late, 2.0, true).unwrap().is_none(), "or the page would show it again");
        assert!(history.get(1).unwrap().is_none());
        assert!(history.is_removed(1).unwrap());
        assert!(ids(&history, "").is_empty() && ids(&history, "سر").is_empty());
        assert_eq!(history.stats_home(2.0, &|_| 0).unwrap().total.words, 1);
    }

    #[test]
    fn with_history_off_no_word_reaches_the_disk() {
        let dir = TempDir::new();
        let mut history = History::open(&dir.join("kalam.db")).unwrap();
        history.merge(&save_ok(1, "محفوظ قديم saved"), 1.0, true).unwrap();
        history.merge(&SaveRow { id: 2, status: Some(RowStatus::Pending), ..SaveRow::default() }, 2.0, false).unwrap();
        let transcript = Transcript { literal: Some("Literal secret".into()), ..Transcript::default() };
        let done = SaveRow { transcript: Some(transcript), ..save_ok(2, "Spoken secret") };
        let row = history.merge(&done, 3.0, false).unwrap().unwrap();
        assert_eq!((row.text, row.literal, row.words), (None, None, 2));
        assert_eq!(ids(&history, ""), [2, 1], "still listed: the text is not in the app yet");
        assert_eq!(history.finished_without_text().unwrap(), [2]);
        let end = SaveRow { id: 2, outcome: Some(InsertOutcome::Sent), ..SaveRow::default() };
        history.merge(&end, 4.0, false).unwrap();
        assert_eq!(ids(&history, ""), [1]);
        assert!(!contains_bytes(dir.path(), "secret") && contains_bytes(dir.path(), "saved"));
        assert_eq!(history.stats_home(4.0, &|_| 0).unwrap().total.dictations, 2);
        for (id, outcome, stays) in [
            (3, InsertOutcome::Verified, false),
            (4, InsertOutcome::Delivered, false),
            (5, InsertOutcome::Held(HoldReason::CopyOnly), false),
            (6, InsertOutcome::Held(HoldReason::TargetGone), true),
        ] {
            history.merge(&SaveRow { outcome: Some(outcome.clone()), ..save_ok(id, "secret") }, 4.0, false).unwrap();
            assert_eq!(history.get(id).unwrap().is_some(), stays, "{outcome:?}");
        }
        assert!(!contains_bytes(dir.path(), "secret"));
        // Turning the switch off does not eat what was saved before.
        let retry = history.merge(&save_ok(1, "محفوظ جديد"), 5.0, false).unwrap().unwrap();
        assert_eq!(retry.text.as_deref(), Some("محفوظ جديد"));
    }

    #[test]
    fn listing_searching_and_counting_never_scan_the_whole_history() {
        let history = filled();
        let plan = |sql: &str| -> String {
            let mut query = history.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let steps = query.query_map([], |row| row.get::<_, String>(3)).unwrap();
            steps.map(|step| step.unwrap()).collect::<Vec<_>>().join("; ")
        };
        for (sql, index) in [
            ("SELECT id FROM history WHERE hidden = 0 AND id < 9 ORDER BY id DESC LIMIT 5", "history_visible"),
            ("SELECT id, body FROM history_search WHERE id < 9 ORDER BY id DESC", "SEARCH history_search USING INTEGER"),
            ("SELECT sum(words), sum(audio_secs) FROM history WHERE status = 'ok' AND ts >= 1 AND ts < 2", "COVERING INDEX history_stats"),
            ("SELECT id FROM attempts WHERE job = 1 AND status = 'sent' ORDER BY id DESC", "attempts_job"),
            ("SELECT model FROM attempts WHERE ts >= 1 GROUP BY model", "attempts_time"),
        ] {
            let steps = plan(sql);
            assert!(steps.contains(index) && !steps.contains("FOR ORDER BY"), "{sql}\n -> {steps}");
        }
    }
}
