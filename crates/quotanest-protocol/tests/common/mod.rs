//! `golden.rs` 与 `export.rs` 共用的仓库路径小工具。

use std::fs;
use std::path::PathBuf;

/// 仓库根的绝对路径。
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// 读仓库根下某个相对路径的文件内容；读不到就 panic，`hint` 补充该去做什么。
pub fn read(relative: &str, hint: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读不到 {}: {err}；{hint}", path.display()))
}
