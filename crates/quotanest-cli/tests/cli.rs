//! 命令行的解析、输出形状与退出码。
//!
//! 选项名、用法文本、错误消息、退出码与探针输出**都是用户与脚本看得见的契约**，
//! 所以逐字钉死：改动它们等于改动对外行为，这里必须先变红。

use std::collections::BTreeMap;
use std::process::Command;

use chrono::{Local, TimeDelta, TimeZone, Utc};
use quotanest_cli::{
    EXIT_FAILURE, EXIT_USAGE, Invocation, ServeArgs, format_duration, format_fixed1, format_local,
    installation_lines, parse, probe_usage, quota_lines, root_usage, serve_usage,
};
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_protocol::models::QuotaWindow;

// ------------------------------------------------------------------ 测试工具

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_string).collect()
}

fn serve(line: &str) -> ServeArgs {
    match parse(&args(line)).expect("应当解析得出") {
        Invocation::Serve(parsed) => parsed,
        other => panic!("期望 serve，得到 {other:?}"),
    }
}

/// 跑一次真正的可执行文件，返回（退出码、stdout、stderr）。
fn run(arguments: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_quotanest"))
        .args(arguments)
        .output()
        .expect("跑得起来");
    (
        output.status.code().expect("不是被信号打死的"),
        String::from_utf8(output.stdout).expect("输出是 UTF-8"),
        String::from_utf8(output.stderr).expect("输出是 UTF-8"),
    )
}

// ------------------------------------------------------------------ 选项解析

#[test]
fn serve的缺省值() {
    assert_eq!(
        serve("serve"),
        ServeArgs {
            port: "47830".to_string(),
            name: None,
            history: "24".to_string(),
            discovery: true,
        }
    );
}

#[test]
fn 长选项分开写与带等号写都认() {
    let spaced = serve("serve --port 8080 --name mac --history 6");
    let inline = serve("serve --port=8080 --name=mac --history=6");

    assert_eq!(spaced, inline);
    assert_eq!(spaced.port, "8080");
    assert_eq!(spaced.name.as_deref(), Some("mac"));
    assert_eq!(spaced.history, "6");
}

#[test]
fn 短选项分开写与粘着写都认() {
    let spaced = serve("serve -p 8080 -n mac");
    let glued = serve("serve -p8080 -nmac");

    assert_eq!(spaced, glued);
    assert_eq!(glued.port, "8080");
    assert_eq!(glued.name.as_deref(), Some("mac"));
}

#[test]
fn no开头的写法关掉发现() {
    assert!(!serve("serve --no-discovery").discovery);
    assert!(serve("serve --discovery").discovery);
    // 后面的覆盖前面的，与 package:args 一致。
    assert!(serve("serve --no-discovery --discovery").discovery);
}

#[test]
fn 端口不是数字时不算用法错误留给serve自己去报() {
    // 先解析选项再 parse 数字：数字格式错误不是「用法错误」，退出码 255 不是 64。
    assert_eq!(serve("serve --port abc").port, "abc");
}

#[test]
fn 不认识的长选项报的消息逐字钉死() {
    let error = parse(&args("serve --bogus")).expect_err("应当是用法错误");

    assert_eq!(error.message, "Could not find an option named \"--bogus\".");
    assert_eq!(error.usage, serve_usage());
}

#[test]
fn 不认识的短选项报的是另一句() {
    let error = parse(&args("serve -x")).expect_err("应当是用法错误");

    assert_eq!(error.message, "Could not find an option or flag \"-x\".");
}

#[test]
fn 选项缺值时报missingargument() {
    let error = parse(&args("serve --port")).expect_err("应当是用法错误");

    assert_eq!(error.message, "Missing argument for \"--port\".");
}

#[test]
fn probe认claude与codex与antigravity三个位置参数() {
    assert_eq!(
        parse(&args("probe claude")).expect("应当解析得出"),
        Invocation::Probe("claude".to_string())
    );
    assert_eq!(
        parse(&args("probe codex")).expect("应当解析得出"),
        Invocation::Probe("codex".to_string())
    );
    assert_eq!(
        parse(&args("probe antigravity")).expect("应当解析得出"),
        Invocation::Probe("antigravity".to_string())
    );
}

#[test]
fn probe的参数不是一个或不认识时报同一句话() {
    for line in ["probe", "probe foo", "probe claude codex"] {
        let error = parse(&args(line)).expect_err("应当是用法错误");
        assert_eq!(
            error.message,
            "Expected a single positional argument: claude, codex, or antigravity."
        );
        assert_eq!(error.usage, probe_usage());
    }
}

#[test]
fn 不认识的命令连同根用法一起报() {
    let error = parse(&args("bogus")).expect_err("应当是用法错误");

    assert_eq!(error.message, "Could not find a command named \"bogus\".");
    assert_eq!(error.usage, root_usage());
    // UsageException.toString() 是消息、空行、用法。
    assert_eq!(
        error.text(),
        format!(
            "Could not find a command named \"bogus\".\n\n{}",
            root_usage()
        )
    );
}

#[test]
fn 不给参数与help都打用法() {
    let empty = parse(&[]).expect("应当解析得出");
    let dash_h = parse(&args("-h")).expect("应当解析得出");
    let help = parse(&args("help")).expect("应当解析得出");

    assert_eq!(empty, dash_h);
    assert_eq!(empty, help);
    match empty {
        Invocation::Usage(text) => {
            assert!(text.starts_with("QuotaNest server: reads AI coding agent"));
            assert!(text.contains("Available commands:"));
        }
        other => panic!("期望用法，得到 {other:?}"),
    }
}

#[test]
fn help加子命令打的是那个子命令的描述与用法() {
    match parse(&args("help serve")).expect("应当解析得出") {
        Invocation::Usage(text) => {
            assert_eq!(
                text,
                format!("Run the server in the foreground.\n\n{}", serve_usage())
            );
        }
        other => panic!("期望用法，得到 {other:?}"),
    }
    let error = parse(&args("help bogus")).expect_err("应当是用法错误");
    assert_eq!(error.message, "Could not find a command named \"bogus\".");
}

// --------------------------------------------------------------- 探针的输出形状

#[test]
fn 安装信息那几行逐字钉死() {
    let info = AgentInfo::new("claude", "Claude Code");
    let installation = Installation {
        executable: Some("/Users/x/.local/bin/claude".to_string()),
        data_directories: vec!["/Users/x/.claude/projects".to_string()],
        version: None,
        details: BTreeMap::from([
            ("configDir".to_string(), "/Users/x/.claude".to_string()),
            ("projectsExists".to_string(), "true".to_string()),
        ]),
    };

    assert_eq!(
        installation_lines(&info, &installation),
        [
            "Claude Code",
            "  executable:      /Users/x/.local/bin/claude",
            // 读不到版本时打一个短横。
            "  version:         -",
            "  dataDirectories: /Users/x/.claude/projects",
            "  details.configDir: /Users/x/.claude",
            "  details.projectsExists: true",
        ]
    );
}

#[test]
fn 窗口那几行逐字钉死() {
    let window = QuotaWindow {
        id: "claude:five_hour".to_string(),
        vendor: "claude".to_string(),
        label: "5 小时".to_string(),
        remaining_pct: 81.0,
        observed_at: Utc.with_ymd_and_hms(2026, 9, 19, 10, 0, 0).unwrap(),
        reset_at: None,
        window_duration: Some(TimeDelta::hours(5)),
        account_key: Some("abc".to_string()),
        model_family: None,
    };

    assert_eq!(
        quota_lines(&[window], Some("max_20x"), true),
        [
            "  window: claude:five_hour",
            "    label:          5 小时",
            "    remainingPct:   81.0",
            "    resetAt:        -",
            "    windowDuration: 5:00:00.000000",
            "    modelFamily:    -",
            "  plan: max_20x",
            // 只报有无，原始账号标识不出现在任何输出里。
            "  账号：有",
        ]
    );
}

#[test]
fn 没有窗口没有套餐没有账号时只剩最后两行() {
    assert_eq!(quota_lines(&[], None, false), ["  plan: -", "  账号：无"]);
}

// ----------------------------------------------------------------- 格式化规则

#[test]
fn 保留一位小数时正好一半往远离零的方向进() {
    // 关键的一条：12.25 正好是一半，要进到 12.3；`{:.1}` 会给 12.2（进到偶数）。
    let expected = [
        (12.25, "12.3"),
        (-12.25, "-12.3"),
        (0.25, "0.3"),
        (2.5, "2.5"),
        // 这个 double 的精确值略小于一半（9.9499…），所以不进位；
        // 「正好一半才进位」与「看起来像一半就进位」在这里分道扬镳。
        (9.95, "9.9"),
        (12.35, "12.3"),
        (0.35, "0.3"),
        // 精确值略大于一半。
        (0.05, "0.1"),
        // 进位跨过整数位。
        (99.95, "100.0"),
        (100.0, "100.0"),
        (0.0, "0.0"),
    ];

    for (value, rendered) in expected {
        assert_eq!(format_fixed1(value), rendered, "{value} 打错了");
    }
}

#[test]
fn 本地时间的小数位是三位或六位() {
    let millis =
        Utc.with_ymd_and_hms(2026, 9, 19, 5, 54, 34).unwrap() + TimeDelta::milliseconds(583);
    let micros = millis + TimeDelta::microseconds(134);

    let head = |value: &chrono::DateTime<Utc>| {
        value
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    };
    // 亚毫秒三位为 0 写三位，否则写六位，与线上格式同一条规则。
    assert_eq!(format_local(&millis), format!("{}.583", head(&millis)));
    assert_eq!(format_local(&micros), format!("{}.583134", head(&micros)));
    // 打的是本机时区那一刻，不是 UTC 的那一刻。
    assert_eq!(
        format_local(&millis),
        format!(
            "{}.583",
            millis.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S")
        )
    );
}

#[test]
fn 时长的形状是小时不补零分秒两位微秒六位() {
    assert_eq!(format_duration(TimeDelta::hours(5)), "5:00:00.000000");
    assert_eq!(format_duration(TimeDelta::days(7)), "168:00:00.000000");
    assert_eq!(format_duration(TimeDelta::minutes(90)), "1:30:00.000000");
    assert_eq!(format_duration(TimeDelta::zero()), "0:00:00.000000");
    assert_eq!(
        format_duration(TimeDelta::hours(1) + TimeDelta::microseconds(7)),
        "1:00:00.000007"
    );
    assert_eq!(format_duration(-TimeDelta::hours(1)), "-1:00:00.000000");
}

// ------------------------------------------------------------ 真正跑一次可执行文件

#[test]
fn help打到标准输出并以零退出() {
    let (code, stdout, stderr) = run(&["--help"]);

    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        format!(
            "QuotaNest server: reads AI coding agent quota and activity on this computer and serves it to your other devices.\n\n{}\n",
            root_usage()
        )
    );
    assert_eq!(stderr, "");
}

#[test]
fn 用法错误打到标准错误并以六十四退出() {
    let (code, stdout, stderr) = run(&["bogus"]);

    assert_eq!(code, EXIT_USAGE);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        format!(
            "Could not find a command named \"bogus\".\n\n{}\n",
            root_usage()
        )
    );
}

#[test]
fn probe少给参数也是六十四() {
    let (code, stdout, stderr) = run(&["probe"]);

    assert_eq!(code, EXIT_USAGE);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("Expected a single positional argument: claude, codex, or antigravity.")
    );
}

#[test]
fn history不是正数或大到溢出都不启动服务而是二百五十五退出() {
    let (code, stdout, stderr) = run(&["serve", "--history", "0"]);
    assert_eq!(code, EXIT_FAILURE);
    assert_eq!(stdout, "");
    assert!(stderr.contains("--history 要一个正数的小时数"), "{stderr}");

    let (code, stdout, stderr) = run(&["serve", "--history", "9223372036854775807"]);
    assert_eq!(code, EXIT_FAILURE);
    assert_eq!(stdout, "");
    assert!(stderr.contains("--history 太大"), "{stderr}");
}
