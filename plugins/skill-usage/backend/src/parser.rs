//! AGY / Codex / Claude 对话 JSONL 日志解析：按事件记录精确时间戳，并基于 shell 词法分段区分业务读取与维护改动。
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const ORCA_DOC_SUBITEMS: &[&str] = &[
    "automations",
    "browser",
    "items",
    "google",
    "bots",
    "takeover",
    "google-setup",
    "composio",
    "bot-import",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Agy,
    Codex,
    Claude,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileSkillHit {
    pub skill: String,
    #[serde(default)]
    pub read_timestamps: Vec<i64>,
    #[serde(default)]
    pub maint_timestamps: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSession {
    pub session_ts_ms: i64,
    pub skills: Vec<FileSkillHit>,
}

#[derive(Default)]
struct SessionAccumulator {
    session_ts_ms: Option<i64>,
    business_reads: BTreeMap<String, Vec<i64>>,
    maint_events: BTreeMap<String, Vec<i64>>,
}

impl SessionAccumulator {
    fn observe_ts(&mut self, ts: Option<i64>) {
        if let Some(ts) = ts {
            self.session_ts_ms = Some(self.session_ts_ms.map_or(ts, |prev| prev.max(ts)));
        }
    }

    fn record_business(&mut self, skill: String, ts: i64) {
        self.business_reads.entry(skill).or_default().push(ts);
    }

    fn record_maint(&mut self, skill: String, ts: i64) {
        self.maint_events.entry(skill).or_default().push(ts);
    }

    fn finish(mut self, fallback_mtime_ms: i64) -> ParsedSession {
        let session_ts_ms = self.session_ts_ms.unwrap_or(fallback_mtime_ms);
        // 同一会话内若对某 Skill 存在写/改维护操作，配套前置读取归入维护会话，不计入业务调用。
        for skill in self.maint_events.keys() {
            self.business_reads.remove(skill);
        }
        let mut all_names = BTreeSet::new();
        all_names.extend(self.business_reads.keys().cloned());
        all_names.extend(self.maint_events.keys().cloned());

        let skills = all_names
            .into_iter()
            .map(|skill| {
                let mut read_timestamps = self.business_reads.remove(&skill).unwrap_or_default();
                let mut maint_timestamps = self.maint_events.remove(&skill).unwrap_or_default();
                read_timestamps.sort_unstable();
                maint_timestamps.sort_unstable();
                FileSkillHit {
                    skill,
                    read_timestamps,
                    maint_timestamps,
                }
            })
            .collect();

        ParsedSession {
            session_ts_ms,
            skills,
        }
    }
}

/// 流式解析单个 JSONL 对话日志文件，返回单文件内各 Skill 的事件时间戳列表。
pub fn parse_jsonl_file(
    path: &Path,
    engine: Engine,
    fallback_mtime_ms: i64,
) -> io::Result<ParsedSession> {
    let never_cancel = AtomicBool::new(false);
    parse_jsonl_file_cancellable(path, engine, fallback_mtime_ms, &never_cancel)
}

/// 支持取消检查的流式 JSONL 解析（每 256 行检查一次取消标记，避免大文件阻塞关停）。
pub fn parse_jsonl_file_cancellable(
    path: &Path,
    engine: Engine,
    fallback_mtime_ms: i64,
    cancel: &AtomicBool,
) -> io::Result<ParsedSession> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(8 * 1024);
    let mut acc = SessionAccumulator::default();
    let mut line_count = 0usize;

    loop {
        if line_count.is_multiple_of(256) && cancel.load(Ordering::SeqCst) {
            break;
        }
        line_count += 1;
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf)?;
        if read == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buf);
        if !line_may_reference_skill(&line) {
            continue;
        }
        let Ok(json) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match engine {
            Engine::Agy => parse_agy_line(&json, fallback_mtime_ms, &mut acc),
            Engine::Codex => parse_codex_line(&json, fallback_mtime_ms, &mut acc),
            Engine::Claude => parse_claude_line(&json, fallback_mtime_ms, &mut acc),
        }
    }

    Ok(acc.finish(fallback_mtime_ms))
}

fn line_may_reference_skill(line: &str) -> bool {
    line.contains("SKILL.md")
        || (line.contains("orca") && line.contains("skills"))
        || (line.contains("ORCA_CLI_COMMAND") && line.contains("skills"))
        || line.contains("\"Skill\"")
}

fn parse_agy_line(json: &Value, fallback_mtime_ms: i64, acc: &mut SessionAccumulator) {
    if json.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
        return;
    }
    let ts = parse_timestamp_ms(json.get("created_at"))
        .or_else(|| parse_timestamp_ms(json.get("timestamp")));
    acc.observe_ts(ts);
    let effective_ts = ts.unwrap_or(fallback_mtime_ms);

    let Some(calls) = json
        .get("tool_calls")
        .and_then(Value::as_array)
        .or_else(|| {
            json.get("payload")
                .and_then(|p| p.get("tool_calls"))
                .and_then(Value::as_array)
        })
    else {
        return;
    };

    for call in calls {
        let Some(obj) = call.as_object() else {
            continue;
        };
        let Some(name) = obj
            .get("name")
            .or_else(|| obj.get("tool_name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let args = obj
            .get("arguments")
            .or_else(|| obj.get("args"))
            .or_else(|| obj.get("input"))
            .or_else(|| obj.get("parameters"));
        let Some(args) = args else {
            continue;
        };

        match name {
            "read_file" | "view_file" => {
                for text in collect_strings(args) {
                    for skill in extract_skill_md_names(&text) {
                        acc.record_business(skill, effective_ts);
                    }
                }
            }
            "edit_file" | "write_file" | "replace_file_content" | "multi_replace_file_content" => {
                for text in collect_strings(args) {
                    for skill in extract_skill_md_names(&text) {
                        acc.record_maint(skill, effective_ts);
                    }
                }
            }
            "run_command" => {
                for cmd in extract_command_strings(args) {
                    handle_shell_command(&cmd, effective_ts, acc, 0);
                }
            }
            _ => {}
        }
    }
}

fn parse_codex_line(json: &Value, fallback_mtime_ms: i64, acc: &mut SessionAccumulator) {
    if json.get("type").and_then(Value::as_str) != Some("response_item") {
        return;
    }
    let ts = parse_timestamp_ms(json.get("timestamp"));
    acc.observe_ts(ts);
    let effective_ts = ts.unwrap_or(fallback_mtime_ms);

    let Some(payload) = json.get("payload").and_then(Value::as_object) else {
        return;
    };
    let payload_type = payload.get("type").and_then(Value::as_str);
    if !matches!(payload_type, Some("function_call" | "custom_tool_call")) {
        return;
    }
    let Some(name) = payload.get("name").and_then(Value::as_str) else {
        return;
    };

    let arg_val = payload.get("arguments").or_else(|| payload.get("input"));
    let Some(arg_val) = arg_val else {
        return;
    };

    match name {
        "apply_patch" | "edit_file" | "write_file" => {
            for text in collect_strings(arg_val) {
                for skill in extract_skill_md_names(&text) {
                    acc.record_maint(skill, effective_ts);
                }
            }
        }
        "read_file" | "view_file" => {
            for text in collect_strings(arg_val) {
                for skill in extract_skill_md_names(&text) {
                    acc.record_business(skill, effective_ts);
                }
            }
        }
        "exec_command" | "shell_command" | "shell" | "run_command" => {
            for cmd in extract_command_strings(arg_val) {
                handle_shell_command(&cmd, effective_ts, acc, 0);
            }
        }
        _ => {}
    }
}

fn parse_claude_line(json: &Value, fallback_mtime_ms: i64, acc: &mut SessionAccumulator) {
    let ts = parse_timestamp_ms(json.get("timestamp"))
        .or_else(|| parse_timestamp_ms(json.get("created_at")));
    acc.observe_ts(ts);
    let effective_ts = ts.unwrap_or(fallback_mtime_ms);

    let blocks = json
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .or_else(|| json.get("content").and_then(Value::as_array));
    let Some(blocks) = blocks else {
        return;
    };

    for block in blocks {
        let Some(obj) = block.as_object() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(input) = obj.get("input") else {
            continue;
        };

        match name {
            "Skill" => {
                if let Some(raw) = input
                    .get("skill")
                    .or_else(|| input.get("name"))
                    .and_then(Value::as_str)
                    && let Some(skill) = normalize_claude_skill_name(raw)
                {
                    acc.record_business(skill, effective_ts);
                }
            }
            "Read" => {
                for text in collect_strings(input) {
                    for skill in extract_skill_md_names(&text) {
                        acc.record_business(skill, effective_ts);
                    }
                }
            }
            "Bash" => {
                for cmd in extract_command_strings(input) {
                    handle_shell_command(&cmd, effective_ts, acc, 0);
                }
            }
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                for text in collect_strings(input) {
                    for skill in extract_skill_md_names(&text) {
                        acc.record_maint(skill, effective_ts);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LexItem {
    Word { text: String, quoted: bool },
    RedirectOut,
    RedirectIn,
    RedirectIgnore,
}

#[derive(Debug, Clone, Default)]
struct ShellSegment {
    args: Vec<(String, bool)>,
    redirect_out_targets: Vec<String>,
    redirect_in_targets: Vec<String>,
    piped_to_next: bool,
}

/// 读取 here-doc 定界符（去除单/双引号与反斜杠转义），保留定界符内部 `#` 并支持 `<<''` 合法空定界符。
fn read_heredoc_delimiter(chars: &[char], idx: &mut usize) -> Option<String> {
    while *idx < chars.len() && matches!(chars[*idx], ' ' | '\t') {
        *idx += 1;
    }
    let mut delim = String::new();
    let mut saw_token = false;
    let mut in_single = false;
    let mut in_double = false;
    while *idx < chars.len() {
        let ch = chars[*idx];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                delim.push(ch);
            }
            *idx += 1;
        } else if in_double {
            if ch == '"' {
                in_double = false;
                *idx += 1;
            } else if ch == '\\' && *idx + 1 < chars.len() {
                delim.push(chars[*idx + 1]);
                *idx += 2;
            } else {
                delim.push(ch);
                *idx += 1;
            }
        } else {
            // 仅在定界符 token 起点遇到未加引号 `#` 时按注释停止；定界符内部（如 `EOF#tag`）原样保留 `#`。
            if ch == '#' && !saw_token {
                break;
            }
            match ch {
                '\'' => {
                    in_single = true;
                    saw_token = true;
                    *idx += 1;
                }
                '"' => {
                    in_double = true;
                    saw_token = true;
                    *idx += 1;
                }
                '\\' if *idx + 1 < chars.len() && chars[*idx + 1] != '\n' => {
                    delim.push(chars[*idx + 1]);
                    saw_token = true;
                    *idx += 2;
                }
                ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' | '<' | '>' => break,
                _ => {
                    delim.push(ch);
                    saw_token = true;
                    *idx += 1;
                }
            }
        }
    }
    if saw_token { Some(delim) } else { None }
}

/// 跳过当前换行之后挂起的全部 here-doc 正文，直到各自匹配结束定界符行。
fn skip_heredoc_bodies(chars: &[char], idx: &mut usize, pending: &mut VecDeque<(String, bool)>) {
    while let Some((delimiter, strip_tabs)) = pending.pop_front() {
        while *idx < chars.len() {
            let line_start = *idx;
            while *idx < chars.len() && chars[*idx] != '\n' {
                *idx += 1;
            }
            let line_end = *idx;
            if *idx < chars.len() && chars[*idx] == '\n' {
                *idx += 1;
            }
            let mut line: String = chars[line_start..line_end].iter().collect();
            if line.ends_with('\r') {
                line.pop();
            }
            let candidate = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line.as_str()
            };
            if candidate == delimiter {
                break;
            }
        }
    }
}

/// 轻量 POSIX shell 词法/分段器：正确处理单双引号、反斜杠转义、Shell 注释、here-doc 正文跳过、重定向与命令分隔符。
fn lex_shell_segments(cmd: &str) -> Vec<ShellSegment> {
    let mut raw_segments: Vec<(Vec<LexItem>, bool)> = vec![(Vec::new(), false)];
    let mut pending_heredocs: VecDeque<(String, bool)> = VecDeque::new();
    let mut current_word = String::new();
    let mut has_word = false;
    let mut word_quoted = false;
    let mut in_single = false;
    let mut in_double = false;

    let flush_word =
        |seg: &mut (Vec<LexItem>, bool), word: &mut String, has: &mut bool, quoted: &mut bool| {
            if *has {
                seg.0.push(LexItem::Word {
                    text: std::mem::take(word),
                    quoted: *quoted,
                });
                *has = false;
                *quoted = false;
            }
        };

    let chars: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current_word.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
                i += 1;
            } else if ch == '\\' && i + 1 < chars.len() {
                let next = chars[i + 1];
                if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                    if next != '\n' {
                        current_word.push(next);
                    }
                    i += 2;
                } else {
                    current_word.push(ch);
                    i += 1;
                }
            } else {
                current_word.push(ch);
                i += 1;
            }
            continue;
        }

        // 非引号状态：token 起始位置的 `#` 为 Shell 注释，丢弃至行尾 `\n`。
        if ch == '#' && !has_word {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                has_word = true;
                word_quoted = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                has_word = true;
                word_quoted = true;
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                let next = chars[i + 1];
                if next != '\n' {
                    current_word.push(next);
                    has_word = true;
                }
                i += 2;
            }
            ' ' | '\t' | '\r' => {
                flush_word(
                    raw_segments.last_mut().unwrap(),
                    &mut current_word,
                    &mut has_word,
                    &mut word_quoted,
                );
                i += 1;
            }
            ';' => {
                flush_word(
                    raw_segments.last_mut().unwrap(),
                    &mut current_word,
                    &mut has_word,
                    &mut word_quoted,
                );
                if !raw_segments.last().unwrap().0.is_empty() {
                    raw_segments.push((Vec::new(), false));
                }
                i += 1;
            }
            '\n' => {
                flush_word(
                    raw_segments.last_mut().unwrap(),
                    &mut current_word,
                    &mut has_word,
                    &mut word_quoted,
                );
                if !raw_segments.last().unwrap().0.is_empty() {
                    raw_segments.push((Vec::new(), false));
                }
                i += 1;
                if !pending_heredocs.is_empty() {
                    skip_heredoc_bodies(&chars, &mut i, &mut pending_heredocs);
                }
            }
            '|' => {
                flush_word(
                    raw_segments.last_mut().unwrap(),
                    &mut current_word,
                    &mut has_word,
                    &mut word_quoted,
                );
                let is_logical_or = chars.get(i + 1) == Some(&'|');
                if !raw_segments.last().unwrap().0.is_empty() {
                    if !is_logical_or {
                        raw_segments.last_mut().unwrap().1 = true;
                    }
                    raw_segments.push((Vec::new(), false));
                }
                i += if is_logical_or { 2 } else { 1 };
            }
            '&' => {
                if chars.get(i + 1) == Some(&'>') {
                    flush_word(
                        raw_segments.last_mut().unwrap(),
                        &mut current_word,
                        &mut has_word,
                        &mut word_quoted,
                    );
                    raw_segments
                        .last_mut()
                        .unwrap()
                        .0
                        .push(LexItem::RedirectOut);
                    i += if chars.get(i + 2) == Some(&'>') { 3 } else { 2 };
                } else {
                    flush_word(
                        raw_segments.last_mut().unwrap(),
                        &mut current_word,
                        &mut has_word,
                        &mut word_quoted,
                    );
                    if !raw_segments.last().unwrap().0.is_empty() {
                        raw_segments.push((Vec::new(), false));
                    }
                    i += if chars.get(i + 1) == Some(&'&') { 2 } else { 1 };
                }
            }
            '>' => {
                // 若前导词是纯数字文件描述符（如 `2>` / `1>`），直接消费而不作为普通参数。
                if has_word && !word_quoted && current_word.bytes().all(|b| b.is_ascii_digit()) {
                    current_word.clear();
                    has_word = false;
                } else {
                    flush_word(
                        raw_segments.last_mut().unwrap(),
                        &mut current_word,
                        &mut has_word,
                        &mut word_quoted,
                    );
                }
                if chars.get(i + 1) == Some(&'&') {
                    // 文件描述符复制（如 `2>&1` / `1>&2` / `>&-`），不算文件写入重定向。
                    raw_segments
                        .last_mut()
                        .unwrap()
                        .0
                        .push(LexItem::RedirectIgnore);
                    i += 2;
                } else {
                    raw_segments
                        .last_mut()
                        .unwrap()
                        .0
                        .push(LexItem::RedirectOut);
                    i += if chars.get(i + 1) == Some(&'>') { 2 } else { 1 };
                }
            }
            '<' => {
                if has_word && !word_quoted && current_word.bytes().all(|b| b.is_ascii_digit()) {
                    current_word.clear();
                    has_word = false;
                } else {
                    flush_word(
                        raw_segments.last_mut().unwrap(),
                        &mut current_word,
                        &mut has_word,
                        &mut word_quoted,
                    );
                }
                if chars.get(i + 1) == Some(&'<') {
                    if chars.get(i + 2) == Some(&'<') {
                        // Here-string `<<<` 传递的是字面字符串，不读取文件。
                        raw_segments
                            .last_mut()
                            .unwrap()
                            .0
                            .push(LexItem::RedirectIgnore);
                        i += 3;
                    } else {
                        // Here-doc `<<` / `<<-`：记录定界符，换行后跳过整段正文。
                        let strip_tabs = chars.get(i + 2) == Some(&'-');
                        i += if strip_tabs { 3 } else { 2 };
                        if let Some(delim) = read_heredoc_delimiter(&chars, &mut i) {
                            pending_heredocs.push_back((delim, strip_tabs));
                        }
                    }
                } else if chars.get(i + 1) == Some(&'&') {
                    raw_segments
                        .last_mut()
                        .unwrap()
                        .0
                        .push(LexItem::RedirectIgnore);
                    i += 2;
                } else {
                    raw_segments.last_mut().unwrap().0.push(LexItem::RedirectIn);
                    i += 1;
                }
            }
            _ => {
                current_word.push(ch);
                has_word = true;
                i += 1;
            }
        }
    }

    flush_word(
        raw_segments.last_mut().unwrap(),
        &mut current_word,
        &mut has_word,
        &mut word_quoted,
    );

    let mut segments = Vec::new();
    for (items, piped_to_next) in raw_segments {
        if items.is_empty() {
            continue;
        }
        let mut seg = ShellSegment {
            piped_to_next,
            ..Default::default()
        };
        let mut idx = 0;
        while idx < items.len() {
            match &items[idx] {
                LexItem::RedirectOut => {
                    if let Some(LexItem::Word { text, .. }) = items.get(idx + 1) {
                        seg.redirect_out_targets.push(text.clone());
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
                LexItem::RedirectIn => {
                    if let Some(LexItem::Word { text, .. }) = items.get(idx + 1) {
                        seg.redirect_in_targets.push(text.clone());
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
                LexItem::RedirectIgnore => {
                    if matches!(items.get(idx + 1), Some(LexItem::Word { .. })) {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
                LexItem::Word { text, quoted } => {
                    seg.args.push((text.clone(), *quoted));
                    idx += 1;
                }
            }
        }
        segments.push(seg);
    }

    segments
}

/// 跳过前导环境变量赋值（`FOO=bar`）和常见包装器（`env` / `command` / `nohup` / `time` / `sudo`），定位实际命令起点。
fn command_start_index(args: &[(String, bool)]) -> Option<usize> {
    let mut idx = 0;
    while idx < args.len() {
        let (word, quoted) = &args[idx];
        if !quoted && is_env_assignment(word) {
            idx += 1;
            continue;
        }
        let base = executable_basename(word);
        match base {
            "env" => {
                idx += 1;
                while idx < args.len() {
                    let (w, q) = &args[idx];
                    if w == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(w.as_str(), "-u" | "-C" | "-S") {
                        idx = (idx + 2).min(args.len());
                        continue;
                    }
                    if w.starts_with('-') || (!q && is_env_assignment(w)) {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                continue;
            }
            "command" => {
                idx += 1;
                while idx < args.len() {
                    let w = args[idx].0.as_str();
                    if w == "--" {
                        idx += 1;
                        break;
                    }
                    if !w.starts_with('-') {
                        break;
                    }
                    // `command -v` / `command -V` 属于命令路径查询，不执行目标命令。
                    if !w.starts_with("--") && (w.contains('v') || w.contains('V')) {
                        return None;
                    }
                    idx += 1;
                }
                continue;
            }
            "builtin" | "nohup" | "time" => {
                idx += 1;
                while idx < args.len() && args[idx].0.starts_with('-') {
                    idx += 1;
                }
                continue;
            }
            "sudo" => {
                idx += 1;
                while idx < args.len() && args[idx].0.starts_with('-') {
                    if matches!(args[idx].0.as_str(), "-u" | "-g" | "-C" | "-p") {
                        idx = (idx + 2).min(args.len());
                    } else {
                        idx += 1;
                    }
                }
                continue;
            }
            _ => return Some(idx),
        }
    }
    None
}

fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| (b.is_ascii_alphabetic() || b == b'_') || (i > 0 && b.is_ascii_digit()))
}

fn executable_basename(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.contains("ORCA_CLI_COMMAND") {
        return "orca";
    }
    let after_slash = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    after_slash
        .strip_suffix(".exe")
        .or_else(|| after_slash.strip_suffix(".cmd"))
        .or_else(|| after_slash.strip_suffix(".bat"))
        .unwrap_or(after_slash)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindAction {
    MetadataOnly,
    Read,
    Maint,
}

fn handle_shell_command(cmd: &str, ts: i64, acc: &mut SessionAccumulator, depth: usize) {
    if depth > 2 {
        return;
    }
    let segments = lex_shell_segments(cmd);
    for (seg_idx, seg) in segments.iter().enumerate() {
        let mut seg_business = BTreeSet::new();
        let mut seg_maint = BTreeSet::new();

        // 1. 未加引号的输出重定向目标（忽略 /dev/null）始终归类为维护改动。
        for target in &seg.redirect_out_targets {
            if target != "/dev/null" {
                for skill in extract_skill_md_names(target) {
                    seg_maint.insert(skill);
                }
            }
        }
        // 输入重定向（如 `< skills/foo/SKILL.md`）归为读取。
        for target in &seg.redirect_in_targets {
            for skill in extract_skill_md_names(target) {
                seg_business.insert(skill);
            }
        }

        let Some((cmd_entry, rest)) = command_start_index(&seg.args)
            .and_then(|cmd_idx| seg.args.get(cmd_idx..))
            .and_then(|slice| slice.split_first())
        else {
            flush_segment_hits(seg_business, seg_maint, ts, acc);
            continue;
        };
        let base = executable_basename(&cmd_entry.0);

        // 2. 处理 `sh -c / bash -c / zsh -lc` 包装的子脚本。
        if matches!(base, "sh" | "bash" | "zsh")
            && let Some(inner_script) = extract_shell_c_script(rest)
        {
            flush_segment_hits(seg_business, seg_maint, ts, acc);
            handle_shell_command(inner_script, ts, acc, depth + 1);
            continue;
        }

        // 3. 仅当 `orca` 位于实际命令位置，且后续参数依次为 `skills get <name>` 时计入调用。
        if base == "orca"
            && let Some(skill) = match_orca_skills_get_args(rest)
        {
            seg_business.insert(skill);
        }

        // 4. 按命令段语义判定其余参数中的 `.../skills/<name>/SKILL.md` 是业务读取、维护改动还是纯文本/元数据提及。
        if base == "cp" {
            classify_cp_segment(rest, &mut seg_business, &mut seg_maint);
        } else if base == "find" {
            match classify_find_action(rest, &segments, seg_idx) {
                FindAction::Read => {
                    for (arg, _) in rest {
                        for skill in extract_skill_md_names(arg) {
                            seg_business.insert(skill);
                        }
                    }
                }
                FindAction::Maint => {
                    for (arg, _) in rest {
                        for skill in extract_skill_md_names(arg) {
                            seg_maint.insert(skill);
                        }
                    }
                }
                FindAction::MetadataOnly => {}
            }
        } else if is_maint_segment(base, rest) {
            for (arg, _) in rest {
                for skill in extract_skill_md_names(arg) {
                    seg_maint.insert(skill);
                }
            }
        } else if !is_non_reading_command(base) {
            for (arg, _) in rest {
                for skill in extract_skill_md_names(arg) {
                    seg_business.insert(skill);
                }
            }
        }

        flush_segment_hits(seg_business, seg_maint, ts, acc);
    }
}

/// 判定 `find` 是否携带 `-exec`/`-execdir`/`-ok`/`-okdir`/`-delete`，或下游同管道通过 `xargs` 执行读取/维护命令。
fn classify_find_action(
    rest: &[(String, bool)],
    segments: &[ShellSegment],
    seg_idx: usize,
) -> FindAction {
    let mut action = FindAction::MetadataOnly;
    let mut i = 0;
    while i < rest.len() {
        let word = rest[i].0.as_str();
        if word == "-delete" {
            return FindAction::Maint;
        }
        if matches!(word, "-exec" | "-execdir" | "-ok" | "-okdir") {
            let sub_start = (i + 1).min(rest.len());
            let mut sub_end = sub_start;
            while sub_end < rest.len() && !matches!(rest[sub_end].0.as_str(), ";" | "+") {
                sub_end += 1;
            }
            let sub_args = rest.get(sub_start..sub_end).unwrap_or(&[]);
            if let Some((sub_cmd, sub_rest)) = command_start_index(sub_args)
                .and_then(|idx| sub_args.get(idx..))
                .and_then(|slice| slice.split_first())
            {
                let sub_base = executable_basename(&sub_cmd.0);
                if is_maint_segment(sub_base, sub_rest) {
                    return FindAction::Maint;
                }
                if !is_non_reading_command(sub_base) {
                    action = FindAction::Read;
                }
            }
            i = sub_end.saturating_add(1);
            continue;
        }
        i += 1;
    }

    if action != FindAction::MetadataOnly {
        return action;
    }

    // 沿同一管道链向下游检查 `xargs <cmd>` 语义。
    let mut cur = seg_idx;
    while cur < segments.len() && segments[cur].piped_to_next {
        let next = cur + 1;
        let Some(next_seg) = segments.get(next) else {
            break;
        };
        if let Some((next_cmd, next_rest)) = command_start_index(&next_seg.args)
            .and_then(|idx| next_seg.args.get(idx..))
            .and_then(|slice| slice.split_first())
        {
            let next_base = executable_basename(&next_cmd.0);
            if next_base == "xargs" {
                return classify_xargs_target(next_rest);
            }
        }
        cur = next;
    }

    FindAction::MetadataOnly
}

/// 解析 `xargs` 后的目标命令（无目标命令或末位选项缺参时安全返回 `MetadataOnly`，绝不越界）。
fn classify_xargs_target(args: &[(String, bool)]) -> FindAction {
    let mut i = 0;
    while i < args.len() {
        let w = args[i].0.as_str();
        if w == "--" {
            i += 1;
            break;
        }
        if !w.starts_with('-') {
            break;
        }
        if matches!(
            w,
            "-I" | "-L" | "-l" | "-n" | "-P" | "-s" | "-E" | "-e" | "-d" | "-a" | "-R" | "-J"
        ) {
            // 选项缺少后续参数时，安全跳过该残缺段并返回 MetadataOnly。
            if i + 1 >= args.len() {
                return FindAction::MetadataOnly;
            }
            i = (i + 2).min(args.len());
        } else {
            i += 1;
        }
    }
    let Some(sub_args) = args.get(i..) else {
        return FindAction::MetadataOnly;
    };
    let Some((sub_cmd, sub_rest)) = command_start_index(sub_args)
        .and_then(|idx| sub_args.get(idx..))
        .and_then(|slice| slice.split_first())
    else {
        return FindAction::MetadataOnly;
    };
    let sub_base = executable_basename(&sub_cmd.0);
    if is_maint_segment(sub_base, sub_rest) {
        FindAction::Maint
    } else if !is_non_reading_command(sub_base) {
        FindAction::Read
    } else {
        FindAction::MetadataOnly
    }
}

fn flush_segment_hits(
    seg_business: BTreeSet<String>,
    seg_maint: BTreeSet<String>,
    ts: i64,
    acc: &mut SessionAccumulator,
) {
    for skill in &seg_maint {
        acc.record_maint(skill.clone(), ts);
    }
    for skill in seg_business {
        if !seg_maint.contains(&skill) {
            acc.record_business(skill, ts);
        }
    }
}

fn extract_shell_c_script(args: &[(String, bool)]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let word = args[i].0.as_str();
        if word == "--" {
            break;
        }
        if word.starts_with('-') && !word.starts_with("--") && word.contains('c') {
            return args.get(i + 1).map(|(s, _)| s.as_str());
        }
        if !word.starts_with('-') {
            break;
        }
        i += 1;
    }
    None
}

fn match_orca_skills_get_args(args: &[(String, bool)]) -> Option<String> {
    let [a0, a1, a2, ..] = args else {
        return None;
    };
    if a0.0 != "skills" || a1.0 != "get" {
        return None;
    }
    let target = a2.0.as_str();
    if target.starts_with('-')
        || ORCA_DOC_SUBITEMS.contains(&target)
        || !is_valid_skill_name(target)
    {
        return None;
    }
    Some(target.to_string())
}

fn classify_cp_segment(
    args: &[(String, bool)],
    seg_business: &mut BTreeSet<String>,
    seg_maint: &mut BTreeSet<String>,
) {
    let mut positional: Vec<&str> = Vec::new();
    let mut target_dir: Option<&str> = None;
    let mut end_of_flags = false;
    let mut i = 0;
    while i < args.len() {
        let word = args[i].0.as_str();
        if !end_of_flags && word == "--" {
            end_of_flags = true;
            i += 1;
            continue;
        }
        if !end_of_flags && word == "-t" {
            target_dir = args.get(i + 1).map(|(s, _)| s.as_str());
            i = (i + 2).min(args.len());
            continue;
        }
        if !end_of_flags && let Some(dir) = word.strip_prefix("--target-directory=") {
            target_dir = Some(dir);
            i += 1;
            continue;
        }
        if !end_of_flags && word.starts_with('-') {
            i += 1;
            continue;
        }
        positional.push(word);
        i += 1;
    }

    if let Some(dir) = target_dir {
        for skill in extract_skill_md_names(dir) {
            seg_maint.insert(skill);
        }
        for src in positional {
            for skill in extract_skill_md_names(src) {
                seg_business.insert(skill);
            }
        }
    } else if let Some((dst, sources)) = positional.split_last() {
        for skill in extract_skill_md_names(dst) {
            seg_maint.insert(skill);
        }
        for src in sources {
            for skill in extract_skill_md_names(src) {
                seg_business.insert(skill);
            }
        }
    }
}

/// 不读取文件正文的打印、元数据或命令查询指令：其普通参数中的 `SKILL.md` 路径不计为业务读取。
fn is_non_reading_command(base: &str) -> bool {
    matches!(
        base,
        "printf"
            | "echo"
            | "true"
            | "false"
            | "test"
            | "["
            | "[["
            | "dirname"
            | "basename"
            | "realpath"
            | "readlink"
            | "stat"
            | "ls"
            | "ll"
            | "tree"
            | "find"
            | "fd"
            | "mkdir"
            | "rmdir"
            | "which"
            | "type"
            | "hash"
            | "whereis"
            | "cd"
            | "pushd"
            | "popd"
            | "pwd"
            | "export"
            | "unset"
            | "alias"
            | "unalias"
            | "declare"
            | "local"
            | "readonly"
            | "ln"
    )
}

fn is_maint_segment(base: &str, args: &[(String, bool)]) -> bool {
    if base.contains("lint-rules-repo") || args.iter().any(|(a, _)| a.contains("lint-rules-repo")) {
        return true;
    }
    if matches!(
        base,
        "tee" | "mv" | "rm" | "touch" | "truncate" | "chmod" | "chown"
    ) {
        return true;
    }
    if matches!(base, "sed" | "perl") {
        let mut i = 0;
        while i < args.len() {
            let word = args[i].0.as_str();
            if word == "--" {
                break;
            }
            if matches!(word, "-e" | "-f") {
                i = (i + 2).min(args.len());
                continue;
            }
            if word == "--in-place"
                || word.starts_with("--in-place=")
                || word == "-i"
                || word.starts_with("-i")
                || (word.starts_with('-') && !word.starts_with("--") && word.contains('i'))
            {
                return true;
            }
            i += 1;
        }
        return false;
    }
    if base == "git" {
        let mut i = 0;
        while i < args.len() {
            let word = args[i].0.as_str();
            if matches!(word, "-C" | "-c" | "--git-dir" | "--work-tree") {
                i = (i + 2).min(args.len());
                continue;
            }
            if word.starts_with('-') {
                i += 1;
                continue;
            }
            return matches!(
                word,
                "diff"
                    | "log"
                    | "show"
                    | "add"
                    | "commit"
                    | "checkout"
                    | "restore"
                    | "reset"
                    | "rm"
                    | "mv"
                    | "blame"
            );
        }
    }
    false
}

/// 从任意路径或文本中提取 `.../skills/<name>/SKILL.md` 中的 `<name>`。
pub fn extract_skill_md_names(text: &str) -> Vec<String> {
    let normalized = text.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let needle = b"skills/";
    let mut results = Vec::new();
    let mut pos = 0;

    while let Some(offset) = find_subslice(&bytes[pos..], needle) {
        let start = pos + offset;
        let valid_boundary = start == 0 || is_path_prefix_boundary(bytes[start - 1]);
        let name_start = start + needle.len();
        pos = name_start;
        if !valid_boundary {
            continue;
        }
        let rest = &normalized[name_start..];
        let Some(slash_idx) = rest.find('/') else {
            continue;
        };
        let name = &rest[..slash_idx];
        let after_slash = &rest[slash_idx + 1..];
        if !after_slash.starts_with("SKILL.md") {
            continue;
        }
        let after_md = after_slash.as_bytes().get("SKILL.md".len()).copied();
        if let Some(ch) = after_md
            && (ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'-' || ch == b'.')
        {
            continue;
        }
        if is_valid_skill_name(name) {
            results.push(name.to_string());
        }
    }

    results
}

/// 从 shell 命令文本中提取位于实际命令位置的 `orca skills get <name>`，排除 `--` 参数、引号文本与 Orca CLI 文档子项。
pub fn extract_orca_skills_get(cmd: &str) -> Vec<String> {
    let mut results = Vec::new();
    for seg in lex_shell_segments(cmd) {
        let Some((cmd_entry, rest)) = command_start_index(&seg.args)
            .and_then(|cmd_idx| seg.args.get(cmd_idx..))
            .and_then(|slice| slice.split_first())
        else {
            continue;
        };
        let base = executable_basename(&cmd_entry.0);
        if base == "orca"
            && let Some(skill) = match_orca_skills_get_args(rest)
        {
            results.push(skill);
        } else if matches!(base, "sh" | "bash" | "zsh")
            && let Some(inner) = extract_shell_c_script(rest)
        {
            results.extend(extract_orca_skills_get(inner));
        }
    }
    results
}

/// 判断整段 shell 命令是否包含写/改/维护类命令或非 `/dev/null` 的未加引号输出重定向（单段判定辅助函数）。
pub fn is_maint_shell_command(cmd: &str) -> bool {
    for seg in lex_shell_segments(cmd) {
        if seg
            .redirect_out_targets
            .iter()
            .any(|target| target != "/dev/null")
        {
            return true;
        }
        if let Some((cmd_entry, rest)) = command_start_index(&seg.args)
            .and_then(|cmd_idx| seg.args.get(cmd_idx..))
            .and_then(|slice| slice.split_first())
        {
            let base = executable_basename(&cmd_entry.0);
            if is_maint_segment(base, rest) {
                return true;
            }
        }
    }
    false
}

fn normalize_claude_skill_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = trimmed.rsplit(':').next().unwrap_or(trimmed).trim();
    if is_valid_skill_name(candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn is_valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_path_prefix_boundary(b: u8) -> bool {
    matches!(
        b,
        b'/' | b'\\'
            | b' '
            | b'\t'
            | b'\n'
            | b'\r'
            | b'"'
            | b'\''
            | b'`'
            | b'='
            | b':'
            | b'('
            | b'['
            | b'{'
            | b','
            | b';'
    )
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn collect_strings(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_strings_inner(value, &mut out, 0);
    out
}

fn collect_strings_inner(value: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 8 {
        return;
    }
    match value {
        Value::String(s) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(s)
                && matches!(parsed, Value::Object(_) | Value::Array(_))
            {
                collect_strings_inner(&parsed, out, depth + 1);
            } else {
                out.push(s.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_strings_inner(item, out, depth + 1);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_strings_inner(val, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn extract_command_strings(value: &Value) -> Vec<String> {
    let parsed_holder;
    let target = if let Value::String(s) = value {
        if let Ok(parsed) = serde_json::from_str::<Value>(s)
            && matches!(parsed, Value::Object(_))
        {
            parsed_holder = parsed;
            &parsed_holder
        } else {
            return vec![s.clone()];
        }
    } else {
        value
    };

    if let Value::Object(map) = target {
        let mut cmds = Vec::new();
        for key in ["CommandLine", "command", "cmd", "script"] {
            if let Some(val) = map.get(key) {
                match val {
                    Value::String(s) => cmds.push(s.clone()),
                    Value::Array(arr) => {
                        let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                        if !joined.is_empty() {
                            cmds.push(joined.join(" "));
                        }
                    }
                    _ => {}
                }
            }
        }
        if !cmds.is_empty() {
            return cmds;
        }
    }
    collect_strings(target)
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    match value {
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.timestamp_millis()),
        Value::Number(n) => {
            let raw = n.as_i64()?;
            if raw > 1_000_000_000_000_000 {
                Some(raw / 1000)
            } else if raw > 1_000_000_000_000 {
                Some(raw)
            } else if raw > 1_000_000_000 {
                Some(raw * 1000)
            } else {
                None
            }
        }
        _ => None,
    }
}
