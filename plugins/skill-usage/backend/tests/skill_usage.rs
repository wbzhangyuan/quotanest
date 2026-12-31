//! 独立单元与集成测试：全部使用临时隔离目录，不读取或写入本机个人目录。
use chrono::Utc;
use quotanest_skill_usage::{
    aggregate::{SUMMARY_MAX_BYTES, TimeRange, build_summary},
    cache::{
        CACHE_VERSION, CacheFile, CachedFileEntry, load_cache, save_cache_atomic,
        save_cache_atomic_cancellable,
    },
    inventory::scan_enabled_skills,
    parser::{
        Engine, extract_orca_skills_get, extract_skill_md_names, is_maint_shell_command,
        parse_jsonl_file,
    },
    paths::ScanRoots,
    worker::SkillUsageWorker,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    thread,
    time::Duration,
};
use zyglance_plugin_sdk::MAX_MESSAGE_BYTES;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn inventory_scans_categories_skips_disabled_and_deduplicates_by_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = ScanRoots::from_home(tmp.path());

    write_file(
        &roots.agents_skills_dir.join("custom-seo/SKILL.md"),
        "# seo",
    );
    write_file(&roots.agents_skills_dir.join("docx/SKILL.md"), "# docx");
    write_file(
        &roots.agents_skills_dir.join(".hidden-skill/SKILL.md"),
        "# hidden",
    );
    write_file(
        &roots.agents_skills_dir.join("old-skill.disabled/SKILL.md"),
        "# disabled",
    );

    write_file(
        &roots.gemini_config_dir.join("config.json"),
        r#"{"plugins":{"cloudflare":{"enabled":true},"disabled-plug":{"enabled":false}}}"#,
    );
    write_file(
        &roots
            .gemini_config_dir
            .join("plugins/cloudflare/skills/workers/SKILL.md"),
        "# workers",
    );
    write_file(
        &roots
            .gemini_config_dir
            .join("plugins/cloudflare/skills/docx/SKILL.md"),
        "# dup docx",
    );
    write_file(
        &roots
            .gemini_config_dir
            .join("plugins/disabled-plug/skills/secret-skill/SKILL.md"),
        "# should skip",
    );

    write_file(
        &roots
            .orca_bots_dir
            .join("ops-bot/skills/bot-helper/SKILL.md"),
        "# bot helper",
    );
    write_file(
        &roots.orca_bots_dir.join("ops-bot/skills/workers/SKILL.md"),
        "# dup workers",
    );

    let skills = scan_enabled_skills(&roots);
    let by_name: BTreeMap<_, _> = skills
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                (s.group_id.as_str(), s.source_detail.as_deref()),
            )
        })
        .collect();

    assert_eq!(by_name.len(), 4);
    assert_eq!(by_name["custom-seo"], ("local", None));
    assert_eq!(by_name["docx"], ("local", None));
    assert_eq!(by_name["workers"], ("gemini-plugin", Some("cloudflare")));
    assert_eq!(by_name["bot-helper"], ("bot", Some("ops-bot")));
    assert!(!by_name.contains_key(".hidden-skill"));
    assert!(!by_name.contains_key("old-skill.disabled"));
    assert!(!by_name.contains_key("secret-skill"));
}

#[test]
fn extraction_and_maint_shell_classification_filter_noise_accurately() {
    assert_eq!(
        extract_skill_md_names("/tmp/home/.agents/skills/custom-seo/SKILL.md"),
        vec!["custom-seo"]
    );
    assert_eq!(
        extract_skill_md_names(r"C:\Users\demo\.agents\skills\docx\SKILL.md"),
        vec!["docx"]
    );
    assert_eq!(
        extract_skill_md_names("/tmp/skills/--bad/SKILL.md"),
        Vec::<String>::new()
    );

    assert_eq!(
        extract_orca_skills_get("orca skills get custom-seo"),
        vec!["custom-seo"]
    );
    assert_eq!(
        extract_orca_skills_get("FOO=1 env /usr/local/bin/orca skills get custom-seo"),
        vec!["custom-seo"]
    );
    assert_eq!(
        extract_orca_skills_get("${ORCA_CLI_COMMAND:-orca} skills get custom-git"),
        vec!["custom-git"]
    );
    // 引号参数里的文本不是命令调用，必须排除
    assert!(extract_orca_skills_get("printf '%s\\n' 'orca skills get fake-cmd'").is_empty());

    for excluded in [
        "--help",
        "automations",
        "browser",
        "items",
        "google",
        "bots",
        "takeover",
        "google-setup",
        "composio",
        "bot-import",
    ] {
        assert!(
            extract_orca_skills_get(&format!("orca skills get {excluded}")).is_empty(),
            "should exclude {excluded}"
        );
    }

    assert!(!is_maint_shell_command(
        "cat ~/.agents/skills/docx/SKILL.md 2>/dev/null"
    ));
    assert!(!is_maint_shell_command("rg 'a>b' skills/quoted/SKILL.md"));
    assert!(!is_maint_shell_command("orca skills get custom-seo"));
    assert!(is_maint_shell_command(
        "echo hi >> ~/.agents/skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "cat a | tee ~/.agents/skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "sed -i '' 's/a/b/' ~/.agents/skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "perl -i -pe 's/a/b/' ~/.agents/skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "git diff ~/.agents/skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "git -C ~/.agents log skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "python3 lint-rules-repo.py skills/docx/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "mv skills/a/SKILL.md skills/b/SKILL.md"
    ));
    assert!(is_maint_shell_command(
        "/bin/rm skills/absolute-rm/SKILL.md"
    ));
}

#[test]
fn shell_segment_quoting_absolute_path_and_command_position_regression() {
    let tmp = tempfile::tempdir().unwrap();
    let now_ms = Utc::now().timestamp_millis();
    let ts = Utc::now().to_rfc3339();
    let log = tmp.path().join("shell-cases.jsonl");

    let lines = [
        // 反例 1：同一命令串中前段读、后段 tee 写
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"cat skills/src-read/SKILL.md && tee skills/src-write/SKILL.md\"}"
            }
        })
        .to_string(),
        // 反例 2：引号内的 `>` 不是重定向
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"rg 'a>b' skills/quoted/SKILL.md\"}"
            }
        })
        .to_string(),
        // 反例 3：绝对路径 `/bin/rm` 必须按 basename 判为维护
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"/bin/rm skills/absolute-rm/SKILL.md\"}"
            }
        })
        .to_string(),
        // 反例 4：引号参数中的 `orca skills get` 文本不得计为调用
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"printf '%s\\\\n' 'orca skills get fake-cmd'\"}"
            }
        })
        .to_string(),
        // 正例 + 组合：env 包装器、绝对路径 orca、cp 源读/目标写、zsh -lc 嵌套
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"FOO=1 env /usr/local/bin/orca skills get real-orca && cp skills/cp-src/SKILL.md skills/cp-dst/SKILL.md && zsh -lc 'cat skills/nested-read/SKILL.md'\"}"
            }
        })
        .to_string(),
    ];
    write_file(&log, &lines.join("\n"));

    let parsed = parse_jsonl_file(&log, Engine::Codex, now_ms).unwrap();
    let by_name: BTreeMap<_, _> = parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();

    assert_eq!(by_name["src-read"].read_timestamps.len(), 1);
    assert!(by_name["src-read"].maint_timestamps.is_empty());

    assert!(by_name["src-write"].read_timestamps.is_empty());
    assert_eq!(by_name["src-write"].maint_timestamps.len(), 1);

    assert_eq!(by_name["quoted"].read_timestamps.len(), 1);
    assert!(by_name["quoted"].maint_timestamps.is_empty());

    assert!(by_name["absolute-rm"].read_timestamps.is_empty());
    assert_eq!(by_name["absolute-rm"].maint_timestamps.len(), 1);

    assert!(!by_name.contains_key("fake-cmd"));
    assert_eq!(by_name["real-orca"].read_timestamps.len(), 1);
    assert_eq!(by_name["cp-src"].read_timestamps.len(), 1);
    assert!(by_name["cp-dst"].read_timestamps.is_empty());
    assert_eq!(by_name["cp-dst"].maint_timestamps.len(), 1);
    assert_eq!(by_name["nested-read"].read_timestamps.len(), 1);
}

#[test]
fn shell_heredoc_comment_command_lookup_and_non_reading_commands_yield_zero_calls() {
    let tmp = tempfile::tempdir().unwrap();
    let now_ms = Utc::now().timestamp_millis();
    let ts = Utc::now().to_rfc3339();
    let log = tmp.path().join("shell-negatives-r1.jsonl");

    let lines = [
        // R1 反例 1：Here-doc 正文跳过（含缩进与 `<<-` 变体），且后续真实命令仍正常解析
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "cat <<'HOWTO'\n orca skills get example-only\nHOWTO\ncat <<-EOF\n\tcat skills/tab-heredoc-only/SKILL.md\n\tEOF\ncat skills/after-heredoc-real/SKILL.md"
                }).to_string()
            }
        })
        .to_string(),
        // R1 反例 2：Shell 注释中的分号与命令必须完全忽略
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "true # comment only; orca skills get comment-only"
                }).to_string()
            }
        })
        .to_string(),
        // R1 反例 3：command -v / -V / which / type / hash 查询命令路径，不是执行
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "command -v orca skills get only-lookup && command -V orca skills get only-lookup-v && which orca skills get which-lookup && type orca skills get type-lookup"
                }).to_string()
            }
        })
        .to_string(),
        // R1 反例 4：纯打印与元数据命令的普通参数不计为读取，但显式输入重定向 `<` 仍计读取
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "printf '%s' 'skills/mentioned-only/SKILL.md' && echo skills/echo-only/SKILL.md && ls skills/ls-only/SKILL.md && stat skills/stat-only/SKILL.md && realpath skills/realpath-only/SKILL.md && test -f skills/test-only/SKILL.md && true < skills/stdin-redirect-real/SKILL.md"
                }).to_string()
            }
        })
        .to_string(),
        // 正例补充：command -p（无 -v/-V）仍执行目标命令，head/sed 无 -i/python3 仍计业务读取
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "command -p orca skills get real-command-p && head -n 5 skills/head-real/SKILL.md && sed -n '1,5p' skills/sed-read-real/SKILL.md"
                }).to_string()
            }
        })
        .to_string(),
    ];
    write_file(&log, &lines.join("\n"));

    let parsed = parse_jsonl_file(&log, Engine::Codex, now_ms).unwrap();
    let by_name: BTreeMap<_, _> = parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();

    for forbidden in [
        "example-only",
        "tab-heredoc-only",
        "comment-only",
        "only-lookup",
        "only-lookup-v",
        "which-lookup",
        "type-lookup",
        "mentioned-only",
        "echo-only",
        "ls-only",
        "stat-only",
        "realpath-only",
        "test-only",
    ] {
        assert!(
            !by_name.contains_key(forbidden),
            "should not record {forbidden}, got {:?}",
            by_name.get(forbidden)
        );
    }

    for expected in [
        "after-heredoc-real",
        "stdin-redirect-real",
        "real-command-p",
        "head-real",
        "sed-read-real",
    ] {
        assert_eq!(
            by_name
                .get(expected)
                .map(|h| h.read_timestamps.len())
                .unwrap_or(0),
            1,
            "expected 1 business read for {expected}"
        );
    }
}

#[test]
fn shell_find_exec_pipe_and_heredoc_hash_or_empty_delimiter_regression() {
    let tmp = tempfile::tempdir().unwrap();
    let now_ms = Utc::now().timestamp_millis();
    let ts = Utc::now().to_rfc3339();
    let log = tmp.path().join("shell-r2-regression.jsonl");

    let lines = [
        // 1. find -exec cat：真实读取，计 1 次业务读取
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "find skills/find-exec-read/SKILL.md -exec cat {} +"
                }).to_string()
            }
        })
        .to_string(),
        // 1b. find -exec rm：维护删除，不计业务读取
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "find skills/find-exec-rm/SKILL.md -exec rm {} +"
                }).to_string()
            }
        })
        .to_string(),
        // 2. find ... | xargs -0 cat：下游管道读取，计 1 次业务读取
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "find skills/find-pipe-read/SKILL.md -print0 | xargs -0 cat"
                }).to_string()
            }
        })
        .to_string(),
        // 3. find ... -print：纯元数据列表，保持 0 次
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "find skills/metadata-only/SKILL.md -print"
                }).to_string()
            }
        })
        .to_string(),
        // 4. Here-doc 定界符含 `#`（EOF#tag）：内部不作注释，结束行后正常恢复解析
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "cat <<EOF#tag\n orca skills get inside-hash-delim\nEOF#tag\ncat skills/post-doc-read/SKILL.md"
                }).to_string()
            }
        })
        .to_string(),
        // 5. Here-doc 合法空定界符 `cat <<''`：空行结束正文，跳过正文内 CLI 示例
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({
                    "cmd": "cat <<''\n orca skills get empty-delim-only\n\ncat skills/after-empty-delim/SKILL.md"
                }).to_string()
            }
        })
        .to_string(),
    ];
    write_file(&log, &lines.join("\n"));

    let parsed = parse_jsonl_file(&log, Engine::Codex, now_ms).unwrap();
    let by_name: BTreeMap<_, _> = parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();

    assert_eq!(by_name["find-exec-read"].read_timestamps.len(), 1);
    assert!(by_name["find-exec-read"].maint_timestamps.is_empty());

    assert!(by_name["find-exec-rm"].read_timestamps.is_empty());
    assert_eq!(by_name["find-exec-rm"].maint_timestamps.len(), 1);

    assert_eq!(by_name["find-pipe-read"].read_timestamps.len(), 1);
    assert!(by_name["find-pipe-read"].maint_timestamps.is_empty());

    assert!(!by_name.contains_key("metadata-only"));
    assert!(!by_name.contains_key("inside-hash-delim"));
    assert_eq!(by_name["post-doc-read"].read_timestamps.len(), 1);

    assert!(!by_name.contains_key("empty-delim-only"));
    assert_eq!(by_name["after-empty-delim"].read_timestamps.len(), 1);
}

#[test]
fn malformed_and_truncated_shell_options_never_panic_and_subsequent_reads_succeed() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = tmp.path().join("data");
    let roots = ScanRoots::from_home(&home);
    write_file(&roots.agents_skills_dir.join("custom-ok/SKILL.md"), "# ok");

    let ts = Utc::now().to_rfc3339();
    // 覆盖 R3 复现的 `xargs -n` 及各类末位缺参/残缺畸形 shell 命令
    let malformed_cmds = [
        "find skills/mistyped/SKILL.md -print0 | xargs -n",
        "find skills/mistyped/SKILL.md -print0 | xargs -I",
        "find skills/mistyped/SKILL.md -print0 | xargs -L",
        "find skills/mistyped/SKILL.md -print0 | xargs --",
        "find skills/a/SKILL.md -exec",
        "find skills/a/SKILL.md -execdir",
        "zsh -lc",
        "bash -c",
        "env -u",
        "env -C",
        "sudo -u",
        "command -p",
        "command --",
        "cp -t",
        "sed -e",
        "git -C",
        "cat <<",
        "cat <<-",
        "cat >",
        "cat <",
        "orca skills",
    ];
    let mut lines: Vec<String> = malformed_cmds
        .iter()
        .map(|cmd| {
            json!({
                "type": "response_item",
                "timestamp": ts,
                "payload": {
                    "type": "function_call",
                    "name": "exec_command",
                    "arguments": json!({ "cmd": cmd }).to_string()
                }
            })
            .to_string()
        })
        .collect();
    // 紧接一条正常 Skill 读取记录，确认扫描继续执行且准确计数
    lines.push(
        json!({
            "type": "response_item",
            "timestamp": ts,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"cat ~/.agents/skills/custom-ok/SKILL.md\"}"
            }
        })
        .to_string(),
    );
    write_file(
        &roots
            .codex_sessions_dir
            .join("2026/12/malformed-and-ok.jsonl"),
        &lines.join("\n"),
    );

    let worker = SkillUsageWorker::new(roots, data_dir);
    let mut got_changed = false;
    for _ in 0..80 {
        if let Some(ev) = worker.take_changed_event() {
            assert_eq!(ev.name, "changed");
            assert_eq!(ev.payload["scanning"], false);
            assert!(ev.payload["lastError"].is_null());
            got_changed = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        got_changed,
        "malformed commands must not stall background scan"
    );

    let summary = worker.summary(TimeRange::All, Utc::now().timestamp_millis());
    assert!(!summary.scanning);
    assert!(summary.last_error.is_none());
    let ok_row = summary.rows.iter().find(|r| r.name == "custom-ok").unwrap();
    assert_eq!(ok_row.sessions, 1);
    assert_eq!(ok_row.calls, 1);

    // 验证强制全量刷新依然可以正常完成
    let refreshed = worker.trigger_scan(true);
    assert!(refreshed.started);
    let mut second_changed = false;
    for _ in 0..80 {
        if let Some(ev) = worker.take_changed_event() {
            assert_eq!(ev.payload["scanning"], false);
            assert!(ev.payload["lastError"].is_null());
            second_changed = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        second_changed,
        "force refresh must complete after malformed log"
    );
    worker.stop();
}

#[test]
fn single_session_spanning_40d_10d_1d_returns_exact_3_2_1_per_window() {
    let tmp = tempfile::tempdir().unwrap();
    let now_ms = Utc::now().timestamp_millis();
    let d40 = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 40 * 86_400_000)
        .unwrap()
        .to_rfc3339();
    let d10 = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 10 * 86_400_000)
        .unwrap()
        .to_rfc3339();
    let d1 = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 86_400_000)
        .unwrap()
        .to_rfc3339();

    let roots = ScanRoots::from_home(tmp.path());
    write_file(
        &roots.agents_skills_dir.join("custom-span/SKILL.md"),
        "# span",
    );
    let log = roots.codex_sessions_dir.join("2026/12/long-session.jsonl");
    let lines = [d40, d10, d1]
        .iter()
        .map(|ts| {
            json!({
                "type": "response_item",
                "timestamp": ts,
                "payload": {
                    "type": "function_call",
                    "name": "exec_command",
                    "arguments": "{\"cmd\":\"cat ~/.agents/skills/custom-span/SKILL.md\"}"
                }
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    write_file(&log, &lines);

    let parsed = parse_jsonl_file(&log, Engine::Codex, now_ms).unwrap();
    assert_eq!(parsed.skills.len(), 1);
    assert_eq!(parsed.skills[0].read_timestamps.len(), 3);

    let inv = scan_enabled_skills(&roots);
    let mut cache = CacheFile::default();
    cache.entries.insert(
        "long-session".into(),
        CachedFileEntry {
            engine: Engine::Codex,
            mtime_ms: now_ms,
            size: 300,
            session_ts_ms: parsed.session_ts_ms,
            skills: parsed.skills,
        },
    );

    let all = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::All,
        now_ms,
        false,
        None,
        None,
    );
    let d30 = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::Days30,
        now_ms,
        false,
        None,
        None,
    );
    let d7 = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::Days7,
        now_ms,
        false,
        None,
        None,
    );

    assert_eq!(all.rows[0].calls, 3);
    assert_eq!(all.rows[0].codex_calls, 3);
    assert_eq!(all.rows[0].sessions, 1);

    assert_eq!(d30.rows[0].calls, 2);
    assert_eq!(d30.rows[0].codex_calls, 2);
    assert_eq!(d30.rows[0].sessions, 1);

    assert_eq!(d7.rows[0].calls, 1);
    assert_eq!(d7.rows[0].codex_calls, 1);
    assert_eq!(d7.rows[0].sessions, 1);

    // 验证旧版 v1 缓存文件自动被视为过期并清空重建
    let old_v1 = tmp.path().join("old-v1.json");
    write_file(&old_v1, r#"{"version":1,"entries":{"a":{}}}"#);
    let loaded = load_cache(&old_v1);
    assert_eq!(loaded.version, CACHE_VERSION);
    assert!(loaded.entries.is_empty());
}

#[test]
fn parses_agy_codex_claude_logs_and_slices_time_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let now_ms = Utc::now().timestamp_millis();
    let two_days_ago = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 2 * 86_400_000)
        .unwrap()
        .to_rfc3339();
    let twenty_days_ago = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 20 * 86_400_000)
        .unwrap()
        .to_rfc3339();
    let fifty_days_ago = chrono::DateTime::<Utc>::from_timestamp_millis(now_ms - 50 * 86_400_000)
        .unwrap()
        .to_rfc3339();

    let agy_log = tmp.path().join("agy.jsonl");
    let agy_lines = [json!({
        "type": "PLANNER_RESPONSE",
        "created_at": two_days_ago,
        "tool_calls": [
            { "name": "read_file", "arguments": { "Path": "/home/u/.agents/skills/custom-seo/SKILL.md" } },
            { "name": "run_command", "arguments": { "CommandLine": "orca skills get custom-seo && orca skills get browser" } },
            { "name": "read_file", "arguments": { "Path": "/home/u/.agents/skills/maint-only/SKILL.md" } },
            { "name": "edit_file", "arguments": { "Path": "/home/u/.agents/skills/maint-only/SKILL.md" } }
        ]
    })
    .to_string()];
    write_file(&agy_log, &agy_lines.join("\n"));
    let agy_parsed = parse_jsonl_file(&agy_log, Engine::Agy, now_ms).unwrap();
    let agy_map: BTreeMap<_, _> = agy_parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();
    assert_eq!(agy_map["custom-seo"].read_timestamps.len(), 2);
    assert!(agy_map["custom-seo"].maint_timestamps.is_empty());
    assert!(agy_map["maint-only"].read_timestamps.is_empty());
    assert_eq!(agy_map["maint-only"].maint_timestamps.len(), 1);
    assert!(!agy_map.contains_key("browser"));

    let codex_log = tmp.path().join("codex.jsonl");
    let codex_lines = [
        json!({
            "type": "response_item",
            "timestamp": twenty_days_ago,
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"cat ~/.agents/skills/docx/SKILL.md\"}"
            }
        })
        .to_string(),
        json!({
            "type": "response_item",
            "timestamp": twenty_days_ago,
            "payload": {
                "type": "custom_tool_call",
                "name": "apply_patch",
                "input": "*** Update File: /home/u/.gemini/config/plugins/cf/skills/workers/SKILL.md\n@@"
            }
        })
        .to_string(),
    ];
    write_file(&codex_log, &codex_lines.join("\n"));
    let codex_parsed = parse_jsonl_file(&codex_log, Engine::Codex, now_ms).unwrap();
    let codex_map: BTreeMap<_, _> = codex_parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();
    assert_eq!(codex_map["docx"].read_timestamps.len(), 1);
    assert!(codex_map["workers"].read_timestamps.is_empty());
    assert_eq!(codex_map["workers"].maint_timestamps.len(), 1);

    let claude_log = tmp.path().join("claude.jsonl");
    let claude_lines = [json!({
        "timestamp": fifty_days_ago,
        "message": {
            "content": [
                { "type": "tool_use", "name": "Skill", "input": { "skill": "ns:builtin-legacy" } },
                { "type": "tool_use", "name": "Read", "input": { "file_path": "/home/u/.agents/skills/docx/SKILL.md" } }
            ]
        }
    })
    .to_string()];
    write_file(&claude_log, &claude_lines.join("\n"));
    let claude_parsed = parse_jsonl_file(&claude_log, Engine::Claude, now_ms).unwrap();
    let claude_map: BTreeMap<_, _> = claude_parsed
        .skills
        .iter()
        .map(|h| (h.skill.as_str(), h))
        .collect();
    assert_eq!(claude_map["builtin-legacy"].read_timestamps.len(), 1);
    assert_eq!(claude_map["docx"].read_timestamps.len(), 1);

    let roots = ScanRoots::from_home(tmp.path());
    write_file(&roots.agents_skills_dir.join("custom-seo/SKILL.md"), "#");
    write_file(&roots.agents_skills_dir.join("docx/SKILL.md"), "#");
    write_file(&roots.agents_skills_dir.join("maint-only/SKILL.md"), "#");
    write_file(
        &roots
            .gemini_config_dir
            .join("plugins/cf/skills/workers/SKILL.md"),
        "#",
    );
    write_file(
        &roots
            .gemini_config_dir
            .join("plugins/cf/skills/unused-plug/SKILL.md"),
        "#",
    );

    let inv = scan_enabled_skills(&roots);
    let mut cache = CacheFile::default();
    cache.entries.insert(
        "agy".into(),
        CachedFileEntry {
            engine: Engine::Agy,
            mtime_ms: now_ms - 2 * 86_400_000,
            size: 100,
            session_ts_ms: agy_parsed.session_ts_ms,
            skills: agy_parsed.skills,
        },
    );
    cache.entries.insert(
        "codex".into(),
        CachedFileEntry {
            engine: Engine::Codex,
            mtime_ms: now_ms - 20 * 86_400_000,
            size: 100,
            session_ts_ms: codex_parsed.session_ts_ms,
            skills: codex_parsed.skills,
        },
    );
    cache.entries.insert(
        "claude".into(),
        CachedFileEntry {
            engine: Engine::Claude,
            mtime_ms: now_ms - 50 * 86_400_000,
            size: 100,
            session_ts_ms: claude_parsed.session_ts_ms,
            skills: claude_parsed.skills,
        },
    );

    let all = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::All,
        now_ms,
        false,
        None,
        None,
    );
    assert_eq!(all.meta.total_enabled, 5);
    assert_eq!(all.meta.used_enabled, 2);
    assert_eq!(all.meta.unused_enabled, 3);
    assert_eq!(all.meta.plugin_total, 2);
    assert_eq!(all.meta.plugin_unused, 2);
    assert_eq!(all.meta.plugin_redundancy_rate, 100.0);
    assert_eq!(all.meta.scanned_sessions, 3);
    assert_eq!(all.extras.len(), 1);
    assert_eq!(all.extras[0].name, "builtin-legacy");

    let docx_all = all.rows.iter().find(|r| r.name == "docx").unwrap();
    assert_eq!(docx_all.sessions, 2);
    assert_eq!(docx_all.codex, 1);
    assert_eq!(docx_all.claude, 1);

    let maint_row = all.rows.iter().find(|r| r.name == "maint-only").unwrap();
    assert_eq!(maint_row.status, "maint-only");
    assert_eq!(maint_row.maint, 1);
    assert_eq!(maint_row.sessions, 0);

    let d30 = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::Days30,
        now_ms,
        false,
        None,
        None,
    );
    assert_eq!(d30.meta.scanned_sessions, 2);
    assert_eq!(d30.extras.len(), 0);
    assert_eq!(
        d30.rows.iter().find(|r| r.name == "docx").unwrap().sessions,
        1
    );

    let d7 = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::Days7,
        now_ms,
        false,
        None,
        None,
    );
    assert_eq!(d7.meta.scanned_sessions, 1);
    assert_eq!(d7.meta.used_enabled, 1);
    assert_eq!(
        d7.rows.iter().find(|r| r.name == "docx").unwrap().sessions,
        0
    );
}

#[test]
fn large_30k_synthetic_extras_truncates_safely_within_message_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = ScanRoots::from_home(tmp.path());
    write_file(
        &roots.agents_skills_dir.join("custom-keep/SKILL.md"),
        "# keep",
    );
    write_file(
        &roots.agents_skills_dir.join("local-keep/SKILL.md"),
        "# keep",
    );
    let inv = scan_enabled_skills(&roots);

    let now_ms = Utc::now().timestamp_millis();
    let mut skills = Vec::with_capacity(30_002);
    // 已安装 Skill 与高频历史项
    skills.push(quotanest_skill_usage::parser::FileSkillHit {
        skill: "custom-keep".into(),
        read_timestamps: vec![now_ms; 5],
        maint_timestamps: vec![],
    });
    skills.push(quotanest_skill_usage::parser::FileSkillHit {
        skill: "hot-extra-skill-priority-top".into(),
        read_timestamps: vec![now_ms; 25],
        maint_timestamps: vec![],
    });
    // 30,000 个带较长名称的合成未安装 Skill
    for i in 0..30_000usize {
        skills.push(quotanest_skill_usage::parser::FileSkillHit {
            skill: format!(
                "synthetic-long-historical-extra-skill-name-padding-segment-{i:06}-aaaaaaaaaaaa"
            ),
            read_timestamps: vec![now_ms],
            maint_timestamps: vec![],
        });
    }

    let mut cache = CacheFile::default();
    cache.entries.insert(
        "huge-session".into(),
        CachedFileEntry {
            engine: Engine::Codex,
            mtime_ms: now_ms,
            size: 5_700_000,
            session_ts_ms: now_ms,
            skills,
        },
    );

    let summary = build_summary(
        &inv,
        &cache,
        &roots,
        TimeRange::All,
        now_ms,
        false,
        None,
        None,
    );
    let encoded = serde_json::to_vec(&summary).unwrap();
    assert!(
        encoded.len() <= SUMMARY_MAX_BYTES,
        "summary len {} exceeded budget {}",
        encoded.len(),
        SUMMARY_MAX_BYTES
    );
    assert!(encoded.len() < MAX_MESSAGE_BYTES);
    assert_eq!(summary.rows.len(), 2);
    assert_eq!(summary.meta.total_enabled, 2);
    assert!(summary.truncated_extras_count > 0);
    assert_eq!(
        summary.extras.len() + summary.truncated_extras_count,
        30_001
    );
    assert_eq!(summary.extras[0].name, "hot-extra-skill-priority-top");
}

#[test]
fn cache_atomic_write_cleans_up_temp_file_on_cancel_and_error() {
    let tmp = tempfile::tempdir().unwrap();
    let cache_path = tmp.path().join("scan-cache.json");
    let original = CacheFile::default();
    save_cache_atomic(&cache_path, &original).unwrap();
    let original_bytes = fs::read(&cache_path).unwrap();

    // 取消状态写入不替换旧缓存且不留临时文件
    let cancelled = AtomicBool::new(true);
    save_cache_atomic_cancellable(&cache_path, &original, &cancelled).unwrap();
    assert_eq!(fs::read(&cache_path).unwrap(), original_bytes);
    let leftovers: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty());

    // 目标为目录导致 rename 失败时自动清理临时文件
    let dir_target = tmp.path().join("blocked-dir");
    fs::create_dir(&dir_target).unwrap();
    assert!(save_cache_atomic(&dir_target, &original).is_err());
    let leftovers: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn worker_stop_joins_active_scan_and_leaves_no_temp_files() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = tmp.path().join("data");
    let roots = ScanRoots::from_home(&home);
    let now_iso = Utc::now().to_rfc3339();
    for i in 0..40usize {
        write_file(
            &roots
                .codex_sessions_dir
                .join(format!("2026/12/s-{i}.jsonl")),
            &json!({
                "type": "response_item",
                "timestamp": now_iso,
                "payload": {
                    "type": "function_call",
                    "name": "exec_command",
                    "arguments": "{\"cmd\":\"cat ~/.agents/skills/custom-git/SKILL.md\"}"
                }
            })
            .to_string(),
        );
    }

    let worker = SkillUsageWorker::new(roots, data_dir.clone());
    let joined = worker.stop_with_timeout(Duration::from_millis(1500));
    assert!(joined, "background scan thread should join within 1.5s");
    if data_dir.exists() {
        let leftovers: Vec<_> = fs::read_dir(&data_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp files leaked: {leftovers:?}");
    }
}

#[test]
fn worker_background_scan_populates_cache_and_emits_changed_event() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = tmp.path().join("data");
    let roots = ScanRoots::from_home(&home);

    write_file(
        &roots.agents_skills_dir.join("custom-git/SKILL.md"),
        "# git",
    );
    let now_iso = Utc::now().to_rfc3339();
    write_file(
        &roots
            .orca_agy_sessions_dir
            .join("s1/brain/c1/.system_generated/logs/transcript.jsonl"),
        &json!({
            "type": "PLANNER_RESPONSE",
            "created_at": now_iso,
            "tool_calls": [
                { "name": "read_file", "arguments": { "Path": "/home/u/.agents/skills/custom-git/SKILL.md" } }
            ]
        })
        .to_string(),
    );

    let worker = SkillUsageWorker::new(roots.clone(), data_dir.clone());
    let mut got_event = false;
    for _ in 0..50 {
        if let Some(ev) = worker.take_changed_event() {
            assert_eq!(ev.name, "changed");
            got_event = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(got_event, "expected changed event after background scan");

    let summary = worker.summary(TimeRange::All, Utc::now().timestamp_millis());
    assert!(!summary.scanning);
    assert_eq!(summary.cache_entries, 1);
    assert_eq!(summary.meta.used_enabled, 1);
    assert_eq!(summary.rows[0].name, "custom-git");
    assert_eq!(summary.rows[0].sessions, 1);
    assert_eq!(summary.rows[0].agy, 1);

    let cache_path = data_dir.join("scan-cache.json");
    assert!(cache_path.is_file());
    let loaded = load_cache(&cache_path);
    assert_eq!(loaded.version, CACHE_VERSION);
    assert_eq!(loaded.entries.len(), 1);
    save_cache_atomic(&cache_path, &loaded).unwrap();

    let refreshed = worker.trigger_scan(true);
    assert!(refreshed.started);
    let mut second_event = false;
    for _ in 0..50 {
        if worker.take_changed_event().is_some() {
            second_event = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(second_event, "expected changed event after force refresh");
    worker.stop();
}

#[test]
fn binary_handles_json_lines_protocol_non_blocking_and_clean_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = tmp.path().join("data");
    let roots = ScanRoots::from_home(&home);
    write_file(
        &roots.agents_skills_dir.join("custom-demo/SKILL.md"),
        "# demo",
    );
    write_file(
        &roots.codex_sessions_dir.join("2026/12/session-1.jsonl"),
        &json!({
            "type": "response_item",
            "timestamp": Utc::now().to_rfc3339(),
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"cat ~/.agents/skills/custom-demo/SKILL.md\"}"
            }
        })
        .to_string(),
    );

    let bin = env!("CARGO_BIN_EXE_quotanest-skill-usage");
    let mut child = Command::new(bin)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut send = |req: Value| -> Value {
        writeln!(stdin, "{}", req).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let init = send(json!({
        "id": 1,
        "method": "host.initialize",
        "params": {
            "apiVersion": "1.0.0",
            "dataVersion": 1,
            "dataDirectory": data_dir,
            "storagePath": data_dir.join("history.json")
        }
    }));
    assert!(init["error"].is_null(), "{init}");
    assert_eq!(
        init["result"]["apiVersion"],
        zyglance_plugin_sdk::API_VERSION
    );

    let mut changed = false;
    for seq in 2..40u64 {
        let tick = send(json!({ "id": seq, "method": "host.tick", "params": null }));
        assert!(tick["error"].is_null());
        if tick["events"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|e| e["name"] == "changed"))
        {
            changed = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(changed, "expected changed event via host.tick");

    let summary = send(json!({ "id": 100, "method": "summary", "params": { "range": "all" } }));
    assert!(summary["error"].is_null(), "{summary}");
    assert_eq!(summary["result"]["meta"]["usedEnabled"], 1);
    assert_eq!(summary["result"]["rows"][0]["name"], "custom-demo");
    assert_eq!(summary["result"]["rows"][0]["codex"], 1);
    assert_eq!(summary["result"]["truncatedExtrasCount"], 0);

    let paths = send(json!({ "id": 101, "method": "paths", "params": null }));
    assert!(paths["error"].is_null(), "{paths}");
    assert_eq!(paths["result"]["paths"].as_array().unwrap().len(), 7);

    let stop = send(json!({ "id": 102, "method": "host.stop", "params": null }));
    assert!(stop["error"].is_null(), "{stop}");
    let status = child.wait().unwrap();
    assert!(status.success());
}

#[test]
fn binary_exits_gracefully_on_stdin_eof() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    let bin = env!("CARGO_BIN_EXE_quotanest-skill-usage");
    let mut child = Command::new(bin)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        stdin,
        "{}",
        json!({
            "id": 1,
            "method": "host.initialize",
            "params": {
                "apiVersion": "1.0.0",
                "dataVersion": 1,
                "dataDirectory": data_dir,
                "storagePath": data_dir.join("history.json")
            }
        })
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let init: Value = serde_json::from_str(&line).unwrap();
    assert!(init["error"].is_null());

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
}
