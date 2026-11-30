//! Adds the reply-target columns introduced after the first `message_record` release.
//!
//! `reply_to_sender_id` / `reply_to_sender_name` record who a bot message was addressed to,
//! so history rendering can distinguish "the bot said this to FredYakumo" from "the bot said
//! this while FredYakumo happened to be in the group".

use sqlx::mysql::MySqlConnection;
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;

use crate::error::Result;

const COLUMNS_MYSQL: &[(&str, &str)] = &[
    ("reply_to_sender_id", "VARCHAR(64) NULL"),
    ("reply_to_sender_name", "VARCHAR(128) NULL"),
];

const COLUMNS_SQLITE: &[(&str, &str)] =
    &[("reply_to_sender_id", "TEXT NULL"), ("reply_to_sender_name", "TEXT NULL")];

pub(super) async fn ensure_columns_mysql(conn: &mut MySqlConnection) -> Result<()> {
    for (name, definition) in COLUMNS_MYSQL {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.columns \
             WHERE table_schema = DATABASE() AND table_name = 'message_record' AND column_name = ?",
        )
        .bind(name)
        .fetch_one(&mut *conn)
        .await?;
        if exists == 0 {
            sqlx::query(&format!("ALTER TABLE message_record ADD COLUMN {name} {definition}"))
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn ensure_columns_sqlite(conn: &mut SqliteConnection) -> Result<()> {
    let columns = sqlx::query("PRAGMA table_info('message_record')").fetch_all(&mut *conn).await?;
    for (name, definition) in COLUMNS_SQLITE {
        if !columns.iter().any(|row| row.get::<String, _>("name") == *name) {
            sqlx::query(&format!("ALTER TABLE message_record ADD COLUMN {name} {definition}"))
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}
