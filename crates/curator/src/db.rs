//! The embedded SurrealKV store at ./showcase.db, with the schema applied on every open.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use surrealdb::Surreal;
use surrealdb::engine::local::{self, SurrealKv};

use crate::root;

pub type Db = Surreal<local::Db>;

const NS: &str = "showcase";
const DB: &str = "showcase";

/// Open ./showcase.db; when it does not exist yet, rebuild it from data/showcase.surql.
pub async fn open() -> Result<Db> {
    let root = root();
    let path = root.join("showcase.db");
    let fresh = !path.exists();
    let db = connect(&path).await?;
    let dump = root.join("data/showcase.surql");
    if fresh && dump.exists() {
        eprintln!("No showcase.db yet: importing data/showcase.surql");
        db.import(&dump)
            .await
            .context("importing data/showcase.surql")?;
    }
    Ok(db)
}

async fn connect(path: &Path) -> Result<Db> {
    let db: Db = Surreal::new::<SurrealKv>(path.to_string_lossy().as_ref()).await?;
    db.query(format!(
        "DEFINE NAMESPACE IF NOT EXISTS {NS}; USE NS {NS}; DEFINE DATABASE IF NOT EXISTS {DB};"
    ))
    .await?
    .check()?;
    db.use_ns(NS).use_db(DB).await?;
    let schema = std::fs::read_to_string(root().join("schema.surql"))?;
    db.query(schema)
        .await?
        .check()
        .context("applying schema.surql")?;
    Ok(db)
}

pub async fn import_fresh() -> Result<()> {
    let root = root();
    let path = root.join("showcase.db");
    let dump = root.join("data/showcase.surql");
    if !dump.exists() {
        bail!("{} does not exist", dump.display());
    }
    if path.exists() {
        std::fs::remove_dir_all(&path)?;
    }
    let db = connect(&path).await?;
    db.import(&dump).await?;
    let n = q(&db, "RETURN count(SELECT id FROM project);").await?;
    println!("Imported {n} projects into showcase.db");
    Ok(())
}

/// Write every record as one `UPSERT … CONTENT …;` line, sorted by id, so the dump diffs well in git.
/// The schema lives in schema.surql and is applied on open, so the dump holds data only.
pub async fn export_dump(db: &Db, path: &Path) -> Result<()> {
    use surrealdb::types::{ToSql, Value as SValue};
    let mut out = String::from(
        "-- The showcase database, written by `curator export` (one record per line; schema in ../schema.surql).\n\
         -- `curator import` rebuilds ./showcase.db from this file.\n\nOPTION IMPORT;\n",
    );
    for table in ["meta", "tag", "project"] {
        let mut r = db
            .query(format!("SELECT * FROM {table} ORDER BY id;"))
            .await?
            .check()?;
        let rows = r.take::<SValue>(0)?;
        let SValue::Array(rows) = rows else {
            bail!("SELECT {table} returned no array")
        };
        out += &format!("\n-- {table}\n");
        for mut row in rows.into_vec() {
            let SValue::Object(obj) = &mut row else {
                continue;
            };
            let Some(id) = obj.remove("id") else { continue };
            out += &format!("UPSERT {} CONTENT {};\n", id.to_sql(), row.to_sql());
        }
    }
    std::fs::write(path, out)?;
    Ok(())
}

/// Run SurrealQL and return the last statement's result as JSON; any failing statement is an error.
pub async fn q(db: &Db, sql: &str) -> Result<Value> {
    let mut r = db.query(sql).await?;
    let n = r.num_statements();
    let mut errors = r.take_errors();
    if let Some(i) = errors.keys().min().copied() {
        let e = errors.remove(&i).unwrap();
        bail!("statement {} of {sql:?}: {e}", i + 1);
    }
    if n == 0 {
        return Ok(Value::Null);
    }
    Ok(r.take::<surrealdb::types::Value>(n - 1)?.into_json_value())
}

/// A record id literal, `table:`key`` (keys are repository names and tag ids).
pub fn rid(table: &str, key: &str) -> String {
    assert!(!key.contains('`'), "record key with a backtick: {key}");
    format!("{table}:`{key}`")
}

pub async fn apply_tags(db: &Db, tags: &[model::Tag]) -> Result<()> {
    let mut sql = String::new();
    for (i, t) in tags.iter().enumerate() {
        let content = json!({ "label": t.label, "description": t.description, "ord": i });
        sql += &format!("UPSERT {} CONTENT {content};\n", rid("tag", &t.id));
    }
    q(db, &sql).await?;
    Ok(())
}
