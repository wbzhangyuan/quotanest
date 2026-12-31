//! 本地可信插件宿主：版本化资源包 + 有界 JSON Lines 工作进程。
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::Mutex,
};
use zyglance_plugin_sdk::{
    Event, MAX_MESSAGE_BYTES, MAX_PACKAGE_BYTES, Manifest, Request, Response, package::Package,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub manifest: Manifest,
    pub digest: String,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub manifest: Manifest,
    pub digest: String,
    pub enabled: bool,
    pub running: bool,
    pub error: Option<String>,
}
#[derive(Serialize)]
pub struct Assets {
    pub javascript: String,
    pub css: String,
}
pub type EventSink = Arc<dyn Fn(&str, &Event) + Send + Sync>;

struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Process {
    async fn request(&mut self, request: Request) -> Result<Response, String> {
        let id = request.id;
        let mut bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        if bytes.len() >= MAX_MESSAGE_BYTES {
            return Err("插件请求过大".into());
        }
        bytes.push(b'\n');
        tokio::time::timeout(Duration::from_secs(5), async {
            self.input
                .write_all(&bytes)
                .await
                .map_err(|e| e.to_string())?;
            self.input.flush().await.map_err(|e| e.to_string())?;
            let mut line = Vec::new();
            let count = (&mut self.output)
                .take((MAX_MESSAGE_BYTES + 1) as u64)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|e| e.to_string())?;
            if count == 0 || count > MAX_MESSAGE_BYTES {
                return Err("插件已退出或响应过大".into());
            }
            let response: Response =
                serde_json::from_slice(&line).map_err(|_| "插件响应格式无效".to_string())?;
            if response.id != id
                || response.events.len() > 32
                || response
                    .events
                    .iter()
                    .any(|e| !zyglance_plugin_sdk::valid_id(&e.name))
            {
                return Err("插件响应 ID 或事件无效".into());
            }
            Ok(response)
        })
        .await
        .map_err(|_| "插件响应超时".to_string())?
    }
}

pub struct Host {
    root: PathBuf,
    legacy_config: PathBuf,
    platform: String,
    installed: BTreeMap<String, Installed>,
    processes: BTreeMap<String, Process>,
    errors: BTreeMap<String, String>,
    sequence: u64,
    sink: EventSink,
    registry_error: Option<String>,
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("存储路径无效")?).map_err(|e| e.to_string())?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec(value).map_err(|e| e.to_string())?,
    )
    .and_then(|_| std::fs::rename(&temporary, path))
    .map_err(|e| e.to_string())
}
impl Host {
    /// 首次引入随附能力，或在原启用状态下升级已安装的包。
    pub async fn seed_bundle(
        &mut self,
        id: &str,
        path: &Path,
        first_run: bool,
        pomodoro_enabled: bool,
    ) -> Result<(), String> {
        if let Some(error) = &self.registry_error {
            return Err(error.clone());
        }
        let marker = self.root.join("bundled.json");
        let mut seeded: std::collections::BTreeSet<String> = match std::fs::read(&marker) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| "随附插件记录损坏，原文件已保留")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(e.to_string()),
        };
        if let Some(previous) = self.installed.get(id) {
            // 已有登记时先记引入标记，避免安装事务完成后还要写第二个文件。
            if seeded.insert(id.into()) {
                write_json(&marker, &seeded)?;
            }
            // 旧登记没有来源字段。开发快照的摘要来自文件树，.qn 的摘要来自压缩包字节。
            let snapshot = Package::from_cache(&self.directory(id)?, &self.platform)
                .map_err(|error| format!("无法核验已安装插件的来源：{error}"))?;
            if snapshot.digest != previous.digest {
                let package = self.read_bundle(id, path)?;
                if zyglance_plugin_sdk::is_newer_version(
                    &previous.manifest.version,
                    &package.manifest.version,
                ) {
                    self.install_package(package, false).await?;
                }
            }
            return Ok(());
        }
        if seeded.contains(id) {
            return Ok(());
        }
        // 默认仅启用 AI 额度与用量监控插件（usage），其余内置插件默认关闭，可在设置中按需启用。
        let _ = pomodoro_enabled;
        if id != "pomodoro" || first_run {
            self.install_package(self.read_bundle(id, path)?, id == "usage")
                .await?;
        }
        seeded.insert(id.into());
        write_json(&marker, &seeded)
    }
    fn read_bundle(&self, id: &str, path: &Path) -> Result<Package, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("无法读取随附插件 {id}：{e}"))?;
        let mut bytes = Vec::new();
        file.take(MAX_PACKAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("无法读取随附插件 {id}：{e}"))?;
        let package = Package::read(&bytes, &self.platform)?;
        if package.manifest.id != id {
            return Err("随附插件 ID 不匹配".into());
        }
        Ok(package)
    }
    pub fn authorize(&self, id: &str, permission: &str) -> Result<(), String> {
        let record = self.installed.get(id).ok_or("插件尚未安装")?;
        if !record.enabled || self.errors.contains_key(id) {
            return Err("请先启用或重试插件".into());
        }
        if !record.manifest.permissions.iter().any(|p| p == permission) {
            return Err(format!("插件未声明 {permission} 权限"));
        }
        Ok(())
    }

    pub fn native_metrics(&self) -> std::collections::BTreeSet<String> {
        self.installed
            .values()
            .filter(|p| p.enabled && !self.errors.contains_key(&p.manifest.id))
            .flat_map(|p| &p.manifest.contributions)
            .filter(|c| c.slot == "menubar")
            .filter_map(|c| c.metric.clone())
            .collect()
    }

    pub fn native_permissions(&self) -> std::collections::BTreeSet<String> {
        self.installed
            .values()
            .filter(|p| p.enabled && !self.errors.contains_key(&p.manifest.id))
            .flat_map(|p| p.manifest.permissions.iter().cloned())
            .collect()
    }
    /// 当前启用且未出错的各插件及其权限表，供宿主快速同步检查（不争用异步登记锁）。
    pub fn enabled_permissions(&self) -> BTreeMap<String, std::collections::BTreeSet<String>> {
        self.installed
            .values()
            .filter(|p| p.enabled && !self.errors.contains_key(&p.manifest.id))
            .map(|p| {
                (
                    p.manifest.id.clone(),
                    p.manifest.permissions.iter().cloned().collect(),
                )
            })
            .collect()
    }
    pub fn open(config: PathBuf, platform: String, sink: EventSink) -> Result<Self, String> {
        let root = config.join("plugins");
        std::fs::create_dir_all(root.join("packages")).map_err(|e| e.to_string())?;
        let parsed = match std::fs::read(root.join("registry.json")) {
            Ok(bytes) => serde_json::from_slice::<BTreeMap<String, Installed>>(&bytes)
                .map_err(|_| "插件登记文件损坏，原文件已保留".to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.to_string()),
        };
        let mut registry_error = parsed.as_ref().err().cloned();
        let mut installed = parsed.unwrap_or_default();
        for (id, record) in &installed {
            if id != &record.manifest.id
                || record.digest.len() != 64
                || !record.digest.bytes().all(|b| b.is_ascii_hexdigit())
            {
                registry_error = Some("插件登记路径无效，原文件已保留".into());
                break;
            }
            if let Err(error) = record.manifest.validate(&platform) {
                registry_error = Some(error);
                break;
            }
        }
        if registry_error.is_some() {
            installed.clear();
        }
        Ok(Self {
            root,
            legacy_config: config,
            platform,
            installed,
            processes: BTreeMap::new(),
            errors: BTreeMap::new(),
            sequence: 0,
            sink,
            registry_error,
        })
    }
    pub fn list(&self) -> Vec<PluginInfo> {
        self.installed
            .iter()
            .map(|(id, p)| PluginInfo {
                manifest: p.manifest.clone(),
                digest: p.digest.clone(),
                enabled: p.enabled,
                running: self.processes.contains_key(id)
                    || p.enabled && p.manifest.backend.is_none(),
                error: self.errors.get(id).cloned(),
            })
            .collect()
    }
    fn persist(&self, next: &BTreeMap<String, Installed>) -> Result<(), String> {
        if let Some(error) = &self.registry_error {
            return Err(error.clone());
        }
        write_json(&self.root.join("registry.json"), next)
    }
    fn directory(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self
            .root
            .join("packages")
            .join(&self.installed.get(id).ok_or("插件尚未安装")?.digest))
    }
    fn checked_file(&self, id: &str, name: &str) -> Result<Vec<u8>, String> {
        let record = self.installed.get(id).ok_or("插件尚未安装")?;
        let expected = record
            .manifest
            .files
            .get(name)
            .ok_or("文件不在插件清单中")?;
        let root = self.directory(id)?;
        let path = root.join(name);
        // 安装目录也重新校验：不信任安装后被替换的资源或软链接。
        let mut current = root.clone();
        if std::fs::symlink_metadata(&current)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("插件目录不能是链接".into());
        }
        for part in name.split('/') {
            current.push(part);
            if std::fs::symlink_metadata(&current)
                .map_err(|e| e.to_string())?
                .file_type()
                .is_symlink()
            {
                return Err("插件文件不能是链接".into());
            }
        }
        if !path.is_file()
            || std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_PACKAGE_BYTES as u64
        {
            return Err("插件文件大小无效".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if zyglance_plugin_sdk::package::sha256(&bytes) != expected.to_lowercase() {
            return Err("已安装插件文件校验失败，请重新安装".into());
        }
        Ok(bytes)
    }
    pub fn assets(&self, id: &str) -> Result<Assets, String> {
        let plugin = self.installed.get(id).ok_or("插件尚未安装")?;
        if !plugin.enabled || self.errors.contains_key(id) {
            return Err("插件已停用或启动失败".into());
        }
        let javascript = String::from_utf8(self.checked_file(id, &plugin.manifest.ui)?)
            .map_err(|_| "界面资源无效")?;
        let css = plugin
            .manifest
            .css
            .as_ref()
            .map(|p| {
                self.checked_file(id, p)
                    .and_then(|b| String::from_utf8(b).map_err(|_| "样式资源无效".into()))
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Assets { javascript, css })
    }
    fn dependencies_ready(&self, manifest: &Manifest) -> Result<(), String> {
        for (id, range) in &manifest.dependencies {
            let dependency = self
                .installed
                .get(id)
                .ok_or_else(|| format!("请先安装依赖插件 {id}"))?;
            if !dependency.enabled
                || self.errors.contains_key(id)
                || !zyglance_plugin_sdk::satisfies(&dependency.manifest.version, range)
            {
                return Err(format!("依赖插件 {id} 未启用或版本不兼容"));
            }
        }
        Ok(())
    }
    async fn request(&mut self, id: &str, method: &str, params: Value) -> Result<Value, String> {
        self.sequence += 1;
        let response = self
            .processes
            .get_mut(id)
            .ok_or("插件后台未启动")?
            .request(Request {
                id: self.sequence,
                method: method.to_string(),
                params,
            })
            .await;
        let response = match response {
            Ok(response) => response,
            Err(mut error) => {
                if let Err(stop_error) = self.terminate(id).await {
                    error = format!("{error}；{stop_error}");
                }
                self.errors.insert(id.to_string(), error.clone());
                (self.sink)(
                    id,
                    &Event {
                        name: "error".into(),
                        payload: json!(error),
                    },
                );
                return Err(error);
            }
        };
        for event in &response.events {
            (self.sink)(id, event);
        }
        if let Some(error) = response.error {
            return Err(error);
        }
        Ok(response.result.unwrap_or(Value::Null))
    }
    async fn start(&mut self, id: &str) -> Result<(), String> {
        if self.processes.contains_key(id) {
            return Ok(());
        }
        let manifest = self
            .installed
            .get(id)
            .ok_or("插件尚未安装")?
            .manifest
            .clone();
        self.dependencies_ready(&manifest)?;
        self.checked_file(id, &manifest.ui)?;
        self.errors.remove(id);
        let Some(backend) = manifest.backend.as_ref() else {
            return Ok(());
        };
        self.checked_file(id, backend)?;
        let directory = self.directory(id)?;
        let executable = directory.join(backend);
        crate::platform::make_plugin_executable(&executable)?;
        let data = self.root.join("data").join(id);
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let mut child = crate::platform::plugin_command(&executable)
            .current_dir(&data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("插件后台无法启动：{e}"))?;
        let process = Process {
            input: child.stdin.take().ok_or("无法创建插件输入")?,
            output: BufReader::new(child.stdout.take().ok_or("无法创建插件输出")?),
            child,
        };
        self.processes.insert(id.to_string(), process);
        // 仅首个迁移插件的历史路径兼容旧安装；其余插件获得自己的数据目录。
        let storage = if id == "pomodoro" {
            self.legacy_config.join("pomodoro-history.json")
        } else {
            data.join("history.json")
        };
        // JSON Lines wire 合同仍为 1.0；前端新增 capability 不破坏已安装后台。
        let result = self.request(id, "host.initialize", json!({"apiVersion":"1.0.0","dataVersion":manifest.data_version,"dataDirectory":data,"storagePath":storage})).await;
        match result {
            Ok(value)
                if value["apiVersion"]
                    .as_str()
                    .is_some_and(|v| zyglance_plugin_sdk::satisfies(v, "^1.0.0")) =>
            {
                Ok(())
            }
            other => {
                let mut error = other.err().unwrap_or_else(|| "插件后台协议握手失败".into());
                if let Err(stop_error) = self.terminate(id).await {
                    error = format!("{error}；{stop_error}");
                }
                self.errors.insert(id.into(), error.clone());
                Err(error)
            }
        }
    }
    async fn terminate(&mut self, id: &str) -> Result<(), String> {
        if let Some(mut process) = self.processes.remove(id) {
            process
                .child
                .kill()
                .await
                .map_err(|error| format!("无法终止插件后台：{error}"))?;
        }
        Ok(())
    }
    async fn stop(&mut self, id: &str) -> Result<(), String> {
        if self.processes.contains_key(id) {
            self.request(id, "host.stop", Value::Null).await?;
            if let Some(process) = self.processes.get_mut(id) {
                match tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await {
                    Ok(result) => {
                        result.map_err(|error| format!("无法等待插件后台退出：{error}"))?;
                        self.processes.remove(id);
                    }
                    Err(_) => self.terminate(id).await?,
                }
            }
        }
        Ok(())
    }
    pub async fn install(&mut self, bytes: &[u8]) -> Result<(), String> {
        if let Some(error) = &self.registry_error {
            return Err(error.clone());
        }
        let package = Package::read(bytes, &self.platform)?;
        self.install_package(package, true).await
    }
    pub async fn load_directory(&mut self, path: &Path) -> Result<(), String> {
        if let Some(error) = &self.registry_error {
            return Err(error.clone());
        }
        self.install_package(Package::from_directory(path, &self.platform)?, false)
            .await
    }
    async fn install_package(&mut self, package: Package, activate: bool) -> Result<(), String> {
        let id = package.manifest.id.clone();
        let previous = self.installed.get(&id).cloned();
        if let Some(previous) = &previous
            && !zyglance_plugin_sdk::upgrade_allowed(&previous.manifest, &package.manifest)
        {
            return Err("禁止降级插件或改变数据版本，请先制定数据兼容方案".into());
        }
        self.dependencies_ready(&package.manifest)?;
        for record in self.installed.values().filter(|p| p.enabled) {
            if let Some(range) = record.manifest.dependencies.get(&id)
                && !zyglance_plugin_sdk::satisfies(&package.manifest.version, range)
            {
                return Err("升级会使已启用插件的依赖失效".into());
            }
        }
        let packages = self.root.join("packages");
        let directory = packages.join(&package.digest);
        if !directory.exists() {
            // 摘要目录只接收完整快照，构建缓存中断后可重试。
            let staging = tempfile::tempdir_in(&packages).map_err(|error| error.to_string())?;
            let staged = staging.path().join("package");
            package.write_to(&staged)?;
            std::fs::rename(staged, &directory).map_err(|error| error.to_string())?;
        }
        // 校验全部缓存文件，失败不会停止旧进程或更新登记。
        if !Package::from_cache(&directory, &self.platform)
            .is_ok_and(|cached| cached.files == package.files)
        {
            return Err("插件包缓存损坏，请换用完整安装包".into());
        }
        let was_enabled = previous.as_ref().is_some_and(|p| p.enabled);
        let previous_error = self.errors.get(&id).cloned();
        let enabled = activate || was_enabled;
        self.stop(&id).await?;
        let mut next = self.installed.clone();
        next.insert(
            id.clone(),
            Installed {
                manifest: package.manifest,
                digest: package.digest,
                enabled,
            },
        );
        let old = std::mem::replace(&mut self.installed, next);
        let activation = if enabled {
            self.start(&id).await
        } else {
            Ok(())
        };
        if let Err(error) = activation.and_then(|_| self.persist(&self.installed)) {
            let mut rollback_errors = Vec::new();
            if let Err(stop_error) = self.stop(&id).await {
                rollback_errors.push(format!("停止新版本失败：{stop_error}"));
                if let Err(kill_error) = self.terminate(&id).await {
                    rollback_errors.push(kill_error);
                }
            }
            self.installed = old;
            self.errors.remove(&id);
            if was_enabled && let Err(start_error) = self.start(&id).await {
                self.errors.insert(id.clone(), start_error.clone());
                rollback_errors.push(format!("恢复旧版本失败：{start_error}"));
            } else if let Some(previous_error) = previous_error {
                self.errors.insert(id, previous_error);
            }
            if !rollback_errors.is_empty() {
                return Err(format!(
                    "安装失败：{error}；回滚发生错误：{}",
                    rollback_errors.join("；")
                ));
            }
            return Err(format!(
                "安装失败，已恢复安装前状态（已有插件保留原版本）：{error}"
            ));
        }
        Ok(())
    }
    pub async fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        if !self.installed.contains_key(id) {
            return Err("插件尚未安装".into());
        }
        if !enabled {
            self.check_dependents(id)?;
            self.stop(id).await?;
        } else {
            self.start(id).await?;
        }
        let mut next = self.installed.clone();
        next.get_mut(id).unwrap().enabled = enabled;
        if let Err(error) = self.persist(&next) {
            if enabled {
                let _ = self.stop(id).await;
            } else if self.installed[id].enabled {
                let _ = self.start(id).await;
            }
            return Err(error);
        }
        self.installed = next;
        self.errors.remove(id);
        Ok(())
    }
    fn check_dependents(&self, id: &str) -> Result<(), String> {
        if self
            .installed
            .values()
            .any(|p| p.enabled && p.manifest.dependencies.contains_key(id))
        {
            return Err("请先停用依赖此插件的功能".into());
        }
        Ok(())
    }
    pub async fn uninstall(&mut self, id: &str) -> Result<(), String> {
        self.check_dependents(id)?;
        self.stop(id).await?;
        let mut next = self.installed.clone();
        next.remove(id).ok_or("插件尚未安装")?;
        if let Err(error) = self.persist(&next) {
            if self.installed[id].enabled {
                let _ = self.start(id).await;
            }
            return Err(error);
        }
        self.installed = next;
        self.errors.remove(id);
        // 数据与版本缓存保留；缓存可用于升级失败恢复，首版不自动清理。
        Ok(())
    }
    pub async fn call(&mut self, id: &str, method: &str, params: Value) -> Result<Value, String> {
        if serde_json::to_vec(&params)
            .map_err(|e| e.to_string())?
            .len()
            > zyglance_plugin_sdk::MAX_MESSAGE_BYTES
        {
            return Err("插件消息超过大小限制".into());
        }
        let installed = self.installed.get(id).ok_or("插件尚未安装")?;
        if !installed.enabled || self.errors.contains_key(id) {
            return Err("请先启用或重试插件".into());
        }
        if method.starts_with("host.") {
            return Err("插件界面不能调用宿主生命周期命令".into());
        }
        if matches!(method, "settings.get" | "settings.set") {
            if !installed
                .manifest
                .permissions
                .iter()
                .any(|p| p == "storage")
            {
                return Err("插件未声明存储权限".into());
            }
            let path = self.root.join("data").join(id).join("settings.json");
            if method == "settings.set" {
                write_json(&path, &params)?;
                return Ok(params);
            }
            if std::fs::metadata(&path)
                .is_ok_and(|m| m.len() > zyglance_plugin_sdk::MAX_MESSAGE_BYTES as u64)
            {
                return Err("插件设置超过大小限制".into());
            }
            return match std::fs::read(path) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
                Err(e) => Err(e.to_string()),
            };
        }
        self.request(id, method, params).await
    }
    pub async fn boot(&mut self) {
        // 依赖有向图按就绪条件推进，无法就绪的项独立失败。
        let mut pending: Vec<String> = self
            .installed
            .iter()
            .filter(|(_, p)| p.enabled)
            .map(|(id, _)| id.clone())
            .collect();
        for _ in 0..=pending.len() {
            let before = pending.len();
            let mut remaining = Vec::new();
            for id in pending {
                let waits = self.installed[&id].manifest.dependencies.keys().any(|d| {
                    remaining.contains(d)
                        || !self.processes.contains_key(d)
                            && self
                                .installed
                                .get(d)
                                .is_some_and(|p| p.manifest.backend.is_some())
                });
                if waits {
                    remaining.push(id);
                    continue;
                }
                if let Err(error) = self.start(&id).await {
                    self.errors.insert(id, error);
                }
            }
            pending = remaining;
            if pending.len() == before {
                break;
            }
        }
        for id in pending {
            self.errors.insert(id, "插件依赖未就绪或存在循环".into());
        }
    }
    pub async fn tick(&mut self) {
        let ids: Vec<String> = self.processes.keys().cloned().collect();
        for id in ids {
            let _ = self.request(&id, "host.tick", Value::Null).await;
        }
    }
    pub async fn shutdown(&mut self) -> Result<(), String> {
        let ids: Vec<String> = self.processes.keys().cloned().collect();
        let mut errors = Vec::new();
        for id in ids {
            if let Err(error) = self.stop(&id).await {
                errors.push(error);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
}

pub struct PluginState {
    pub host: Mutex<Host>,
    pub operations: OperationGates,
    pub metrics: std::sync::RwLock<std::collections::BTreeSet<String>>,
    pub grants: std::sync::RwLock<std::collections::BTreeSet<String>>,
    pub enabled_permissions:
        std::sync::RwLock<BTreeMap<String, std::collections::BTreeSet<String>>>,
}

/// 同步查询指定插件当前是否已启用且运行正常。
pub fn is_enabled(app: &AppHandle, id: &str) -> bool {
    app.try_state::<PluginState>().is_some_and(|state| {
        state
            .enabled_permissions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(id)
    })
}

/// 同步查询指定启用插件是否拥有某项声明权限。
pub fn has_permission(app: &AppHandle, id: &str, permission: &str) -> bool {
    app.try_state::<PluginState>().is_some_and(|state| {
        state
            .enabled_permissions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|permissions| permissions.contains(permission))
    })
}
/// 只串行同一插件的能力与启停；慢日历授权不能占住全部插件的登记锁。
#[derive(Default)]
pub struct OperationGates {
    pub admission: tokio::sync::RwLock<()>,
    closing: std::sync::atomic::AtomicBool,
    plugins: std::sync::Mutex<BTreeMap<String, std::sync::Weak<tokio::sync::RwLock<()>>>>,
}
impl OperationGates {
    pub async fn enter(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, String> {
        let guard = self.admission.read().await;
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("应用正在退出，插件操作已停止".into());
        }
        Ok(guard)
    }

    pub fn close(&self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn for_plugin(&self, id: &str) -> Arc<tokio::sync::RwLock<()>> {
        let mut gates = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(id).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        gates.insert(id.into(), Arc::downgrade(&gate));
        gate
    }
}
fn refresh_native(app: &AppHandle, host: &Host) {
    *app.state::<PluginState>()
        .metrics
        .write()
        .unwrap_or_else(|e| e.into_inner()) = host.native_metrics();
    *app.state::<PluginState>()
        .enabled_permissions
        .write()
        .unwrap_or_else(|e| e.into_inner()) = host.enabled_permissions();
    crate::presentations::update_menu(app);
    let next = host.native_permissions();
    let changed = {
        let state = app.state::<PluginState>();
        let mut grants = state.grants.write().unwrap_or_else(|e| e.into_inner());
        let changed = *grants != next;
        *grants = next;
        changed
    };
    if changed {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::notch_settings::apply_plugin_policy(&handle).await;
        });
    }
}

pub fn menu_preferences(
    app: &AppHandle,
    mut prefs: crate::types::DesktopPreferences,
) -> crate::types::DesktopPreferences {
    if let Some(state) = app.try_state::<PluginState>() {
        let metrics = state.metrics.read().unwrap_or_else(|e| e.into_inner());
        prefs.menu_bar_items.codex &= metrics.contains("codex");
        prefs.menu_bar_items.claude &= metrics.contains("claude");
        prefs.menu_bar_items.claude_fable &= metrics.contains("claudeFable");
        prefs.menu_bar_items.antigravity &= metrics.contains("antigravity");
        prefs.menu_bar_items.today_tokens &= metrics.contains("todayTokens");
        prefs.menu_bar_system_items.cpu &= metrics.contains("cpu");
        prefs.menu_bar_system_items.gpu &= metrics.contains("gpu");
        prefs.menu_bar_system_items.ram &= metrics.contains("ram");
        prefs.menu_bar_system_items.disk &= metrics.contains("disk");
        prefs.menu_bar_system_items.upload &= metrics.contains("upload");
        prefs.menu_bar_system_items.download &= metrics.contains("download");
    }
    prefs
}
fn publish(app: &AppHandle) {
    let _ = app.emit("plugins-changed", ());
}
pub fn initialize(app: &AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let sink: EventSink = Arc::new(move |id, event| {
        if event.name == "host-notify" {
            if has_permission(&handle, id, "notifications.send")
                && let Ok(request) = serde_json::from_value::<crate::types::NotificationRequest>(
                    event.payload.clone(),
                )
            {
                let app = handle.clone();
                let source = id.to_string();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::notifications::dispatch(&app, &source, request).await;
                });
            }
            return;
        }
        let _ = handle.emit(
            "plugin-event",
            json!({"pluginId":id,"name":event.name,"payload":event.payload}),
        );
        if event.name == "error" {
            publish(&handle);
        }
        // 旧 IPC 事件兼容，迁移后的动态 UI 使用 plugin-event。
        if id == "pomodoro" && event.name == "snapshot" {
            let _ = handle.emit("pomodoro", &event.payload);
        }
        if id == "pomodoro" && event.name == "error" {
            let _ = handle.emit("pomodoro-error", &event.payload);
        }
    });
    let config = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let first_run = !config.join("plugins/registry.json").exists();
    let resources = app.path().resource_dir().ok().map(|p| p.join("plugins"));
    let bundled = [
        "pomodoro",
        "calendar",
        "usage",
        "system",
        "notch",
        "skill-usage",
    ]
    .map(|id| {
        let path = resources
            .as_ref()
            .map(|p| p.join(format!("{id}.qn")))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("../../../target/plugin-packages/{id}.qn"))
            });
        (id.to_string(), path)
    });
    let enabled = crate::preferences::snapshot(app)
        .preferences
        .popover_items
        .is_some_and(|p| p.pomodoro);
    app.manage(PluginState {
        operations: OperationGates::default(),
        metrics: std::sync::RwLock::default(),
        grants: std::sync::RwLock::default(),
        enabled_permissions: std::sync::RwLock::default(),
        host: Mutex::new(Host::open(
            config,
            crate::platform::plugin_platform(),
            sink,
        )?),
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        {
            let state = app.state::<PluginState>();
            // 启动阶段独占准入，避免已授权的旧插件调用跨过包切换。
            let _admission = state.operations.admission.write().await;
            if state
                .operations
                .closing
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            let mut host = state.host.lock().await;
            for (id, path) in bundled {
                if let Err(error) = host.seed_bundle(&id, &path, first_run, enabled).await {
                    eprintln!("[plugins] {id} 随附包处理失败：{error}");
                }
            }
            host.boot().await;
            refresh_native(&app, &host);
        }
        publish(&app);
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let state = app.state::<PluginState>();
            let Ok(_admission) = state.operations.enter().await else {
                return;
            };
            state.host.lock().await.tick().await;
        }
    });
    Ok(())
}
#[tauri::command]
pub async fn plugin_list(app: AppHandle) -> Result<Vec<PluginInfo>, String> {
    let state = app.state::<PluginState>();
    let host = state.host.lock().await;
    if let Some(error) = &host.registry_error {
        return Err(error.clone());
    }
    Ok(host.list())
}
#[tauri::command]
pub fn plugin_inspect(name: String, bytes: Vec<u8>) -> Result<Manifest, String> {
    zyglance_plugin_sdk::package::validate_package_name(&name)?;
    Ok(Package::read(&bytes, &crate::platform::plugin_platform())?.manifest)
}
#[tauri::command]
pub async fn plugin_install(
    app: AppHandle,
    name: String,
    bytes: Vec<u8>,
    trusted: bool,
) -> Result<Vec<PluginInfo>, String> {
    if !trusted {
        return Err("请确认插件来自您信任的开发者".into());
    }
    zyglance_plugin_sdk::package::validate_package_name(&name)?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err("插件包超过 64 MiB".into());
    }
    let state = app.state::<PluginState>();
    let _admission = state.operations.enter().await?;
    let package = Package::read(&bytes, &crate::platform::plugin_platform())?;
    let _operation = state
        .operations
        .for_plugin(&package.manifest.id)
        .write_owned()
        .await;
    let mut host = state.host.lock().await;
    if let Some(error) = &host.registry_error {
        return Err(error.clone());
    }
    host.install_package(package, true).await?;
    let result = host.list();
    refresh_native(&app, &host);
    publish(&app);
    Ok(result)
}
#[tauri::command]
pub async fn plugin_load_directory(
    app: AppHandle,
    path: String,
    trusted: bool,
) -> Result<Vec<PluginInfo>, String> {
    if !trusted {
        return Err("请确认开发目录来自您信任的开发者".into());
    }
    let state = app.state::<PluginState>();
    let _admission = state.operations.enter().await?;
    let package = Package::from_directory(Path::new(&path), &crate::platform::plugin_platform())?;
    let _operation = state
        .operations
        .for_plugin(&package.manifest.id)
        .write_owned()
        .await;
    let mut host = state.host.lock().await;
    if let Some(error) = &host.registry_error {
        return Err(error.clone());
    }
    host.install_package(package, false).await?;
    let result = host.list();
    refresh_native(&app, &host);
    publish(&app);
    Ok(result)
}
#[tauri::command]
pub async fn plugin_set_enabled(
    app: AppHandle,
    id: String,
    enabled: bool,
) -> Result<Vec<PluginInfo>, String> {
    let state = app.state::<PluginState>();
    let _admission = state.operations.enter().await?;
    let _operation = state.operations.for_plugin(&id).write_owned().await;
    let mut host = state.host.lock().await;
    host.set_enabled(&id, enabled).await?;
    let result = host.list();
    refresh_native(&app, &host);
    publish(&app);
    Ok(result)
}
#[tauri::command]
pub async fn plugin_uninstall(app: AppHandle, id: String) -> Result<Vec<PluginInfo>, String> {
    let state = app.state::<PluginState>();
    let _admission = state.operations.enter().await?;
    let _operation = state.operations.for_plugin(&id).write_owned().await;
    let mut host = state.host.lock().await;
    host.uninstall(&id).await?;
    let result = host.list();
    refresh_native(&app, &host);
    publish(&app);
    Ok(result)
}
#[tauri::command]
pub async fn plugin_open_directory(app: AppHandle, id: String) -> Result<(), String> {
    let directory = app
        .state::<PluginState>()
        .host
        .lock()
        .await
        .directory(&id)?;
    if !directory.is_dir() {
        return Err("插件安装目录不存在，请重新安装插件".into());
    }
    crate::platform::open_plugin_directory(&directory)
}
#[tauri::command]
pub async fn plugin_assets(app: AppHandle, id: String) -> Result<Assets, String> {
    app.state::<PluginState>().host.lock().await.assets(&id)
}
#[tauri::command]
pub async fn plugin_call(
    app: AppHandle,
    id: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    let state = app.state::<PluginState>();
    let _admission = state.operations.enter().await?;
    state.host.lock().await.call(&id, &method, params).await
}

pub async fn shutdown(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<PluginState>();
    state.operations.close();
    let _operations = state.operations.admission.write().await;
    state.host.lock().await.shutdown().await
}
