//! Schema and data migrations for databases created by earlier releases.
//!
//! Each functional migration lives in its own submodule; [`run_mysql`] / [`run_sqlite`]
//! run the schema-ensure-time pipeline after the base DDL in [`super::ddl`] created
//! missing tables. Every step checks what already exists, so fresh databases skip
//! through cheaply and partially-migrated ones converge.

mod context_turn;
mod message_record;
mod privilege_auth;
mod rate_limit;
mod role_avatar;

use sqlx::mysql::MySqlConnection;
use sqlx::sqlite::SqliteConnection;

use crate::error::Result;

/// Runs every MySQL schema/data migration, in order, after the base DDL is ensured.
pub(crate) async fn run_mysql(conn: &mut MySqlConnection) -> Result<()> {
    privilege_auth::ensure_columns_mysql(conn).await?;
    rate_limit::ensure_schema_mysql(conn).await?;
    context_turn::ensure_columns_mysql(conn).await?;
    message_record::ensure_columns_mysql(conn).await?;
    super::migration_task::tracked(
        "迁移旧角色头像（MySQL）",
        role_avatar::migrate_table_mysql(conn),
    )
    .await?;
    Ok(())
}

/// Runs every SQLite schema/data migration, in order, after the base DDL is ensured.
pub(crate) async fn run_sqlite(conn: &mut SqliteConnection) -> Result<()> {
    privilege_auth::ensure_columns_sqlite(conn).await?;
    rate_limit::ensure_schema_sqlite(conn).await?;
    context_turn::ensure_columns_sqlite(conn).await?;
    message_record::ensure_columns_sqlite(conn).await?;
    super::migration_task::tracked(
        "迁移旧角色头像（SQLite）",
        role_avatar::migrate_table_sqlite(conn),
    )
    .await?;
    Ok(())
}
