//! 子进程运行器的用例。
//!
//! 真进程上测：用 `/bin/cat`、`/bin/sh`、`/bin/sleep` 这三个到处都有的程序，
//! 不引入 fixture 脚本。拉起进程的那几条加 `#[cfg(unix)]`；
//! 拼命令行的那几条与平台无关，三平台都跑。

use quotanest_collector::platform::{LaunchStyle, SpawnPlan, plan_spawn};

/// 把参数表写成 `Vec<String>`。
fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

// ======================================== 拼命令行：Windows 的 `.cmd` 包装脚本
//
// 这三条在 macOS 上也跑得了，因为 [`LaunchStyle`] 是个普通的值而不是 `#[cfg]`——
// 否则 Windows 那条分支永远没人测。

#[test]
fn windows_下_cmd_包装脚本经_cmd_c_拉起() {
    assert_eq!(
        plan_spawn(
            LaunchStyle::Windows,
            r"C:\Users\alice\AppData\Roaming\npm\claude.cmd",
            &args(&["--version"]),
        ),
        SpawnPlan {
            program: "cmd".to_string(),
            arguments: args(&[
                "/C",
                r"C:\Users\alice\AppData\Roaming\npm\claude.cmd",
                "--version",
            ]),
        }
    );
    // `.bat` 同理，大小写不敏感。
    assert_eq!(
        plan_spawn(LaunchStyle::Windows, r"C:\tmp\Run.BAT", &[]).program,
        "cmd"
    );
}

#[test]
fn windows_下非包装脚本原样拉起() {
    assert_eq!(
        plan_spawn(LaunchStyle::Windows, r"C:\tmp\codex.exe", &args(&["mcp"])),
        SpawnPlan {
            program: r"C:\tmp\codex.exe".to_string(),
            arguments: args(&["mcp"]),
        }
    );
}

#[test]
fn posix_下一律原样拉起_不经_shell() {
    // 名字碰巧以 .cmd 结尾也不该被包进 shell，免得参数被二次解析。
    assert_eq!(
        plan_spawn(
            LaunchStyle::Posix,
            "/usr/local/bin/weird.cmd",
            &args(&["a b"])
        ),
        SpawnPlan {
            program: "/usr/local/bin/weird.cmd".to_string(),
            arguments: args(&["a b"]),
        }
    );
}

// ======================================== 真进程

#[cfg(unix)]
mod posix {
    use super::*;

    use quotanest_collector::platform::{IoProcessRunner, TerminationPolicy};
    use quotanest_core::ports::ProcessRunner;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc;

    /// 收完一条行流里剩下的全部行。
    async fn drain(mut lines: mpsc::Receiver<String>) -> Vec<String> {
        let mut collected = Vec::new();
        while let Some(line) = lines.recv().await {
            collected.push(line);
        }
        collected
    }

    #[tokio::test]
    async fn cat_往返_写进去的行原样读回来() {
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/cat", &[], None, None)
            .await
            .expect("/bin/cat 到处都有");
        let stdout = process.take_stdout_lines().expect("行流只取一次");

        process.write_line("hello").expect("写得进去");
        process.write_line("world").expect("写得进去");
        process.close_stdin().await.expect("关得上");

        assert_eq!(drain(stdout).await, ["hello", "world"]);
        assert_eq!(process.exit_code().await, 0);
    }

    #[tokio::test]
    async fn 只取_stdout_时_stderr_也被排空_一兆字节不会把子进程堵死() {
        // tr 往 stderr 灌 1 MiB（远超管道缓冲），stdout 只有一行 done。
        // 没有排空 stderr 的话子进程会卡在写 stderr 上，下面两个断言都会超时。
        let runner = IoProcessRunner::host();
        let process = runner
            .start(
                "/bin/sh",
                &args(&[
                    "-c",
                    r"head -c 1048576 /dev/zero | tr '\0' x 1>&2; echo done",
                ]),
                None,
                None,
            )
            .await
            .expect("/bin/sh 到处都有");
        let stdout = process.take_stdout_lines().expect("行流只取一次");
        // 故意不取 stderr：排空是这一层的责任，不是调用方的。

        // 这两个时限只为「卡死了就别挂在这儿」，不是在测延迟——没排空 stderr 的话
        // 子进程会永远卡住，多久都等不出结果。给得宽一点，免得机器忙的时候假红。
        let lines = tokio::time::timeout(Duration::from_secs(20), drain(stdout))
            .await
            .expect("没卡死的话早该读完 stdout 了");
        assert_eq!(lines, ["done"]);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(20), process.exit_code())
                .await
                .expect("没卡死的话早该退出了"),
            0
        );
    }

    #[tokio::test]
    async fn kill_结束_sleep_三十秒并等到退出() {
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sleep", &args(&["30"]), None, None)
            .await
            .expect("/bin/sleep 到处都有");

        tokio::time::timeout(Duration::from_secs(3), process.kill())
            .await
            .expect("3 秒内该结束")
            .expect("结束不该报错");

        // kill() 返回时退出码必须已经拿到了，所以这里不该再等。
        // POSIX 上被信号结束的进程，退出码是信号号的相反数：-15 = SIGTERM，
        // 说明礼貌请求就够了，没走到强杀。
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(100), process.exit_code())
                .await
                .expect("退出码已经在手上了"),
            -15
        );
    }

    #[tokio::test]
    async fn 退出码原样透传() {
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sh", &args(&["-c", "exit 3"]), None, None)
            .await
            .expect("/bin/sh 到处都有");
        assert_eq!(process.exit_code().await, 3);
    }

    #[tokio::test]
    async fn 进程退出后_kill_write_line_close_stdin_都不报错() {
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sh", &args(&["-c", "exit 0"]), None, None)
            .await
            .expect("/bin/sh 到处都有");
        assert_eq!(process.exit_code().await, 0);

        process.write_line("没人收了").expect("静默丢弃，不报错");
        process.close_stdin().await.expect("不报错");
        process.kill().await.expect("不报错");
        // 再来一遍，验证幂等。
        process.close_stdin().await.expect("幂等");
        process.kill().await.expect("幂等");
        process.write_line("还是没人收").expect("静默丢弃，不报错");

        assert_eq!(process.exit_code().await, 0);
    }

    #[tokio::test]
    async fn 子进程忽略_sigterm_时_kill_升级成_sigkill() {
        let runner = IoProcessRunner::host().with_grace(Duration::from_millis(500));
        let process = runner
            .start(
                "/bin/sh",
                // `exec` 不能省：不 exec 的话 sh 会 fork 一个 sleep 子进程，
                // 我们杀的是 sh，那个 sleep 就成了孤儿，**还攥着我们的 stdout 管道**，
                // 要到 30 秒后才散伙。exec 让 sh 把自己换成 sleep，杀的就是 sleep 本身。
                // `trap "" TERM` 装的是 SIG_IGN，而 SIG_IGN 跨 exec 继承，所以换成 sleep
                // 之后 SIGTERM 照样被忽略——测的还是「忽略 SIGTERM 就升级强杀」这条路径。
                &args(&["-c", r#"trap "" TERM; echo ready; exec sleep 30"#]),
                None,
                None,
            )
            .await
            .expect("/bin/sh 到处都有");
        let mut stdout = process.take_stdout_lines().expect("行流只取一次");

        // 等 ready：shell 装好 trap 之前发信号，SIGTERM 还是默认处理，测不到升级这条路径。
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(10), stdout.recv())
                .await
                .expect("拉得起来的话早该打出 ready 了")
                .expect("通道不该提前关闭"),
            "ready"
        );

        let started = Instant::now();
        tokio::time::timeout(Duration::from_secs(4), process.kill())
            .await
            .expect("4 秒内该结束")
            .expect("结束不该报错");
        let elapsed = started.elapsed();

        // 下界证明确实等满了宽限期（SIGTERM 没能结束它），上界证明没等到 sleep 自然退出。
        assert!(
            elapsed >= Duration::from_millis(450),
            "实际等了 {elapsed:?}"
        );
        assert!(elapsed < Duration::from_secs(4), "实际等了 {elapsed:?}");
        // -9 = SIGKILL，即升级强杀这条路径真的走到了。
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(100), process.exit_code())
                .await
                .expect("退出码已经在手上了"),
            -9
        );
    }

    #[tokio::test]
    async fn 可执行文件不存在时返回错误() {
        let runner = IoProcessRunner::host();
        // `Arc<dyn RunningProcess>` 没有 Debug，expect_err 用不了，手写一次匹配。
        let error = match runner
            .start("/definitely/not/an/executable/quotanest", &[], None, None)
            .await
        {
            Ok(_) => panic!("拉不起来应当报错"),
            Err(error) => error,
        };
        assert_eq!(error.summary, "ProcessStartFailed");
    }

    #[tokio::test]
    async fn environment_与父环境合并_working_directory_生效() {
        let runner = IoProcessRunner::host();
        let environment = [("QN_TEST_VAR".to_string(), "batch3".to_string())]
            .into_iter()
            .collect();
        let process = runner
            .start(
                "/bin/sh",
                &args(&[
                    "-c",
                    r#"echo "$QN_TEST_VAR"; pwd; [ -n "$PATH" ] && echo has-path"#,
                ]),
                Some("/"),
                Some(&environment),
            )
            .await
            .expect("/bin/sh 到处都有");
        let stdout = process.take_stdout_lines().expect("行流只取一次");

        // PATH 来自父环境：只给了一项也不该把父环境冲掉。
        assert_eq!(drain(stdout).await, ["batch3", "/", "has-path"]);
        assert_eq!(process.exit_code().await, 0);
    }

    #[tokio::test]
    async fn 短_path_启动_codex_脚本时能找到常见安装目录里的_node() {
        use std::collections::BTreeMap;
        use std::os::unix::fs::PermissionsExt;

        use quotanest_collector::platform::{HostPlatform, PathFlavor};
        use quotanest_collector::recipes::locate_executable;
        use quotanest_core::ports::Platform;

        let directory = tempfile::tempdir().expect("临时目录可建");
        let bin = directory.path().join(".local/bin");
        std::fs::create_dir_all(&bin).expect("安装目录可建");
        // 假 Node 只在补充的安装目录中；不依赖测试机器是否装了 Node。
        for (name, script) in [
            ("node", "#!/bin/sh\nprintf 'runtime-ready\\n'\n"),
            ("codex", "#!/usr/bin/env node\n"),
        ] {
            let file = bin.join(name);
            std::fs::write(&file, script).expect("脚本可写");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))
                .expect("脚本可执行");
        }
        let environment = BTreeMap::from([
            (
                "HOME".to_string(),
                directory.path().to_string_lossy().into_owned(),
            ),
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
        ]);
        let platform = HostPlatform::new(PathFlavor::Linux, environment).expect("HOME 已给");
        let executable = locate_executable(&platform, &["codex"], &[])
            .await
            .expect("定位器能找到 Codex");
        let process = platform
            .processes()
            .start(&executable, &[], None, Some(platform.environment()))
            .await
            .expect("Codex 脚本可拉起");
        let stdout = process.take_stdout_lines().expect("行流只取一次");
        let lines = tokio::time::timeout(Duration::from_secs(10), drain(stdout))
            .await
            .expect("脚本及时退出");
        assert_eq!(process.exit_code().await, 0);
        assert_eq!(lines, ["runtime-ready"]);
    }

    #[tokio::test]
    async fn stdout_里的非法_utf8_字节不让行流出错() {
        // \377 是 0xFF，任何 UTF-8 序列里都不合法。
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sh", &args(&["-c", r"printf '\377ok\n'"]), None, None)
            .await
            .expect("/bin/sh 到处都有");
        let stdout = process.take_stdout_lines().expect("行流只取一次");

        let lines = drain(stdout).await;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].ends_with("ok"), "实际是 {:?}", lines[0]);
        assert_eq!(process.exit_code().await, 0);
    }

    #[tokio::test]
    async fn 强杀策略_windows_那一套_不等宽限期直接结束() {
        // Windows 上 `TerminationPolicy::ForceOnly` 是唯一的结束方式。这条在 POSIX 上
        // 跑，验的是策略本身走对了分支：立刻强杀，不先发 SIGTERM、不等两秒。
        let runner = IoProcessRunner::new(LaunchStyle::Posix, TerminationPolicy::ForceOnly);
        let process = runner
            .start("/bin/sleep", &args(&["30"]), None, None)
            .await
            .expect("/bin/sleep 到处都有");

        let started = Instant::now();
        process.kill().await.expect("结束不该报错");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(400),
            "强杀不该等宽限期，实际等了 {elapsed:?}"
        );
        assert_eq!(process.exit_code().await, -9);
    }

    #[tokio::test]
    async fn start_之后立刻_kill_请求不会丢() {
        // 「kill 请求落在子进程还没真正起来的窗口里」会不会丢：
        // 请求进的是**无界**通道，`kill()` 里在任何 await 之前就塞进去了，所以只会排队
        // 不会丢；看护任务什么时候被调度到都一样，`select!` 迟早收到它。
        //
        // 而且 `kill()` 的最后一句是等退出码，退出码只在看护任务 `child.wait()` 回来
        // （进程真被回收）之后才发布——所以 kill() 返回时进程一定已经没了，
        // 看护任务被饿着只会让 kill() 一直等，不会让它提前返回。
        //
        // 连做 20 轮，每轮 start 完一个 await 都不插就 kill，尽量撞那个窗口。
        for round in 0..20 {
            let runner = IoProcessRunner::host().with_grace(Duration::from_millis(200));
            let process = runner
                .start("/bin/sleep", &args(&["30"]), None, None)
                .await
                .expect("/bin/sleep 到处都有");

            tokio::time::timeout(Duration::from_secs(5), process.kill())
                .await
                .unwrap_or_else(|_| panic!("第 {round} 轮：kill 卡住了，请求多半丢了"))
                .expect("结束不该报错");

            // 真的被回收了，而且是信号结束的（-15 礼貌请求 / -9 升级强杀都算数）。
            let code = process.exit_code().await;
            assert!(
                code == -15 || code == -9,
                "第 {round} 轮：期望被信号结束，实际退出码 {code}"
            );
        }
    }

    #[tokio::test]
    async fn kill_返回之后进程一定已经被回收() {
        // 上一条的另一半：kill() 返回的那一刻拿 pid 去探，必须已经探不到了。
        // 这一条挡的是「看护任务还没跑到，kill() 就先返回了」那种情况。
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sleep", &args(&["30"]), None, None)
            .await
            .expect("/bin/sleep 到处有");

        process.kill().await.expect("结束不该报错");

        // 退出码已经在手上，不需要再等——`wait_exit` 只在进程被 wait 掉之后才放行。
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(50), process.exit_code())
                .await
                .expect("kill() 返回时退出码必须已经拿到了"),
            -15
        );
    }

    #[tokio::test]
    async fn 行流取走一次之后再取是_none() {
        let runner = IoProcessRunner::host();
        let process = runner
            .start("/bin/sh", &args(&["-c", "exit 0"]), None, None)
            .await
            .expect("/bin/sh 到处都有");

        assert!(process.take_stdout_lines().is_some());
        assert!(process.take_stdout_lines().is_none());
        assert!(process.take_stderr_lines().is_some());
        assert!(process.take_stderr_lines().is_none());
    }
}
