use chrono::{Local, NaiveDateTime};
use zihuan_core::error::{Error, Result};

pub(crate) fn format_db_timestamp(value: NaiveDateTime) -> String {
    value.format("%Y-%m-%d %H:%M:%S").to_string()
}

pub(crate) fn parse_mysql_timestamp(value: &str) -> Result<NaiveDateTime> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map_err(|err| Error::ValidationError(format!("invalid mysql timestamp '{value}': {err}")))
}

pub(crate) fn parse_sqlite_timestamp(value: &str) -> Result<chrono::DateTime<Local>> {
    let naive = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map_err(|err| {
        Error::ValidationError(format!("invalid sqlite timestamp '{value}': {err}"))
    })?;
    chrono::TimeZone::from_local_datetime(&Local, &naive)
        .single()
        .ok_or_else(|| Error::ValidationError(format!("ambiguous sqlite timestamp '{value}'")))
}

pub(crate) fn parse_sqlite_timestamp_or_now(value: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .unwrap_or_else(|_| Local::now().naive_local())
}

pub(crate) fn sql_like_contains(value: &str) -> String {
    let escaped = value.replace('|', "||").replace('%', "|%").replace('_', "|_");
    format!("%{escaped}%")
}
