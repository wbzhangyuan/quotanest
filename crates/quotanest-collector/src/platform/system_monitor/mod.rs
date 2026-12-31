//! 原生系统采样；失败清除旧基线，关闭后不保留旧读数。
use quotanest_core::domain::system_monitor::{
    MemorySnapshot, SystemSelection, SystemSnapshot, cpu_delta, disk_usage, network_delta,
};
use std::time::Instant;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
use macos::Reader;
#[cfg(target_os = "windows")]
use windows::Reader;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod unsupported {
    #[derive(Default)]
    pub struct Reader;
    impl Reader {
        pub fn new() -> Self {
            Self
        }
        pub fn cpu(&mut self) -> Option<(u64, u64)> {
            None
        }
        pub fn ram(&mut self) -> Option<f64> {
            None
        }
        pub fn disk_space(&mut self) -> Option<(u64, u64)> {
            None
        }
        pub fn memory(&mut self) -> quotanest_core::domain::system_monitor::MemorySnapshot {
            Default::default()
        }
        pub fn gpu(&mut self) -> Option<f64> {
            None
        }
        pub fn network(&mut self) -> Option<(String, u64, u64)> {
            None
        }
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use unsupported::Reader;

/// 只在可见插件请求时采样；由宿主在阻塞线程调用。
pub fn memory_snapshot() -> MemorySnapshot {
    Reader::new().memory()
}

#[derive(Default)]
pub struct SystemSampler {
    reader: Reader,
    cpu: Option<(u64, u64)>,
    network: Option<(String, u64, u64, f64)>,
    started: Option<Instant>,
    selection: SystemSelection,
}

impl SystemSampler {
    pub fn sample(&mut self, selection: SystemSelection) -> SystemSnapshot {
        // 硬盘直接读取容量，切换开关无需重置 CPU 和网速的差分基线。
        let baseline_selection = SystemSelection {
            disk: false,
            ..selection
        };
        if self.selection != baseline_selection {
            self.reader = Reader::new();
            self.cpu = None;
            self.network = None;
            self.selection = baseline_selection;
        }
        let elapsed = self
            .started
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs_f64();
        let cpu = if selection.cpu {
            self.reader.cpu()
        } else {
            None
        };
        let cpu_value = self.cpu.zip(cpu).and_then(|(old, new)| cpu_delta(old, new));
        self.cpu = cpu;
        let network = if selection.upload || selection.download {
            self.reader
                .network()
                .map(|(id, up, down)| (id, up, down, elapsed))
        } else {
            None
        };
        let speeds = self
            .network
            .as_ref()
            .zip(network.as_ref())
            .and_then(|(old, new)| {
                network_delta((&old.0, old.1, old.2, old.3), (&new.0, new.1, new.2, new.3))
            });
        self.network = network;
        SystemSnapshot {
            cpu: cpu_value,
            gpu: if selection.gpu {
                self.reader.gpu()
            } else {
                None
            },
            ram: if selection.ram {
                self.reader.ram()
            } else {
                None
            },
            disk: if selection.disk {
                self.reader
                    .disk_space()
                    .and_then(|(total, free)| disk_usage(total, free))
            } else {
                None
            },
            upload: if selection.upload {
                speeds.map(|s| s.0)
            } else {
                None
            },
            download: if selection.download {
                speeds.map(|s| s.1)
            } else {
                None
            },
        }
    }
}
