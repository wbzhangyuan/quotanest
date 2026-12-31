//! 入口：解析命令行，分发给 `serve` 或 `probe`，按约定的退出码退出。
//!
//! 守护进程要同时跑调度器、出口和一堆定时器，所以是多线程运行时。

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let code = quotanest_cli::run(&arguments).await;
    // `exit` 不会替我们刷缓冲，横幅可能只落一半。
    quotanest_cli::flush_stdout();
    std::process::exit(code);
}
