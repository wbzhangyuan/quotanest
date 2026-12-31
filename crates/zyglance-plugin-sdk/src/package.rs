//! .qn 包使用标准 ZIP_STORED 容器。拒绝压缩、链接、重复路径和未声明的文件。
//! 只解析中央目录指定的条目；在任何写入或执行前完成全包校验。
use crate::{MAX_PACKAGE_BYTES, Manifest, valid_path};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub struct Package {
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
    pub digest: String,
}
/// 文件入口统一要求 .qn，内容仍由全包校验决定是否有效。
pub fn validate_package_name(name: &str) -> Result<(), String> {
    if !name.to_ascii_lowercase().ends_with(".qn") {
        return Err("请选择 .qn 格式的 QuotaNest 插件安装包".into());
    }
    Ok(())
}
fn u16_at(bytes: &[u8], at: usize) -> Result<u16, String> {
    Ok(u16::from_le_bytes(
        bytes
            .get(at..at + 2)
            .ok_or("插件包被截断")?
            .try_into()
            .unwrap(),
    ))
}
fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    Ok(u32::from_le_bytes(
        bytes
            .get(at..at + 4)
            .ok_or("插件包被截断")?
            .try_into()
            .unwrap(),
    ))
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Package {
    pub fn from_directory(directory: &std::path::Path, platform: &str) -> Result<Self, String> {
        Self::directory_snapshot(directory, platform, 64 * 1024)
    }

    /// 已安装的 .qn 清单沿用包的总大小上限，开发目录仍有独立清单限制。
    pub fn from_cache(directory: &std::path::Path, platform: &str) -> Result<Self, String> {
        Self::directory_snapshot(directory, platform, MAX_PACKAGE_BYTES as u64)
    }

    fn directory_snapshot(
        directory: &std::path::Path,
        platform: &str,
        max_manifest_bytes: u64,
    ) -> Result<Self, String> {
        if directory.is_symlink() || !directory.is_dir() {
            return Err("开发目录必须是普通目录".into());
        }
        let manifest_path = directory.join("plugin.json");
        if manifest_path.is_symlink()
            || std::fs::metadata(&manifest_path)
                .map_err(|e| e.to_string())?
                .len()
                > max_manifest_bytes
        {
            return Err("开发清单无效".into());
        }
        let manifest_bytes = std::fs::read(&manifest_path).map_err(|e| e.to_string())?;
        let manifest: Manifest =
            serde_json::from_slice(&manifest_bytes).map_err(|e| e.to_string())?;
        manifest.validate(platform)?;
        if manifest.files.len() > 127 {
            return Err("开发目录文件数量无效".into());
        }
        let mut files = BTreeMap::from([("plugin.json".into(), manifest_bytes)]);
        let mut total = files["plugin.json"].len();
        for (name, hash) in &manifest.files {
            let mut path = directory.to_path_buf();
            for part in name.split('/') {
                path.push(part);
                if std::fs::symlink_metadata(&path)
                    .map_err(|e| e.to_string())?
                    .file_type()
                    .is_symlink()
                {
                    return Err("开发目录不能包含链接".into());
                }
            }
            let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > MAX_PACKAGE_BYTES as u64 {
                return Err("开发文件大小无效".into());
            }
            total = total
                .checked_add(metadata.len() as usize)
                .ok_or("开发目录过大")?;
            if total > MAX_PACKAGE_BYTES {
                return Err("开发目录超过 64 MiB".into());
            }
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            if sha256(&bytes) != hash.to_lowercase() {
                return Err("开发目录校验失败，请重新构建".into());
            }
            files.insert(name.clone(), bytes);
        }
        // 同一内容获得稳定的开发快照身份，不让运行中的插件读取可变源码。
        let mut hasher = Sha256::new();
        for (name, bytes) in &files {
            hasher.update((name.len() as u64).to_le_bytes());
            hasher.update(name.as_bytes());
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        Ok(Self {
            manifest,
            files,
            digest: format!("{:x}", hasher.finalize()),
        })
    }
    pub fn read(bytes: &[u8], platform: &str) -> Result<Self, String> {
        if bytes.len() > MAX_PACKAGE_BYTES || bytes.len() < 22 {
            return Err("插件包大小无效".into());
        }
        let end = bytes.len() - 22;
        // 打包工具不生成注释、多磁盘、ZIP64 或数据描述符。
        if u32_at(bytes, end)? != 0x06054b50
            || u16_at(bytes, end + 4)? != 0
            || u16_at(bytes, end + 6)? != 0
            || u16_at(bytes, end + 20)? != 0
        {
            return Err("插件安装包格式无效，请使用 QuotaNest 打包工具生成 .qn 文件".into());
        }
        let count = usize::from(u16_at(bytes, end + 10)?);
        if count == 0 || count > 128 || u16_at(bytes, end + 8)? as usize != count {
            return Err("插件包文件数量无效".into());
        }
        let mut at = u32_at(bytes, end + 16)? as usize;
        if at.checked_add(u32_at(bytes, end + 12)? as usize) != Some(end) {
            return Err("插件包目录无效".into());
        }
        let central_start = at;
        let mut files = BTreeMap::new();
        let mut regions = Vec::new();
        for _ in 0..count {
            if u32_at(bytes, at)? != 0x02014b50 {
                return Err("插件包目录损坏".into());
            }
            let flags = u16_at(bytes, at + 8)?;
            let method = u16_at(bytes, at + 10)?;
            let size = u32_at(bytes, at + 24)? as usize;
            let name_len = usize::from(u16_at(bytes, at + 28)?);
            let extra = usize::from(u16_at(bytes, at + 30)?);
            let comment = usize::from(u16_at(bytes, at + 32)?);
            let attrs = u32_at(bytes, at + 38)?;
            let offset = u32_at(bytes, at + 42)? as usize;
            if flags & !0x800 != 0
                || method != 0
                || u32_at(bytes, at + 20)? as usize != size
                || size > MAX_PACKAGE_BYTES
                || (attrs >> 16) & 0xf000 != 0x8000
            {
                return Err("插件包只支持未压缩的普通文件".into());
            }
            let name = std::str::from_utf8(
                bytes
                    .get(at + 46..at + 46 + name_len)
                    .ok_or("文件名被截断")?,
            )
            .map_err(|_| "插件包文件名无效")?
            .to_string();
            if !valid_path(&name) || files.contains_key(&name) {
                return Err("插件包含不安全或重复的路径".into());
            }
            if u32_at(bytes, offset)? != 0x04034b50
                || u16_at(bytes, offset + 6)? != flags
                || u16_at(bytes, offset + 8)? != method
                || u32_at(bytes, offset + 18)? as usize != size
                || u32_at(bytes, offset + 22)? as usize != size
                || u16_at(bytes, offset + 26)? as usize != name_len
            {
                return Err("插件包文件头不一致".into());
            }
            let start = offset + 30 + name_len + usize::from(u16_at(bytes, offset + 28)?);
            let stop = start.checked_add(size).ok_or("文件长度溢出")?;
            if stop > central_start || regions.iter().any(|(a, b)| offset < *b && stop > *a) {
                return Err("插件包文件区间无效".into());
            }
            let local_name = bytes
                .get(offset + 30..offset + 30 + name_len)
                .ok_or("文件头被截断")?;
            let data = bytes.get(start..stop).ok_or("文件内容被截断")?;
            if local_name != name.as_bytes()
                || crc32(data) != u32_at(bytes, at + 16)?
                || u32_at(bytes, offset + 14)? != u32_at(bytes, at + 16)?
            {
                return Err("插件包文件校验失败".into());
            }
            regions.push((offset, stop));
            files.insert(name, data.to_vec());
            at += 46 + name_len + extra + comment;
        }
        if at != end {
            return Err("插件包目录长度不一致".into());
        }
        let manifest: Manifest =
            serde_json::from_slice(files.get("plugin.json").ok_or("缺少 plugin.json")?)
                .map_err(|e| format!("插件清单无法读取：{e}"))?;
        manifest.validate(platform)?;
        if files.len() != manifest.files.len() + 1 {
            return Err("插件包含未声明文件".into());
        }
        for (name, hash) in &manifest.files {
            if sha256(files.get(name).ok_or("插件缺少文件")?) != hash.to_lowercase() {
                return Err("插件文件 SHA-256 不一致".into());
            }
        }
        Ok(Self {
            manifest,
            files,
            digest: sha256(bytes),
        })
    }
    pub fn write_to(&self, directory: &std::path::Path) -> Result<(), String> {
        std::fs::create_dir(directory).map_err(|e| e.to_string())?;
        for (name, bytes) in &self.files {
            let path = directory.join(name);
            std::fs::create_dir_all(path.parent().ok_or("路径无效")?).map_err(|e| e.to_string())?;
            std::fs::write(path, bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
