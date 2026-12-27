//! SQLite for plugins (the SDK's `sqlite` feature): history and searches that
//! `ctx.store()` isn't made for. The plugin asks for it in its Cargo.toml:
//!
//! ```toml
//! [dependencies]
//! csrs = { features = ["sqlite"] }
//! ```
//!
//! ```ignore
//! #[on_load]
//! fn load(ctx: &mut Ctx) -> Result<()> {
//!     // Each step runs once per database, in order: add steps, never change old ones.
//!     ctx.db().setup(&["create table kills (steamid integer, weapon text, at integer)"])
//! }
//!
//! ctx.db().execute("insert into kills values (?, ?, ?)", params![p.steamid(), "ak47", unix_now()])?;
//! ctx.db().query("select weapon, count(*) as n from kills where steamid = ? group by weapon order by n desc",
//!     params![p.steamid()], "favourites", &p.slot())?;
//!
//! #[derive(Deserialize)]
//! struct Row { weapon: String, n: i64 }
//!
//! #[handler]
//! fn favourites(ctx: &mut Ctx, answer: Answer<Row, i32>) -> Result<()> {
//!     let slot = answer.about;
//!     for row in answer.rows()? { .. }
//!     Ok(())
//! }
//! ```
//!
//! The database is `data.db` in the plugin's data folder. Everything runs on
//! one thread of the plugin, in the order it was asked for: the game never
//! waits for the disk, and answers come to a `#[handler]` in a later frame.
//! What was asked for before an unload (or a stop) is still done.
//!
//! Once a day the thread also writes a whole copy (`data.db.copy`), which the
//! supervisor's daily backup keeps: a database in use can't be copied file by file.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use csrs_abi::manifest::folder;
use rusqlite::types::ValueRef;
use serde::{Deserialize, Serialize};

use crate::{Error, Poster, Result, private};

/// A value given to a statement's `?` ([`crate::params!`] makes them).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

macro_rules! from {
    ($($t:ty => |$v:ident| $e:expr;)*) => { $(impl From<$t> for Value { fn from($v: $t) -> Value { $e } })* };
}
from! {
    i64 => |v| Value::Int(v);
    i32 => |v| Value::Int(v.into());
    u32 => |v| Value::Int(v.into());
    // SQLite's integers are signed; a SteamID64 fits.
    u64 => |v| Value::Int(v as i64);
    usize => |v| Value::Int(v as i64);
    bool => |v| Value::Int(v.into());
    f64 => |v| Value::Real(v);
    f32 => |v| Value::Real(v.into());
    &str => |v| Value::Text(v.into());
    &String => |v| Value::Text(v.clone());
    String => |v| Value::Text(v);
    Vec<u8> => |v| Value::Blob(v);
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Value {
        v.map_or(Value::Null, Into::into)
    }
}

impl rusqlite::ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::ToSqlOutput::Borrowed;
        Ok(Borrowed(match self {
            Value::Null => ValueRef::Null,
            Value::Int(v) => ValueRef::Integer(*v),
            Value::Real(v) => ValueRef::Real(*v),
            Value::Text(v) => ValueRef::Text(v.as_bytes()),
            Value::Blob(v) => ValueRef::Blob(v),
        }))
    }
}

/// The values of a statement's `?`s, in order: `params![p.steamid(), "ak47", 3]`.
/// Never put a value into the SQL text itself.
#[macro_export]
macro_rules! params {
    ($($v:expr),* $(,)?) => { ::std::vec![$($crate::db::Value::from($v)),*] };
}

/// What a [`Db::query`] found, for its handler: rows as `T` (a struct with the
/// columns' names), and what the query was `about`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer<T, A = ()> {
    rows: Vec<T>,
    error: Option<String>,
    /// What was passed to [`Db::query`] (a slot, a steamid).
    pub about: A,
}

impl<T, A> Answer<T, A> {
    /// The rows, or why the query failed.
    pub fn rows(self) -> Result<Vec<T>> {
        match self.error {
            None => Ok(self.rows),
            Some(e) => Err(Error(e)),
        }
    }
}

type Job = Box<dyn FnOnce(&mut Option<rusqlite::Connection>) + Send>;

/// Where the database's thread takes its work; `None`: not started.
static QUEUE: Mutex<Option<Sender<Job>>> = Mutex::new(None);

/// Lets the thread finish what it was asked for and end (`private::THREADS` joins it).
pub(crate) fn close() {
    QUEUE.lock().unwrap_or_else(|p| p.into_inner()).take();
}

/// The plugin's database (`ctx.db()`).
#[derive(Debug, Clone)]
pub struct Db {
    pub(crate) path: PathBuf,
}

impl Db {
    fn ask(&self, job: Job) -> Result<()> {
        if private::shutting_down() {
            return Err(Error::msg("the plugin is unloading: the database is closed"));
        }
        let mut queue = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
        if queue.is_none() {
            let (tx, rx) = channel();
            let path = self.path.clone();
            let thread = std::thread::Builder::new().name("csrs-db".into()).spawn(move || run(&path, rx))?;
            private::THREADS.lock().unwrap_or_else(|p| p.into_inner()).push(thread);
            *queue = Some(tx);
        }
        let sent = queue.as_ref().is_some_and(|q| q.send(job).is_ok());
        if sent { Ok(()) } else { Err(Error::msg("the database's thread is gone")) }
    }

    /// Brings the database's tables up to date: the steps it hasn't had yet
    /// run in order, each at most once ever, all or none of them. To change a
    /// table later add a step; an old one is never run again, so editing it
    /// changes nothing. If a step fails (logged) the database isn't used at
    /// all until the plugin loads again. Call it first, in `#[on_load]`.
    pub fn setup(&self, steps: &[&str]) -> Result<()> {
        let steps: Vec<String> = steps.iter().map(|s| s.to_string()).collect();
        self.ask(Box::new(move |db| {
            let Some(c) = db else { return };
            if let Err(e) = migrate(c, &steps) {
                crate::error!("database: setup failed, it isn't used: {e}");
                *db = None;
            }
        }))
    }

    /// Runs one statement that answers nothing (insert, update, delete). A
    /// failure is logged with the statement.
    pub fn execute(&self, sql: &str, params: Vec<Value>) -> Result<()> {
        self.execute_all(vec![(sql.to_string(), params)])
    }

    /// Several statements as one: all of them happen, or none.
    pub fn execute_all(&self, statements: Vec<(String, Vec<Value>)>) -> Result<()> {
        self.ask(Box::new(move |db| {
            let Some(c) = db else { return crate::warn!("database: closed; not done: {}", first(&statements)) };
            let done = (|| {
                let t = c.transaction()?;
                for (sql, params) in &statements {
                    t.prepare_cached(sql)?.execute(rusqlite::params_from_iter(params))?;
                }
                t.commit()
            })();
            if let Err(e) = done {
                crate::error!("database: {e}: {}", first(&statements));
            }
        }))
    }

    /// Asks for rows: `#[handler] fn <handler>(ctx, answer: Answer<Row, A>)`
    /// gets them in a later frame, with `about` as it was given (who asked).
    pub fn query<A: Serialize>(&self, sql: &str, params: Vec<Value>, handler: &str, about: &A) -> Result<()> {
        // To MessagePack and back as itself: the thread doesn't know `A`.
        let about: rmpv::Value = rmpv::ext::to_value(about).map_err(|e| Error(e.to_string()))?;
        let (sql, handler, poster) = (sql.to_string(), handler.to_string(), Poster { plugin: private::plugin_id() });
        self.ask(Box::new(move |db| {
            let found = match db {
                Some(c) => rows(c, &sql, &params).map_err(|e| format!("database: {e}: {sql}")),
                None => Err("database: closed".to_string()),
            };
            let (rows, error) = match found {
                Ok(rows) => (rows, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            if let Err(e) = poster.post(&handler, &Answer { rows, error, about }) {
                crate::error!("database: the answer for '{handler}': {}", e.message());
            }
        }))
    }
}

fn first(statements: &[(String, Vec<Value>)]) -> &str {
    statements.first().map_or("", |(sql, _)| sql)
}

/// The rows as maps from the columns' names.
fn rows(c: &rusqlite::Connection, sql: &str, params: &[Value]) -> rusqlite::Result<Vec<rmpv::Value>> {
    let mut st = c.prepare_cached(sql)?;
    let names: Vec<rmpv::Value> = st.column_names().into_iter().map(rmpv::Value::from).collect();
    let mut found = st.query(rusqlite::params_from_iter(params))?;
    let mut out = Vec::new();
    while let Some(row) = found.next()? {
        let value = |i| -> rusqlite::Result<rmpv::Value> {
            Ok(match row.get_ref(i)? {
                ValueRef::Null => rmpv::Value::Nil,
                ValueRef::Integer(v) => v.into(),
                ValueRef::Real(v) => v.into(),
                ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned().into(),
                ValueRef::Blob(v) => v.into(),
            })
        };
        let fields: rusqlite::Result<Vec<_>> = names.iter().enumerate().map(|(i, n)| Ok((n.clone(), value(i)?))).collect();
        out.push(rmpv::Value::Map(fields?));
    }
    Ok(out)
}

/// Runs the steps after the ones `user_version` says it had.
fn migrate(c: &mut rusqlite::Connection, steps: &[String]) -> rusqlite::Result<()> {
    let t = c.transaction()?;
    let had: usize = t.query_row("pragma user_version", [], |r| r.get::<_, i64>(0))?.max(0) as usize;
    for step in steps.iter().skip(had) {
        t.execute_batch(step)?;
    }
    if steps.len() > had {
        t.pragma_update(None, "user_version", steps.len() as i64)?;
    }
    t.commit()
}

fn open(path: &Path) -> std::result::Result<rusqlite::Connection, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let open = || {
        let c = rusqlite::Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        // A crash loses at most the last statements, never the file.
        c.pragma_update(None, "journal_mode", "wal")?;
        c.pragma_update(None, "synchronous", "normal")?;
        Ok(c)
    };
    open().map_err(|e: rusqlite::Error| format!("{}: {e}", path.display()))
}

/// How old the whole copy may get.
const COPY_EVERY: std::time::Duration = std::time::Duration::from_secs(20 * 3600);

/// The database's thread, until the queue closes.
fn run(path: &Path, jobs: Receiver<Job>) {
    let mut db = open(path).map_err(|e| crate::error!("database: {e}: it isn't used")).ok();
    while let Ok(job) = jobs.recv() {
        job(&mut db);
        if let Some(c) = &db
            && let Err(e) = copy(c, path)
        {
            crate::warn!("database: no copy for the backup: {e}");
        }
    }
}

/// Writes the whole database next to it if the copy there is too old.
fn copy(c: &rusqlite::Connection, path: &Path) -> std::result::Result<(), String> {
    let to = path.with_file_name(folder::DB_COPY);
    let age = std::fs::metadata(&to).and_then(|m| m.modified()).ok().map(|t| t.elapsed().unwrap_or_default());
    if age.is_some_and(|a| a < COPY_EVERY) {
        return Ok(());
    }
    let new = to.with_extension("new");
    // Left by a process that was killed while writing it.
    let _ = std::fs::remove_file(&new);
    c.execute("vacuum into ?", [new.to_string_lossy()]).map_err(|e| e.to_string())?;
    std::fs::rename(&new, &to).map_err(|e| e.to_string())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing::TestServer;

    #[derive(Debug, Deserialize)]
    struct Row {
        weapon: String,
        n: i64,
        best: Option<u64>,
    }

    static GOT: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[crate::handler]
    fn db_answer(_ctx: &mut crate::Ctx, answer: Answer<Row, (i32, String)>) -> Result<()> {
        let who = answer.about.clone();
        for r in answer.rows()? {
            GOT.lock().unwrap().push(format!("{who:?} {} {} {:?}", r.weapon, r.n, r.best));
        }
        Ok(())
    }

    const STEPS: &[&str] = &["create table kills (steamid integer, weapon text)", "alter table kills add column dist real"];

    #[test]
    fn statements_and_answers() {
        let t = TestServer::start();
        GOT.lock().unwrap().clear();
        let id = 76561198000000001u64;
        let ask = |sql: &str| {
            t.run(|ctx| ctx.db().query(sql, params![id], "db_answer", &(3, "x".to_string()))).unwrap();
            t.wait_for_jobs();
        };
        t.run(|ctx| {
            ctx.db().setup(&STEPS[..1]).unwrap();
            for w in ["ak47", "awp", "ak47"] {
                ctx.db().execute("insert into kills values (?, ?)", params![id, w]).unwrap();
            }
        });
        const COUNT: &str = "select weapon, count(*) as n, max(steamid) as best from kills where steamid = ? group by weapon order by n desc";
        ask(COUNT);
        let want = [format!("(3, \"x\") ak47 2 Some({id})"), format!("(3, \"x\") awp 1 Some({id})")];
        assert_eq!(*GOT.lock().unwrap(), want);
        // Opened again with one more step: only that one runs.
        t.run(|ctx| {
            ctx.db().setup(STEPS).unwrap();
            ctx.db().execute("insert into kills values (?, ?, ?)", params![id, "awp", 1.5]).unwrap();
            // All or none.
            let two = vec![("delete from kills".to_string(), params![]), ("insert into missing values (1)".to_string(), params![])];
            ctx.db().execute_all(two).unwrap();
        });
        GOT.lock().unwrap().clear();
        ask("select weapon, 1 as n, null as best from kills where steamid = ? and dist > 1");
        assert_eq!(*GOT.lock().unwrap(), ["(3, \"x\") awp 1 None"]);
        assert!(t.logs().iter().any(|l| l.contains("no such table: missing")), "{:?}", t.logs());
        // A bad query is the handler's error.
        ask("select nope from kills where steamid = ?");
        assert!(t.logs().iter().any(|l| l.contains("db_answer") && l.contains("nope")), "{:?}", t.logs());
        // The copy for the backup is a whole database.
        let copy = t.run(|ctx| ctx.data_dir()).join(folder::DB_COPY);
        let n: i64 = rusqlite::Connection::open(copy).unwrap().query_row("select count(*) from sqlite_master", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_failed_setup_closes_the_database() {
        let t = TestServer::start();
        t.run(|ctx| {
            ctx.db().setup(&["create table a (x integer)", "not sql"]).unwrap();
            ctx.db().execute("insert into a values (1)", params![]).unwrap();
        });
        t.wait_for_jobs();
        let logs = t.logs();
        assert!(logs.iter().any(|l| l.contains("setup failed")) && logs.iter().any(|l| l.contains("not done: insert into a")), "{logs:?}");
    }
}
