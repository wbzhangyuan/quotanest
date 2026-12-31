//! 持久化。

// `<appData>/store.sqlite`：唯一的落盘实现，一个端口方法一个事务。
pub mod sqlite_store;

// 旧的 `store.json` 只剩解析：首次打开 sqlite 时一次性导入，此后再不读、再不写。
pub mod json_archive;

pub use self::json_archive::{JSON_FILE_NAME, ParsedArchive, parse_archive};
pub use self::sqlite_store::{OnCorrupt, SqliteStore, SqliteStoreOptions, StoreError};
