//! 控制面类型的 TypeScript 导出，以及「两套改名规则没走样」的那条守门用例。
//!
//! 放在 `tests/` 而不是 `src/` 里的一个 `#[cfg(test)]` 模块，是因为 desktop crate
//! 有一条硬规矩：`src/` 下只有 `platform.rs` 允许出现 `cfg`，验收拿 grep 扫。
//!
//! ```sh
//! grep -rn 'cfg(' apps/desktop/src-tauri/src | grep -v platform.rs   # 必须为空
//! ```

use std::path::{Path, PathBuf};

use quotanest_core::application::{
    AgentStatus as CoreAgentStatus, QUOTA_THRESHOLDS, RuntimeStatus as CoreRuntimeStatus,
};
use quotanest_desktop::types::{DesktopStatus, RuntimeStatus, export_typescript};
use ts_rs::{Config, TS};

/// 仓库根：本 crate 在 `apps/desktop/src-tauri`，上溯三级。
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
}

/// 导出目录，与 protocol 的 `export-schema` 落在同一处。
fn ts_dir() -> PathBuf {
    repo_root().join("protocol").join("ts")
}

/// 造一份字段全非默认值的 core 快照：只要有一个字段忘了搬进镜像，
/// 下面的键集合比较就会露馅。
fn core_status() -> CoreRuntimeStatus {
    CoreRuntimeStatus {
        started: true,
        agents: vec![CoreAgentStatus {
            vendor: "claude".to_string(),
            display_name: "Claude Code".to_string(),
            detected: true,
        }],
        quota_thresholds: QUOTA_THRESHOLDS.to_vec(),
        stale_after_seconds: 900,
    }
}

/// 从一份 ts-rs 生成的类型声明里抽出字段名。
///
/// 声明形如 `export type X = { /** 文档 */ a: boolean, b: Array<Y>, }`：
/// 先去掉 `/* */` 文档块，再按逗号切、取冒号左边。
/// 这些类型里没有内联对象字面量，所以不必处理嵌套的逗号。
fn ts_field_names(decl: &str) -> Vec<String> {
    let open = decl.find('{').expect("声明里一定有 {");
    let close = decl.rfind('}').expect("声明里一定有 }");
    let body = &decl[open + 1..close];

    let mut stripped = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("/*") {
        stripped.push_str(&rest[..start]);
        match rest[start..].find("*/") {
            Some(end) => rest = &rest[start + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    stripped.push_str(rest);

    stripped
        .split(',')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            Some(part.split(':').next()?.trim().to_string())
        })
        .collect()
}

/// core 的 serde 键名从 `#[serde(rename_all)]` 来，镜像的 TS 字段名从
/// `#[ts(rename_all)]` 来——两套规则各走各的。改了一边忘了另一边，前端就会
/// 读到一个永远是 `undefined` 的字段，而 Rust 与 TypeScript 都不会报错。
#[test]
fn mirror_ts_fields_match_core_serde_keys() {
    let json = serde_json::to_value(core_status()).expect("快照一定可序列化");
    let mut core_keys: Vec<String> = json
        .as_object()
        .expect("RuntimeStatus 序列化成对象")
        .keys()
        .cloned()
        .collect();
    core_keys.sort();

    let config = Config::new().with_large_int("number");
    let mut mirror_fields = ts_field_names(&<RuntimeStatus as TS>::decl(&config));
    mirror_fields.sort();

    assert_eq!(core_keys, mirror_fields);
}

/// 嵌套那一层同样要对齐：`agents[]` 的元素类型是各自的 `AgentStatus`。
#[test]
fn mirror_agent_ts_fields_match_core_serde_keys() {
    let json = serde_json::to_value(core_status()).expect("快照一定可序列化");
    let agent = json
        .get("agents")
        .and_then(|agents| agents.get(0))
        .expect("造的快照里有一个 agent");
    let mut core_keys: Vec<String> = agent
        .as_object()
        .expect("AgentStatus 序列化成对象")
        .keys()
        .cloned()
        .collect();
    core_keys.sort();

    let config = Config::new().with_large_int("number");
    let mut mirror_fields = ts_field_names(&<quotanest_desktop::types::AgentStatus as TS>::decl(
        &config,
    ));
    mirror_fields.sort();

    assert_eq!(core_keys, mirror_fields);
}

/// 镜像照着 core 的快照搬，字段值一个不丢。
#[test]
fn mirror_carries_every_field() {
    let mirrored = RuntimeStatus::from(core_status());
    assert!(mirrored.started);
    assert_eq!(mirrored.quota_thresholds, QUOTA_THRESHOLDS.to_vec());
    assert_eq!(mirrored.agents.len(), 1);
    assert_eq!(mirrored.agents[0].vendor, "claude");
    assert_eq!(mirrored.agents[0].display_name, "Claude Code");
    assert!(mirrored.agents[0].detected);
}

/// `DesktopStatus` 与它依赖的两个类型导出到 `protocol/ts/`。
///
/// 这条用例就是导出入口：`cargo test --workspace` 跑过之后，
/// `protocol/ts/` 里的三份声明即为最新，`git diff` 为空说明没走样。
#[test]
fn exports_typescript_into_protocol_ts() {
    let dir = ts_dir();
    export_typescript(&dir).expect("导出 TypeScript 不该失败");

    for name in ["DesktopStatus.ts", "RuntimeStatus.ts", "AgentStatus.ts"] {
        let path: &Path = &dir.join(name);
        assert!(path.exists(), "{} 没有生成", path.display());
    }

    let desktop = std::fs::read_to_string(dir.join("DesktopStatus.ts")).expect("读得出来");
    assert!(desktop.contains("serverName"));
    assert!(desktop.contains("RuntimeStatus"));
}

/// 导出是幂等的：连跑两次，字节一样。
#[test]
fn exporting_twice_is_byte_identical() {
    let dir = ts_dir();
    export_typescript(&dir).expect("第一次导出");
    let first = std::fs::read(dir.join("RuntimeStatus.ts")).expect("读得出来");
    export_typescript(&dir).expect("第二次导出");
    let second = std::fs::read(dir.join("RuntimeStatus.ts")).expect("读得出来");
    assert_eq!(first, second);
}

/// 装配失败那条路径给出的状态：什么都没起来，但阈值照给。
#[test]
fn not_started_status_still_carries_thresholds() {
    let status = DesktopStatus::not_started();
    assert!(!status.runtime.started);
    assert!(status.runtime.agents.is_empty());
    assert_eq!(status.runtime.quota_thresholds, QUOTA_THRESHOLDS.to_vec());
    assert_eq!(status.server_name, "");
}
