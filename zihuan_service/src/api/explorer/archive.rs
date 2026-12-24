use super::{library_rdb, render_bad_request, RelationalDbConnection};
use futures_util::TryStreamExt;
use salvo::prelude::*;
use serde_json::{json, Value};
use sqlx::{Column, Executor, Row};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, Write};
use std::sync::{LazyLock, Mutex};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use zihuan_core::database::ddl;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const ENTRY: &str = "zihuan-v1.jsonl";
type ArchiveResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

static ACTIVE: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(Default::default);

struct Transfer(String);

impl Drop for Transfer {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().remove(&self.0);
    }
}

impl Transfer {
    fn start(id: String) -> ArchiveResult<Self> {
        let mut active = ACTIVE.lock().unwrap();
        if active.contains_key(&id) {
            return Err("该库正在导入或导出".into());
        }
        active.insert(id.clone(), Value::Null);
        Ok(Self(id))
    }

    fn report(
        &self,
        table: &str,
        index: usize,
        count: usize,
        done: i64,
        total: i64,
        offset: Option<u64>,
    ) {
        let fraction = done as f64 / total.max(1) as f64;
        let percent = ((index as f64 + fraction) * 99.0 / count as f64) as usize;
        ACTIVE.lock().unwrap().insert(
            self.0.clone(),
            json!({ "table": table, "percent": percent, "done": done, "total": total, "offset": offset }),
        );
    }
}

#[handler]
pub async fn progress(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("library_id").unwrap_or_default();
    res.render(Json(ACTIVE.lock().unwrap().get(&id).cloned()));
}

#[handler]
pub async fn export_zip(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("library_id").unwrap_or_default();
    match transfer(id, None).await {
        Ok(file) => {
            let Ok(metadata) = file.metadata() else {
                return render_bad_request(res, "无法获取备份大小".into());
            };
            res.add_header("X-Archive-Size", metadata.len().to_string(), true).ok();
            res.add_header("Content-Type", "application/zip", true).ok();
            res.add_header("Cache-Control", "no-store", true).ok();
            res.stream(ReaderStream::with_capacity(tokio::fs::File::from_std(file), 128 * 1024));
        }
        Err(error) => render_bad_request(res, error.to_string()),
    }
}

#[handler]
pub async fn import_zip(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("library_id").unwrap_or_default();
    if req.headers().get("content-type").and_then(|value| value.to_str().ok())
        != Some("application/zip")
    {
        return render_bad_request(res, "请选择 ZIP 文件".into());
    }
    match transfer(id, Some(req)).await {
        Ok(_) => res.render(Json(json!({"ok": true}))),
        Err(error) => render_bad_request(res, error.to_string()),
    }
}

async fn transfer(id: String, input: Option<&mut Request>) -> ArchiveResult<std::fs::File> {
    let job = Transfer::start(id)?;
    let importing = input.is_some();
    let mut position = None;
    let mut temp = tempfile::tempfile()?;
    if let Some(req) = input {
        let split = req.query::<bool>("split").unwrap_or(false);
        let mut uploaded = 0u64;
        let mut upload = tokio::fs::File::from_std(temp);
        let mut body = req.take_body();
        while let Some(frame) = body.try_next().await? {
            if let Ok(chunk) = frame.into_data() {
                upload.write_all(&chunk).await?;
                if split {
                    let previous = uploaded;
                    uploaded += chunk.len() as u64;
                    if uploaded >> 20 != previous >> 20 {
                        ACTIVE
                            .lock()
                            .unwrap()
                            .insert(job.0.clone(), json!({ "uploaded": uploaded }));
                    }
                }
            }
        }
        upload.flush().await?;
        temp = upload.into_std().await;
        temp.rewind()?;
        if split {
            position = Some(temp.try_clone()?);
        }
    }
    let connection = library_rdb(&job.0).await.map_err(|error| error.to_string())?;
    macro_rules! run {
        ($config:expr, $ddl:expr, $cast:literal) => {{
            let pool = $config.pool.as_ref().ok_or("数据库不可用")?;
            let mut tx = pool.begin().await?;
            let mut tables = Vec::new();
            for (ddl, _) in $ddl {
                let name = ddl
                    .strip_prefix("CREATE TABLE IF NOT EXISTS ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .ok_or("无法识别项目表")?;
                let sql = format!("SELECT * FROM `{name}` LIMIT 0");
                let schema = (&mut *tx).describe(&sql).await?;
                let mut columns: Vec<String> =
                    schema.columns().iter().map(|col| col.name().to_owned()).collect();
                columns.sort();
                tables.push((name, columns));
            }
            if importing {
                let mut archive = ZipArchive::new(&mut temp)?;
                if archive.len() != 1 {
                    return Err("无效的项目备份".into());
                }
                let file = archive.by_name(ENTRY)?;
                let mut lines = BufReader::new(file).lines();
                for (name, _) in tables.iter().rev() {
                    sqlx::query(&format!("DELETE FROM `{name}`")).execute(&mut *tx).await?;
                }
                for (index, (name, columns)) in tables.iter().enumerate() {
                    let header = lines.next().ok_or("缺少数据表")??;
                    let (table, fields, total): (String, Vec<String>, i64) =
                        serde_json::from_str(&header)?;
                    if table != *name || &fields != columns || total < 0 {
                        return Err(format!("表结构不匹配 {name}").into());
                    }
                    let names = columns
                        .iter()
                        .map(|col| format!("`{}`", col.replace('`', "``")))
                        .collect::<Vec<_>>()
                        .join(",");
                    let marks = vec!["?"; columns.len()].join(",");
                    let sql = format!("INSERT INTO `{name}` ({names}) VALUES ({marks})");
                    job.report(
                        name,
                        index,
                        tables.len(),
                        0,
                        total,
                        position.as_mut().and_then(|file| file.stream_position().ok()),
                    );
                    let mut parents = Vec::new();
                    let step = columns.iter().position(|col| col == "step_id");
                    let parent = columns.iter().position(|col| col == "parent_step_id");
                    for row in 0..total {
                        let line = lines.next().ok_or("数据不完整")??;
                        let values: Vec<Option<String>> = serde_json::from_str(&line)?;
                        if values.len() != columns.len() {
                            return Err("列数不匹配".into());
                        }
                        let mut values = values;
                        if *name == "qq_chat_context_step" {
                            if let (Some(step), Some(parent)) = (step, parent) {
                                if let Some(id) = values[parent].take() {
                                    parents.push((id, values[step].clone()));
                                }
                            }
                        }
                        let mut query = sqlx::query(&sql);
                        for (col, value) in columns.iter().zip(values) {
                            query = if col == "image_data" {
                                query.bind(value.map(hex::decode).transpose()?)
                            } else {
                                query.bind(value)
                            };
                        }
                        query.execute(&mut *tx).await?;
                        if row % 100 == 0 {
                            job.report(
                                name,
                                index,
                                tables.len(),
                                row + 1,
                                total,
                                position.as_mut().and_then(|file| file.stream_position().ok()),
                            );
                        }
                    }
                    for (parent, step) in parents {
                        sqlx::query(
                            "UPDATE qq_chat_context_step SET parent_step_id = ? WHERE step_id = ?",
                        )
                        .bind(parent)
                        .bind(step)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
                if lines.next().is_some() {
                    return Err("备份损坏或包含多余数据".into());
                }
                tx.commit().await?;
                drop(lines);
                drop(archive);
                Ok(temp)
            } else {
                let mut zip = ZipWriter::new(&mut temp);
                zip.start_file(
                    ENTRY,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated)
                        .large_file(true),
                )?;
                for (index, (name, columns)) in tables.iter().enumerate() {
                    let total: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM `{name}`"))
                        .fetch_one(&mut *tx)
                        .await?;
                    let header = serde_json::to_string(&(name, columns, total))?;
                    writeln!(zip, "{header}")?;
                    let fields = columns
                        .iter()
                        .map(|col| {
                            let field = col.replace('`', "``");
                            if col == "image_data" {
                                "image_data".to_owned()
                            } else {
                                format!("CAST(`{field}` AS {})", $cast)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    let sql = format!("SELECT {fields} FROM `{name}`");
                    let mut rows = sqlx::query(&sql).fetch(&mut *tx);
                    let mut done = 0;
                    job.report(name, index, tables.len(), done, total, None);
                    while let Some(row) = rows.try_next().await? {
                        let mut values = Vec::new();
                        for (pos, col) in columns.iter().enumerate() {
                            values.push(if col == "image_data" {
                                row.try_get::<Option<Vec<u8>>, _>(pos)?.map(hex::encode)
                            } else {
                                row.try_get::<Option<String>, _>(pos)?
                            });
                        }
                        let line = serde_json::to_string(&values)?;
                        writeln!(zip, "{line}")?;
                        done += 1;
                        if done % 100 == 0 {
                            job.report(name, index, tables.len(), done, total, None);
                        }
                    }
                    if done != total {
                        return Err("数据已变化，请重新导出".into());
                    }
                }
                tx.commit().await?;
                zip.finish()?;
                temp.rewind()?;
                Ok(temp)
            }
        }};
    }
    match connection {
        RelationalDbConnection::MySql(config) => {
            run!(config, ddl::MYSQL_TABLES, "CHAR CHARACTER SET utf8mb4")
        }
        RelationalDbConnection::Sqlite(config) => run!(config, ddl::SQLITE_TABLES, "TEXT"),
    }
}
