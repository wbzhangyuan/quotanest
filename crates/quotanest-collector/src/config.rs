//! 主客户端的持久化设置：配对令牌、稳定的主客户端 id，以及账号标识用的密钥，
//! 存在 `~/.quotanest/config.json`。
//!
//! 四点要知道的：
//!
//! 1. **载入是同步的**。它在启动路径上只跑一次，没有并发要求，
//!    同步还省掉「必须在运行时里调用」这条前提。
//! 2. **回写时把读到的未知键原样留着**，不认识的配置项不会被抹掉。
//! 3. **随机串取操作系统的 CSPRNG**（`getrandom`），不是伪随机。
//! 4. **目录不走平台层**：`~/.quotanest` 由 `HOME`（缺了才看 `USERPROFILE`）拼出来。
//!    平台层的 `app_data` 在 Windows 上是 `%APPDATA%\quotanest`，与这里的
//!    `%USERPROFILE%\.quotanest` **不是一回事**——已有安装的 `config.json` 在后者，
//!    所以这条链不能改成走平台层。两个目录要不要合并见 docs/06 的待裁定。

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::platform::restrict_to_owner;

/// 主客户端的持久化设置。三个值都跨重启稳定，缺哪个补哪个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectorConfig {
    /// 配对令牌：客户端连接时必须出示，防止陌生设备读到本机数据。
    pub token: String,

    /// 主客户端稳定 id，跨重启不变，用于客户端识别「是不是同一台主客户端」。
    pub server_id: String,

    /// 账号标识 HMAC 用的密钥（core 的 `normalize_quota` 拿它算 `account_key`）。
    ///
    /// 必须跨重启稳定，并且与 [`CollectorConfig::token`] 分开存：配对令牌会因为重新配对
    /// 而更换，账号标识不该跟着变——否则客户端会以为换了一个账号。
    pub secret: String,
}

impl CollectorConfig {
    /// 配置文件名，固定在 [`CollectorConfig::directory`] 下。
    pub const FILE_NAME: &'static str = "config.json";

    /// 配置目录：`~/.quotanest`（Windows 上取 `%USERPROFILE%`）。
    pub fn directory() -> PathBuf {
        // 回退链：HOME → USERPROFILE → 当前目录。
        // 空串算「有值」，于是拼出相对路径 `.quotanest`，而不是跳到下一档。
        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        home.join(".quotanest")
    }

    /// 配置文件的完整路径。
    pub fn file() -> PathBuf {
        Self::directory().join(Self::FILE_NAME)
    }

    /// 从默认目录读取配置，缺的字段补齐后回写。
    pub fn load() -> io::Result<Self> {
        Self::load_in(&Self::directory())
    }

    /// 读取 `directory` 下的配置；这个参数只给测试用来指向临时目录。
    ///
    /// `token`、`server_id`、`secret` 哪个缺就补哪个，补过之后把**整份** JSON 回写。
    /// 读到的其它键原样保留（包括本版本不认识的键）：将来加字段时，老一点的守护
    /// 进程跑一遍也不会把它们静默抹掉。
    pub fn load_in(directory: &Path) -> io::Result<Self> {
        let file = directory.join(Self::FILE_NAME);
        let mut json = read_object(&file);

        let mut changed = false;
        let config = Self {
            token: ensure(&mut json, "token", 24, &mut changed),
            server_id: ensure(&mut json, "serverId", 12, &mut changed),
            secret: ensure(&mut json, "secret", 32, &mut changed),
        };
        if changed {
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent)?;
            }
            let text = serde_json::to_string(&Value::Object(json))
                .expect("配置里只有 JSON 值，序列化不会失败");
            fs::write(&file, text)?;
        }
        // 文件里有配对令牌与账号标识密钥，同机其他用户不该读得到；每次加载都收紧，
        // 早先以默认权限写出的老配置也因此修好。收不紧（文件属别的用户之类）不拦启动。
        let _ = restrict_to_owner(&file);
        Ok(config)
    }
}

/// 缺失、类型不对、空串，都算「没有」，重新生成一个。
fn ensure(json: &mut Map<String, Value>, key: &str, length: usize, changed: &mut bool) -> String {
    if let Some(Value::String(value)) = json.get(key)
        && !value.is_empty()
    {
        return value.clone();
    }
    let generated = random(length);
    json.insert(key.to_string(), Value::String(generated.clone()));
    *changed = true;
    generated
}

/// 读出配置文件里的 JSON 对象。文件不存在、读不了、内容不是一个 JSON 对象，
/// 一律当成空的：守护进程不能因为一个坏掉的配置文件起不来（代价是这份坏文件
/// 会被随后回写的那份覆盖掉）。
fn read_object(file: &Path) -> Map<String, Value> {
    let Ok(text) = fs::read_to_string(file) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

// 字母表去掉了容易和数字/字母混淆的字符（0/O、1/l/I 等），方便人工核对令牌。
const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// 取 `length` 个随机字符。随机源是操作系统的 CSPRNG——这串是配对令牌，不能用伪随机。
fn random(length: usize) -> String {
    // 256 不是 56 的整数倍，字节直接取模会让前 32 个字符稍微多出一点概率。
    // 落在 224 及以上的字节整个丢掉重取（拒绝采样），56 个字符才等概率。
    let limit = 256 - 256 % ALPHABET.len();
    let mut result = String::with_capacity(length);
    let mut buffer = [0u8; 64];
    while result.len() < length {
        getrandom::fill(&mut buffer).expect("操作系统的随机源不可用");
        for byte in buffer {
            if usize::from(byte) < limit {
                result.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
                if result.len() == length {
                    break;
                }
            }
        }
    }
    result
}
