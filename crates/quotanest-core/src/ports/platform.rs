//! 平台端口：领域及其适配器需要因 macOS、Windows、Linux 而异的所有地方。
//! 除了这个端口的三个实现之外，代码里不应该再出现「判断当前是不是 Windows」这种分支。
//!
//! UDP、WebSocket、开机自启不放在这里：它们属于 server 包的出口和守护进程，
//! 不属于 adapter 或存储层。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::mpsc;

use super::PortResult;

/// 平台差异的总入口：路径、环境变量、文件系统、进程，一站式聚合。
///
/// 四个访问器都返回借用：长期存活的能力对象（`QuotaCapability` 之类）持有的是
/// `Arc<dyn Platform>`，用到哪一项时再取，不必各自复制一份句柄。
pub trait Platform: Send + Sync {
    fn paths(&self) -> &dyn PlatformPaths;
    /// 进程的环境变量。core 自己不读环境，只经这个端口看。
    fn environment(&self) -> &BTreeMap<String, String>;
    fn fs(&self) -> &dyn PlatformFileSystem;
    fn processes(&self) -> &dyn ProcessRunner;
}

/// 与具体平台相关的路径约定。
pub trait PlatformPaths: Send + Sync {
    /// 当前用户主目录。
    fn home(&self) -> &str;

    /// macOS、Linux 上是 `~/.quotanest`，Windows 上是 `%APPDATA%\quotanest`。
    fn app_data(&self) -> &str;

    /// Agent 客户端通常安装的目录。没有「应用包」惯例的平台上为空列表。
    fn application_directories(&self) -> &[String];

    /// `PATH` 环境变量，已经按平台分隔符拆成一个个目录。
    fn executable_search_path(&self) -> &[String];

    /// 找可执行文件时依次尝试的扩展名，空串表示原名。POSIX 上是 `[""]`；
    /// Windows 上是 `[".exe", ".cmd", ".bat", ""]`，因为 npm 全局安装的 CLI 是
    /// `.cmd` 包装脚本。定位器据此拼文件名，adapter 里不出现 `.cmd`。
    fn executable_extensions(&self) -> &[String];

    /// 按平台分隔符拼接路径片段。
    fn join(&self, segments: &[&str]) -> String;
}

/// 一次 [`PlatformFileSystem::stat`] 得到的文件元信息快照。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileInfo {
    /// 字节数。
    pub size: u64,
    /// 最后修改时间，UTC，**截到毫秒**。
    ///
    /// 精度是端口约定的一部分，不是实现细节：调用方用它相等比较来判断「文件变没变」，
    /// 而这个值要经存档往返——存档的时间列一律是微秒 epoch 整数。文件系统给的是纳秒，
    /// 存档里已有的值是毫秒——两者不收敛就会重启后每轮全量重读。
    /// 收敛到毫秒由实现方负责，理由见 server 的 `platform::file_system::truncate_to_millis`。
    pub modified: DateTime<Utc>,
    /// 是否是目录。
    pub is_directory: bool,
    /// 文件身份：同一路径被换成另一个文件时它会变。unix 取 inode；非 unix 取创建时间的
    /// 微秒 epoch；平台给不出时为 `None`。调用方只拿它比相等，不解读数值。
    pub identity: Option<u64>,
}

impl FileInfo {
    /// 四个字段都是必填；给不出身份就传 `None`。
    pub const fn new(
        size: u64,
        modified: DateTime<Utc>,
        is_directory: bool,
        identity: Option<u64>,
    ) -> Self {
        Self {
            size,
            modified,
            is_directory,
            identity,
        }
    }
}

/// 核心用到的文件系统操作，全部走这个端口，方便测试用假实现替换。
///
/// `start` 与 `recursive` 没有默认值，调用方显式传 `0` / `false`。
#[async_trait]
pub trait PlatformFileSystem: Send + Sync {
    /// `path` 处是否存在文件或目录。
    async fn exists(&self, path: &str) -> bool;

    /// `path` 处不存在任何东西时返回 `None`。
    async fn stat(&self, path: &str) -> Option<FileInfo>;

    /// 整份读成字符串。
    async fn read_as_string(&self, path: &str) -> PortResult<String>;

    /// 用于增量读日志：从 `start` 字节偏移读到文件末尾。
    async fn read_bytes(&self, path: &str, start: u64) -> PortResult<Vec<u8>>;

    /// `directory` 下所有文件（不含目录本身）的绝对路径。
    ///
    /// `directory` 不存在时返回 `Err`，与 [`PlatformFileSystem::read_as_string`]
    /// 读不到时的行为保持一致。
    async fn list(&self, directory: &str, recursive: bool) -> PortResult<Vec<String>>;

    /// `directory` 下直接子目录（不递归、不跟随符号链接）的绝对路径。
    ///
    /// `directory` 不存在时返回 `Err`，与 [`PlatformFileSystem::list`] 保持一致。
    async fn list_directories(&self, directory: &str) -> PortResult<Vec<String>>;

    /// 写入字符串内容，按需创建父目录。
    async fn write_as_string(&self, path: &str, contents: &str) -> PortResult<()>;

    /// 订阅 `directory` 下发生变化的路径。
    ///
    /// 返回的是接收端，**把它 drop 掉就是退订**。
    /// 订阅本身建立不起来（目录不存在、平台不支持）时返回
    /// `Err`，调用方当作「盯不上」处理即可，不致命——兜底定时器照样会读。
    ///
    /// 通道容量由实现定，**满了就丢**：调用方只把每条消息当作「有变化」的信号，
    /// 而且**去抖（debounce）是调用方的责任**。这样不丢信息——通道满意味着已经有
    /// 一条没被消费的「有变化」排在那里，再丢几条重复的不改变结果。
    /// 实现因此该用 `try_send` 而不是 `send().await`：盯目录的那一侧绝不能被调用方的
    /// 处理速度反压住。订阅建立之后出错（监听断了）就把发送端丢掉，接收端自然收完即止，
    /// 这不致命——兜底定时器照样会读。
    fn watch(&self, directory: &str) -> PortResult<mpsc::Receiver<String>>;
}

/// 拉起外部进程（例如某个 Agent 引擎的 CLI）的端口。
#[async_trait]
pub trait ProcessRunner: Send + Sync {
    /// 以给定可执行文件、参数、工作目录、环境变量启动一个进程。
    async fn start(
        &self,
        executable: &str,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>>;
}

/// 一个已启动进程的句柄：标准输出/错误按行流出，可写入标准输入。
///
/// 全部方法取 `&self`，句柄本身用 `Arc` 共享：「一边读 stdout、一边等 exitCode、
/// 中途还要 write_line」是同一个对象上的并发用法，只有内部可变性能表达。
#[async_trait]
pub trait RunningProcess: Send + Sync {
    /// 取走标准输出的行流；**只能取一次**，再取返回 `None`。
    ///
    /// 「谁在读」由所有权表达：取走了就是你的，别处再取不到。
    fn take_stdout_lines(&self) -> Option<mpsc::Receiver<String>>;

    /// 取走标准错误的行流；同样只能取一次。
    fn take_stderr_lines(&self) -> Option<mpsc::Receiver<String>>;

    /// 往标准输入写一行（自带换行）。
    fn write_line(&self, line: &str) -> PortResult<()>;

    /// 关闭标准输入。
    async fn close_stdin(&self) -> PortResult<()>;

    /// 进程退出码；进程还在跑时这个 future 不会完成。
    async fn exit_code(&self) -> i32;

    /// 是先礼貌地请求退出，还是直接强杀，由具体实现决定。
    async fn kill(&self) -> PortResult<()>;
}
