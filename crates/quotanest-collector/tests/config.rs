//! `config.json` 的载入、生成与回写。
//!
//! 全部用临时目录，不碰真实的 `~/.quotanest/`。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quotanest_collector::config::CollectorConfig;
use serde_json::{Map, Value, json};
use tempfile::TempDir;

// ------------------------------------------------------------------ 测试工具

fn temp() -> TempDir {
    TempDir::new().expect("建得出临时目录")
}

fn config_file(directory: &Path) -> PathBuf {
    directory.join(CollectorConfig::FILE_NAME)
}

/// 往配置文件里写一份 JSON。
fn write(directory: &Path, value: &Value) {
    fs::write(config_file(directory), value.to_string()).expect("写得进临时目录");
}

/// 把配置文件读成一个 JSON 对象。
fn read(directory: &Path) -> Map<String, Value> {
    let text = fs::read_to_string(config_file(directory)).expect("配置文件应该在");
    match serde_json::from_str(&text).expect("配置文件应该是合法 JSON") {
        Value::Object(map) => map,
        other => panic!("配置文件应该是一个 JSON 对象，读到 {other}"),
    }
}

fn modified(directory: &Path) -> SystemTime {
    fs::metadata(config_file(directory))
        .expect("配置文件应该在")
        .modified()
        .expect("这个平台读得到修改时间")
}

// ----------------------------------------------------------------- 载入与生成

#[test]
fn 目录里什么都没有时三个字段都生成出来并写盘() {
    let directory = temp();

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(config.token.chars().count(), 24);
    assert_eq!(config.server_id.chars().count(), 12);
    assert_eq!(config.secret.chars().count(), 32);
    assert_eq!(
        Value::Object(read(directory.path())),
        json!({"token": config.token, "serverId": config.server_id, "secret": config.secret}),
    );
}

#[test]
fn 老配置只有token与serverid时补出secret且两个老值不变() {
    let directory = temp();
    write(
        directory.path(),
        &json!({"token": "old-token", "serverId": "old-server"}),
    );

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(config.token, "old-token");
    assert_eq!(config.server_id, "old-server");
    assert_eq!(config.secret.chars().count(), 32);
    // 回写的是整份 JSON，老键必须原样留在里面。
    assert_eq!(
        Value::Object(read(directory.path())),
        json!({"token": "old-token", "serverId": "old-server", "secret": config.secret}),
    );
}

#[test]
fn 本版本不认识的键不会被回写抹掉() {
    let directory = temp();
    write(
        directory.path(),
        &json!({
            "token": "old-token",
            "serverId": "old-server",
            "disabledAgents": ["codex"],
            "future": {"nested": 1},
        }),
    );

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(
        Value::Object(read(directory.path())),
        json!({
            "token": "old-token",
            "serverId": "old-server",
            "disabledAgents": ["codex"],
            "future": {"nested": 1},
            "secret": config.secret,
        }),
    );
}

#[test]
fn secret跨重启稳定再读一次不重新生成也不再写盘() {
    let directory = temp();
    let first = CollectorConfig::load_in(directory.path()).expect("读得出配置");
    let written_at = modified(directory.path());

    let second = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(second.secret, first.secret);
    assert_eq!(second.token, first.token);
    assert_eq!(second.server_id, first.server_id);
    assert_eq!(modified(directory.path()), written_at);
}

/// 文件里有配对令牌与账号标识密钥，同机其他用户不该读得到。
#[cfg(unix)]
#[test]
fn 回写的配置文件只许属主读写() {
    use std::os::unix::fs::PermissionsExt;

    let directory = temp();

    CollectorConfig::load_in(directory.path()).expect("读得出配置");

    let mode = fs::metadata(config_file(directory.path()))
        .expect("配置文件应该在")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// 三个字段齐全、不需要回写的老配置，加载时也要被收紧。
#[cfg(unix)]
#[test]
fn 老配置即使不回写也在加载时收紧为属主读写() {
    use std::os::unix::fs::PermissionsExt;

    let directory = temp();
    write(
        directory.path(),
        &json!({ "token": "t".repeat(24), "serverId": "s".repeat(12), "secret": "k".repeat(32) }),
    );
    let file = config_file(directory.path());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("放宽得了");

    CollectorConfig::load_in(directory.path()).expect("读得出配置");

    let mode = fs::metadata(&file)
        .expect("配置文件应该在")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn secret与token是两个独立的值() {
    let directory = temp();

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_ne!(config.secret, config.token);
}

#[test]
fn 配置文件坏掉时退化成一份新的守护进程照样起得来() {
    let directory = temp();
    fs::write(config_file(directory.path()), "{ 这不是 JSON").expect("写得进临时目录");

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(config.token.chars().count(), 24);
    assert_eq!(
        Value::Object(read(directory.path())),
        json!({"token": config.token, "serverId": config.server_id, "secret": config.secret}),
    );
}

#[test]
fn 键存在但类型不对或是空串时当成缺失重新生成() {
    let directory = temp();
    write(
        directory.path(),
        &json!({"token": "", "serverId": 42, "secret": null}),
    );

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    assert_eq!(config.token.chars().count(), 24);
    assert_eq!(config.server_id.chars().count(), 12);
    assert_eq!(config.secret.chars().count(), 32);
}

// ------------------------------------------------------------------ 另外四条边界

#[test]
fn 根不是json对象时整份当成空的() {
    let directory = temp();
    write(directory.path(), &json!(["token", "serverId"]));

    let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");

    // 数组被整份丢掉，回写的是新生成的三个字段。
    assert_eq!(
        Value::Object(read(directory.path())),
        json!({"token": config.token, "serverId": config.server_id, "secret": config.secret}),
    );
}

#[test]
fn 目录还不存在时会被递归建出来() {
    let directory = temp();
    let nested = directory.path().join("a").join("b");

    let config = CollectorConfig::load_in(&nested).expect("读得出配置");

    assert!(config_file(&nested).exists());
    assert_eq!(read(&nested)["token"], json!(config.token));
}

#[test]
fn 生成的值只用不易混淆的那套字母表() {
    // 去掉了 0/O、1/l/I 这些人工核对时容易看错的字符。
    const ALPHABET: &str = "abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let directory = temp();

    // 一次只生成 68 个字符，撞上某个越界字符的概率太低；多跑几轮才看得出来。
    for _ in 0..40 {
        fs::remove_file(config_file(directory.path())).ok();
        let config = CollectorConfig::load_in(directory.path()).expect("读得出配置");
        for value in [&config.token, &config.server_id, &config.secret] {
            assert!(
                value.chars().all(|character| ALPHABET.contains(character)),
                "{value} 里有字母表之外的字符"
            );
        }
    }
}

#[test]
fn 默认目录是主目录下的点quotanest() {
    let directory = CollectorConfig::directory();

    assert!(
        directory.ends_with(".quotanest"),
        "配置目录应当是 <home>/.quotanest，实际是 {}",
        directory.display()
    );
    assert_eq!(CollectorConfig::file(), directory.join("config.json"));
    assert_eq!(CollectorConfig::FILE_NAME, "config.json");
}
