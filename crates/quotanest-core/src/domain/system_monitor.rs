//! 系统摘要的纯数值规则；累计计数与单调时间由平台采样器提供。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemSelection {
    pub cpu: bool,
    pub gpu: bool,
    pub ram: bool,
    pub disk: bool,
    pub upload: bool,
    pub download: bool,
}

impl SystemSelection {
    pub fn any(self) -> bool {
        self.cpu || self.gpu || self.ram || self.disk || self.upload || self.download
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemSnapshot {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub ram: Option<f64>,
    pub disk: Option<f64>,
    pub upload: Option<f64>,
    pub download: Option<f64>,
}

/// 本机内存详情，不包含路径、PID 或命令行，不进入同步协议。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProgram {
    pub name: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemorySnapshot {
    pub ram: Option<f64>,
    pub swap_used_bytes: Option<u64>,
    pub programs: Option<Vec<MemoryProgram>>,
}

/// 平台提供应用身份；先合并所有进程再截取前五，不能先取进程前五。
pub fn top_memory_programs(
    processes: impl IntoIterator<Item = (String, String, u64)>,
) -> Vec<MemoryProgram> {
    let mut groups = std::collections::BTreeMap::<String, MemoryProgram>::new();
    for (identity, name, bytes) in processes {
        let group = groups
            .entry(identity)
            .or_insert(MemoryProgram { name, bytes: 0 });
        group.bytes = group.bytes.saturating_add(bytes);
    }
    let mut programs: Vec<_> = groups.into_values().collect();
    programs.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    programs.truncate(5);
    programs
}

pub fn percentage(used: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

pub fn disk_usage(total: u64, free: u64) -> Option<f64> {
    percentage(total.checked_sub(free)?, total)
}

pub fn cpu_delta(previous: (u64, u64), current: (u64, u64)) -> Option<f64> {
    percentage(
        current.0.checked_sub(previous.0)?,
        current.1.checked_sub(previous.1)?,
    )
}

/// 身份或累计量变化后必须重建基线，不能把另一网卡的累计值当作差值。
pub fn network_delta(
    previous: (&str, u64, u64, f64),
    current: (&str, u64, u64, f64),
) -> Option<(f64, f64)> {
    let seconds = current.3 - previous.3;
    if previous.0 != current.0 || !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Some((
        current.1.checked_sub(previous.1)? as f64 / seconds,
        current.2.checked_sub(previous.2)? as f64 / seconds,
    ))
}

pub fn percent_text(value: Option<f64>) -> String {
    value
        .filter(|v| v.is_finite())
        .map(|v| format!("{:.0}%", v.clamp(0.0, 100.0)))
        .unwrap_or_else(|| "—".into())
}

pub fn speed_text(value: Option<f64>) -> String {
    speed_text_with_length(value, 3)
}

/// 长度只计数字与小数点；单位独立显示，舍入后重新检查字符预算。
pub fn speed_text_with_length(value: Option<f64>, length: u8) -> String {
    let Some(value) = value.filter(|v| v.is_finite() && *v >= 0.0) else {
        return "—".into();
    };
    let units = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    let mut scaled = value;
    let mut unit = 0;
    let length = usize::from(length.clamp(3, 8));
    let ceiling = 10_f64.powi(length as i32);
    let threshold = ceiling.min(1024.0);
    // 四舍五入后将出现四位整数时先换单位，防止 999.5 变为 1000。
    while scaled.round() >= threshold && unit < units.len() - 1 {
        scaled /= 1024.0;
        unit += 1;
    }
    scaled = scaled.min(ceiling - 1.0);
    let max_decimals = if unit == 0 { 0 } else { length - 2 };
    for decimals in (0..=max_decimals).rev() {
        let factor = 10_f64.powi(decimals as i32);
        let rounded = (scaled * factor).round() / factor;
        let number = format!("{rounded:.decimals$}");
        if number.len() <= length {
            return format!("{number} {}", units[unit]);
        }
    }
    unreachable!("clamped integer always fits character budget")
}

/// PDH 每个进程独立计数；同一物理引擎相加，可并行引擎取最大值。
pub fn gpu_engine_peak<'a>(samples: impl IntoIterator<Item = (&'a str, f64)>) -> Option<f64> {
    let mut engines = std::collections::BTreeMap::<&str, f64>::new();
    for (name, value) in samples {
        if !value.is_finite() || value < 0.0 {
            continue;
        }
        let Some(start) = name.find("luid_") else {
            continue;
        };
        let key = name[start..].split("_engtype_").next()?;
        if !key.contains("_phys_") || !key.contains("_eng_") {
            continue;
        }
        *engines.entry(key).or_default() += value;
    }
    engines
        .into_values()
        .reduce(f64::max)
        .map(|value| value.clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_reset_and_actual_elapsed_time() {
        assert_eq!(cpu_delta((50, 100), (80, 200)), Some(30.0));
        assert_eq!(cpu_delta((50, 100), (30, 200)), None);
        assert_eq!(cpu_delta((50, 100), (50, 100)), None);
        assert_eq!(
            network_delta(("en0", 100, 200, 1.0), ("en0", 300, 800, 3.0)),
            Some((100.0, 300.0))
        );
        assert_eq!(
            network_delta(("en0", 100, 200, 1.0), ("en1", 300, 800, 3.0)),
            None
        );
        assert_eq!(
            network_delta(("en0", 100, 200, 1.0), ("en0", 50, 800, 3.0)),
            None
        );
        assert_eq!(
            network_delta(("en0", 100, 200, 1.0), ("en0", 300, 800, 1.0)),
            None
        );
    }
    #[test]
    fn unknown_and_binary_units() {
        assert_eq!(percentage(0, 0), None);
        assert_eq!(percentage(120, 100), Some(100.0));
        assert_eq!(percent_text(None), "—");
        assert_eq!(speed_text(None), "—");
        assert_eq!(speed_text(Some(0.0)), "0 B/s");
        assert_eq!(speed_text(Some(22.0 * 1024.0)), "22 KB/s");
        assert_eq!(speed_text(Some(1.5 * 1024.0 * 1024.0)), "1.5 MB/s");
        assert_eq!(speed_text(Some(f64::NAN)), "—");
    }

    #[test]
    fn disk_usage_distinguishes_empty_full_and_invalid_capacity() {
        assert_eq!(disk_usage(500, 200), Some(60.0));
        assert_eq!(disk_usage(500, 500), Some(0.0));
        assert_eq!(disk_usage(500, 0), Some(100.0));
        assert_eq!(disk_usage(0, 0), None);
        assert_eq!(disk_usage(500, 501), None);
    }
    #[test]
    fn speed_numbers_fit_three_characters_at_rounding_and_unit_boundaries() {
        for (value, expected) in [
            (9.49, "9 B/s"),
            (9.5, "10 B/s"),
            (999.49, "999 B/s"),
            (999.5, "1.0 KB/s"),
            (352.0 * 1024.0, "352 KB/s"),
            (42.0 * 1024.0, "42 KB/s"),
            (9.95 * 1024.0, "10 KB/s"),
            (12.4 * 1024.0_f64.powi(2), "12 MB/s"),
            (12.5 * 1024.0_f64.powi(2), "13 MB/s"),
            (1000.0 * 1024.0, "1.0 MB/s"),
            (1023.0 * 1024.0, "1.0 MB/s"),
            (1024.0 * 1024.0, "1.0 MB/s"),
        ] {
            assert_eq!(speed_text(Some(value)), expected, "{value}");
        }
        for unit in 0..=4 {
            for value in [0.0, 0.05, 9.94, 9.95, 99.5, 999.49, 999.5, 1000.0, 1024.0] {
                let text = speed_text(Some(value * 1024.0_f64.powi(unit)));
                let number = text.split_whitespace().next().unwrap();
                assert!(number.len() <= 3, "{text}");
                assert!(number.chars().all(|c| c.is_ascii_digit() || c == '.'));
            }
        }
        assert_eq!(speed_text(Some(f64::MAX)), "999 TB/s");
        for value in [f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert_eq!(speed_text(Some(value)), "—");
        }
    }
    #[test]
    fn configurable_speed_length_handles_rounding_and_invalid_samples() {
        assert_eq!(
            speed_text_with_length(Some(12.34 * 1024.0), 5),
            "12.34 KB/s"
        );
        assert_eq!(speed_text_with_length(Some(12.34 * 1024.0), 3), "12 KB/s");
        assert_eq!(
            speed_text_with_length(Some(9.9999 * 1024.0), 5),
            "10.00 KB/s"
        );
        assert_eq!(speed_text_with_length(Some(999.5), 4), "1000 B/s");
        assert_eq!(speed_text_with_length(Some(1023.5), 4), "1.00 KB/s");
        for length in 3..=8 {
            for unit in 0..=4 {
                for value in [
                    0.0,
                    0.05,
                    9.999,
                    99.999,
                    999.49,
                    999.5,
                    1023.5,
                    1024.0,
                    f64::MAX,
                ] {
                    let text = speed_text_with_length(Some(value * 1024.0_f64.powi(unit)), length);
                    if text == "—" {
                        continue;
                    } // Overflow is an invalid sample.
                    assert!(
                        text.split_whitespace().next().unwrap().len() <= usize::from(length),
                        "{length}: {text}"
                    );
                }
            }
            for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, -1.0] {
                assert_eq!(speed_text_with_length(Some(value), length), "—");
            }
        }
        assert_eq!(speed_text_with_length(Some(f64::MAX), 8), "99999999 TB/s");
    }
    #[test]
    fn gpu_sums_processes_on_each_engine_then_picks_busiest() {
        let samples = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 40.0),
            ("pid_2_luid_0x0_0x1_phys_0_eng_1_engtype_Copy", 50.0),
        ];
        assert_eq!(gpu_engine_peak(samples), Some(70.0));
        assert_eq!(gpu_engine_peak([("bad", 0.0)]), None);
    }
}
