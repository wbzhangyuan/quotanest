//! 宿主解释时区，领域层仍只接收 UTC 日界线。
use chrono::{DateTime, Utc};
use jiff::{Timestamp, tz::TimeZone};

pub fn validate(time_zone: Option<&str>) -> Result<(), String> {
    if let Some(name) = time_zone {
        TimeZone::get(name).map_err(|_| format!("不支持的时区：{name}"))?;
    }
    Ok(())
}

pub fn day_start(now: DateTime<Utc>, time_zone: Option<&str>) -> DateTime<Utc> {
    let zone = time_zone
        .and_then(|name| TimeZone::get(name).ok())
        .unwrap_or_else(TimeZone::system);
    let start = Timestamp::from_second(now.timestamp())
        .expect("当前时间在时区库支持范围内")
        .to_zoned(zone)
        .start_of_day()
        .expect("当前日期必定包含当前时刻")
        .timestamp();
    DateTime::from_timestamp(start.as_second(), 0).expect("日界线在 chrono 支持范围内")
}
