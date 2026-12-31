//! 把线协议导出成 JSON Schema 与 TypeScript 类型。
//!
//! ```sh
//! cargo run -p quotanest-protocol --bin export-schema
//! ```
//!
//! 输出落在仓库根的 `protocol/schema/` 与 `protocol/ts/`，两者都入库；
//! 重新导出必须是幂等的（`git diff --exit-code protocol/schema` 为空）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use quotanest_protocol::{Beacon, HudEvent, Message, UsageReport};
use schemars::{JsonSchema, schema_for};
use ts_rs::{Config, TS};

/// 仓库根：本 crate 在 `crates/quotanest-protocol`，上溯两级。
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// 写文件：缩进两格、末尾一个换行；内容没变就不动文件的 mtime。
fn write_if_changed(path: &Path, contents: &str) -> io::Result<()> {
    if let Ok(existing) = fs::read_to_string(path)
        && existing == contents
    {
        println!("  = {}", path.display());
        return Ok(());
    }
    fs::write(path, contents)?;
    println!("  > {}", path.display());
    Ok(())
}

/// 导出一份 JSON Schema。
fn write_schema<T: JsonSchema>(dir: &Path, file_name: &str) -> io::Result<()> {
    let schema = schema_for!(T);
    let mut text = serde_json::to_string_pretty(&schema).expect("schema 一定可序列化");
    text.push('\n');
    write_if_changed(&dir.join(file_name), &text)
}

/// 导出一个类型及其全部依赖的 TypeScript 声明。
fn write_ts<T: TS + ?Sized + 'static>(cfg: &Config) -> io::Result<()> {
    <T as TS>::export_all(cfg).expect("TS 声明一定可生成");
    println!("  > {}", <T as TS>::ident(cfg));
    Ok(())
}

fn main() -> io::Result<()> {
    let root = repo_root();
    let schema_dir = root.join("protocol/schema");
    let ts_dir = root.join("protocol/ts");
    fs::create_dir_all(&schema_dir)?;
    fs::create_dir_all(&ts_dir)?;

    println!("JSON Schema:");
    write_schema::<UsageReport>(&schema_dir, "usage-report.json")?;
    write_schema::<Message>(&schema_dir, "message.json")?;
    write_schema::<Beacon>(&schema_dir, "beacon.json")?;
    write_schema::<HudEvent>(&schema_dir, "hud-event.json")?;

    // token 计数是 u64，ts-rs 默认把它映射成 bigint；线上是 JSON number，
    // `JSON.parse` 给出的也是 number，所以这里改回 number。
    let cfg = Config::new().with_large_int("number").with_out_dir(&ts_dir);
    println!("TypeScript:");
    write_ts::<UsageReport>(&cfg)?;
    write_ts::<Message>(&cfg)?;
    write_ts::<Beacon>(&cfg)?;
    write_ts::<HudEvent>(&cfg)?;
    Ok(())
}
