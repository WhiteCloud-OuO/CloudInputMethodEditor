//! `.db` 本地词典的词条编辑：列出、替换 / 新增、删除词条，以及新建空词典。
//!
//! 只改 SQLite 词典（`.qj` 是只读容器，格式见 [`super::qj`]）；表结构见 [`super::db`]。
//! 词典文件可能被 Server 只读打开着，写入走短事务并等锁，不替换文件。

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params};

use crate::error::TranslateError;
use crate::model::Sense;

/// 一页词典词条：词 + 它的释义列表。
pub type DictionaryEntries = Vec<(String, Vec<Sense>)>;

/// 等 SQLite 锁的时间，避免与 Server 的只读查询撞成 `SQLITE_BUSY`。
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS words (
    id          INTEGER PRIMARY KEY,
    word        TEXT    NOT NULL,
    translation TEXT    NOT NULL,
    pos         TEXT,
    reading     TEXT
);
CREATE INDEX IF NOT EXISTS words_by_word ON words (word);
CREATE TABLE IF NOT EXISTS contents (
    id       INTEGER PRIMARY KEY,
    initials TEXT,
    pinyin   TEXT,
    word     TEXT NOT NULL,
    reading  TEXT
);
CREATE INDEX IF NOT EXISTS contents_by_word ON contents (word);
";

/// 新建一份空的 `.db` 词典（含 `words` / `contents` 两张表和索引）；已存在时报错。
pub fn create_database(path: &Path) -> Result<(), TranslateError> {
    if path.exists() {
        return Err(TranslateError::Invalid(format!(
            "词典文件已存在：{}",
            path.display()
        )));
    }
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.execute_batch(SCHEMA)?;
    Ok(())
}

/// 按关键字（匹配词或译文，子串、大小写不敏感由 SQLite LIKE 决定）分页列出 `.db` 词典的词条。
/// 返回 `(总词数, 当前页的 (词, 释义列表))`。
pub fn list_database_entries(
    path: &Path,
    query: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<(usize, DictionaryEntries), TranslateError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let has_reading = column_exists(&connection, "words", "reading")?;
    let query = query
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(|query| format!("%{}%", escape_like(query)));
    let total: i64 = match &query {
        Some(pattern) => connection.query_row(
            "SELECT COUNT(DISTINCT word) FROM words WHERE word LIKE ?1 ESCAPE '\\' OR translation LIKE ?1 ESCAPE '\\'",
            [pattern],
            |row| row.get(0),
        )?,
        None => connection.query_row("SELECT COUNT(DISTINCT word) FROM words", [], |row| {
            row.get(0)
        })?,
    };
    let offset = offset as i64;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let words: Vec<String> = match &query {
        Some(pattern) => {
            let mut statement = connection.prepare(
                "SELECT DISTINCT word FROM words WHERE word LIKE ?1 ESCAPE '\\' OR translation LIKE ?1 ESCAPE '\\' ORDER BY word LIMIT ?2 OFFSET ?3",
            )?;
            let rows = statement.query_map(params![pattern, limit, offset], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        }
        None => {
            let mut statement = connection
                .prepare("SELECT DISTINCT word FROM words ORDER BY word LIMIT ?1 OFFSET ?2")?;
            let rows = statement.query_map(params![limit, offset], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        }
    };
    let sql = if has_reading {
        "SELECT translation, pos, reading FROM words WHERE word = ?1 ORDER BY id"
    } else {
        "SELECT translation, pos, NULL FROM words WHERE word = ?1 ORDER BY id"
    };
    let mut entries = Vec::with_capacity(words.len());
    for word in words {
        let mut statement = connection.prepare(sql)?;
        let rows = statement.query_map([&word], |row| {
            Ok(Sense {
                pos: normalize(row.get::<_, Option<String>>(1)?),
                text: row.get(0)?,
                reading: normalize(row.get::<_, Option<String>>(2)?),
            })
        })?;
        let senses: Vec<Sense> = rows.collect::<Result<_, _>>()?;
        entries.push((word, senses));
    }
    Ok((usize::try_from(total).unwrap_or(0), entries))
}

/// 替换一个词的全部释义（也用于新增词）；`old_word` 给了就先把旧词的词条删掉（改名）。
/// 每次保存会重写 `contents` 里该词的一条索引行；`pinyin` 留空时索引行不带拼音。
pub fn save_database_entry(
    path: &Path,
    old_word: Option<&str>,
    word: &str,
    senses: &[Sense],
    pinyin: Option<&str>,
) -> Result<(), TranslateError> {
    let word = word.trim();
    if word.is_empty() {
        return Err(TranslateError::Invalid("词条不能为空".to_owned()));
    }
    if senses.is_empty() {
        return Err(TranslateError::Invalid(
            "至少要有一条释义；要删词请用删除词条".to_owned(),
        ));
    }
    for sense in senses {
        if sense.text.trim().is_empty() {
            return Err(TranslateError::Invalid("释义文本不能为空".to_owned()));
        }
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    ensure_schema(&connection)?;
    let words_reading = column_exists(&connection, "words", "reading")?;
    let contents_reading = column_exists(&connection, "contents", "reading")?;
    let transaction = connection.transaction()?;
    if let Some(old_word) = old_word
        .map(str::trim)
        .filter(|old| !old.is_empty() && *old != word)
    {
        delete_word(&transaction, old_word)?;
    }
    delete_word(&transaction, word)?;
    {
        let sql = if words_reading {
            "INSERT INTO words (word, translation, pos, reading) VALUES (?1, ?2, ?3, ?4)"
        } else {
            "INSERT INTO words (word, translation, pos) VALUES (?1, ?2, ?3)"
        };
        let mut statement = transaction.prepare(sql)?;
        for sense in senses {
            let text = sense.text.trim();
            let pos = sense
                .pos
                .as_deref()
                .map(str::trim)
                .filter(|pos| !pos.is_empty());
            let reading = sense
                .reading
                .as_deref()
                .map(str::trim)
                .filter(|reading| !reading.is_empty());
            if words_reading {
                statement.execute(params![word, text, pos, reading])?;
            } else {
                statement.execute(params![word, text, pos])?;
            }
        }
    }
    let pinyin = pinyin.map(str::trim).filter(|pinyin| !pinyin.is_empty());
    let initials = pinyin.map(initials_of);
    let contents_sql = if contents_reading {
        "INSERT INTO contents (initials, pinyin, word, reading) VALUES (?1, ?2, ?3, ?4)"
    } else {
        "INSERT INTO contents (initials, pinyin, word) VALUES (?1, ?2, ?3)"
    };
    if contents_reading {
        transaction.execute(contents_sql, params![initials, pinyin, word, pinyin])?;
    } else {
        transaction.execute(contents_sql, params![initials, pinyin, word])?;
    }
    transaction.commit()?;
    Ok(())
}

/// 从一个 `.db` 词典里删除词（总表与副表一起删）；这个词本来就不在返回 `false`。
pub fn delete_database_entry(path: &Path, word: &str) -> Result<bool, TranslateError> {
    let word = word.trim();
    if word.is_empty() {
        return Err(TranslateError::Invalid("词条不能为空".to_owned()));
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    ensure_schema(&connection)?;
    let transaction = connection.transaction()?;
    let removed = delete_word(&transaction, word)?;
    transaction.commit()?;
    Ok(removed)
}

fn delete_word(
    transaction: &rusqlite::Transaction<'_>,
    word: &str,
) -> Result<bool, TranslateError> {
    let words = transaction.execute("DELETE FROM words WHERE word = ?1", [word])?;
    let contents = transaction.execute("DELETE FROM contents WHERE word = ?1", [word])?;
    Ok(words > 0 || contents > 0)
}

fn ensure_schema(connection: &Connection) -> Result<(), TranslateError> {
    connection.execute_batch(SCHEMA)?;
    Ok(())
}

fn column_exists(
    connection: &Connection,
    table: &str,
    column: &str,
) -> Result<bool, TranslateError> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn initials_of(pinyin: &str) -> String {
    pinyin
        .split_whitespace()
        .filter_map(|syllable| syllable.chars().next())
        .collect()
}

fn normalize(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn escape_like(query: &str) -> String {
    query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cloudime-translate-edit-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("dict.db")
    }

    fn sense(text: &str, pos: Option<&str>) -> Sense {
        Sense {
            pos: pos.map(str::to_owned),
            text: text.to_owned(),
            reading: None,
        }
    }

    #[test]
    fn creates_lists_saves_and_deletes_entries() {
        let path = scratch("crud");
        create_database(&path).unwrap();
        assert!(create_database(&path).is_err());
        save_database_entry(
            &path,
            None,
            "云朵",
            &[sense("cloud", Some("n.")), sense("cloudlet", None)],
            Some("yun duo"),
        )
        .unwrap();
        save_database_entry(&path, None, "开发", &[sense("develop", Some("v."))], None).unwrap();

        let glossary = crate::Glossary::open(&path).unwrap();
        assert_eq!(glossary.lookup("云朵").unwrap().len(), 2);
        drop(glossary);

        let (total, entries) = list_database_entries(&path, None, 0, 10).unwrap();
        assert_eq!(total, 2);
        assert_eq!(entries.len(), 2);
        let (total, entries) = list_database_entries(&path, Some("cloud"), 0, 10).unwrap();
        assert_eq!(total, 1);
        assert_eq!(entries[0].0, "云朵");

        save_database_entry(
            &path,
            Some("云朵"),
            "雲朵",
            &[sense("cloud", Some("n."))],
            Some("yun duo"),
        )
        .unwrap();
        let glossary = crate::Glossary::open(&path).unwrap();
        assert!(glossary.lookup("云朵").is_none());
        assert_eq!(glossary.lookup("雲朵").unwrap().len(), 1);
        drop(glossary);

        assert!(delete_database_entry(&path, "雲朵").unwrap());
        assert!(!delete_database_entry(&path, "雲朵").unwrap());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
