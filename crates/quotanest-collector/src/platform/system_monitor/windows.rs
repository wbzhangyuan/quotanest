//! Windows 原生采集，所有句柄由单个采样器持有；不依赖系统界面语言。
use quotanest_core::domain::system_monitor::{
    MemorySnapshot, gpu_engine_peak, percentage, top_memory_programs,
};
use std::{collections::BTreeMap, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{
        Performance::*,
        ProcessStatus::*,
        SystemInformation::{GetSystemWindowsDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{
            GetSystemTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
            QueryFullProcessImageNameW,
        },
    },
};

#[derive(Default)]
pub struct Reader {
    query: usize,
    counter: usize,
}
impl Drop for Reader {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query as PDH_HQUERY);
            }
        }
    }
}
fn ticks(value: FILETIME) -> u64 {
    u64::from(value.dwHighDateTime) << 32 | u64::from(value.dwLowDateTime)
}

unsafe extern "system" fn page_file_usage(
    context: *mut std::ffi::c_void,
    info: *mut ENUM_PAGE_FILE_INFORMATION,
    _name: *const u16,
) -> i32 {
    // 回调上下文只在同步枚举期间借用，累加实际已用页而非提交上限。
    let total = unsafe { &mut *context.cast::<u64>() };
    *total = total.saturating_add(unsafe { (*info).TotalInUse } as u64);
    1
}

fn memory_programs() -> Option<Vec<quotanest_core::domain::system_monitor::MemoryProgram>> {
    let mut pids = vec![0_u32; 1024];
    loop {
        let capacity = u32::try_from(pids.len() * size_of::<u32>()).ok()?;
        let mut needed = 0;
        if unsafe { EnumProcesses(pids.as_mut_ptr(), capacity, &mut needed) } == 0 {
            return None;
        }
        if needed < capacity {
            pids.truncate(needed as usize / size_of::<u32>());
            break;
        }
        if pids.len() > 1_000_000 {
            return None;
        }
        pids.resize(pids.len() * 2, 0);
    }
    let processes = pids.into_iter().filter_map(|pid| {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let mut path = vec![0_u16; 32768];
        let mut length = path.len() as u32;
        let read = unsafe {
            GetProcessMemoryInfo(
                handle,
                &mut counters,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        } != 0
            && unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) }
                != 0;
        unsafe {
            CloseHandle(handle);
        }
        if !read {
            return None;
        }
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let name = std::path::Path::new(&path)
            .file_stem()?
            .to_string_lossy()
            .into_owned();
        Some((path.to_lowercase(), name, counters.WorkingSetSize as u64))
    });
    Some(top_memory_programs(processes))
}

impl Reader {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn memory(&mut self) -> MemorySnapshot {
        let mut pages = 0_u64;
        let mut performance = PERFORMANCE_INFORMATION {
            cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        let swap_used_bytes = (unsafe {
            GetPerformanceInfo(
                &mut performance,
                size_of::<PERFORMANCE_INFORMATION>() as u32,
            )
        } != 0
            && unsafe { EnumPageFilesW(Some(page_file_usage), (&mut pages as *mut u64).cast()) }
                != 0)
            .then(|| pages.saturating_mul(performance.PageSize as u64));
        MemorySnapshot {
            ram: self.ram(),
            swap_used_bytes,
            programs: memory_programs(),
        }
    }
    pub fn cpu(&mut self) -> Option<(u64, u64)> {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let total = ticks(kernel).saturating_add(ticks(user));
        Some((total.saturating_sub(ticks(idle)), total))
    }
    pub fn disk_space(&mut self) -> Option<(u64, u64)> {
        let mut path = [0_u16; 260];
        let length = unsafe { GetSystemWindowsDirectoryW(path.as_mut_ptr(), path.len() as u32) };
        if length == 0 || length as usize >= path.len() {
            return None;
        }
        let (mut total, mut free) = (0, 0);
        // 总量和空闲量使用相同的当前用户配额口径。
        let read =
            unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, ptr::null_mut()) };
        (read != 0).then_some((total, free))
    }

    pub fn ram(&mut self) -> Option<f64> {
        let mut value = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut value) } == 0 {
            return None;
        }
        percentage(
            value.ullTotalPhys.saturating_sub(value.ullAvailPhys),
            value.ullTotalPhys,
        )
    }
    pub fn network(&mut self) -> Option<(String, u64, u64)> {
        let mut table = ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
            return None;
        }
        let mut best = 0;
        // 仅查询路由，不产生网络请求；VPN 默认路由不满足物理接口过滤时选活动物理接口。
        unsafe {
            GetBestInterface(0x01010101, &mut best);
        }
        let rows = unsafe {
            std::slice::from_raw_parts(
                ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
                (*table).NumEntries as usize,
            )
        };
        let mut candidates = BTreeMap::new();
        for row in rows {
            if row.OperStatus == IfOperStatusUp
                && (row.Type == 6 || row.Type == 71)
                && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
            {
                candidates.insert(
                    row.InterfaceIndex,
                    (
                        unsafe { row.InterfaceLuid.Value }.to_string(),
                        row.OutOctets,
                        row.InOctets,
                    ),
                );
            }
        }
        let result = candidates
            .remove(&best)
            .or_else(|| candidates.into_values().next());
        unsafe {
            FreeMibTable(table.cast());
        }
        result
    }
    pub fn gpu(&mut self) -> Option<f64> {
        if self.query == 0 {
            let mut query = ptr::null_mut();
            if unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage"
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut counter = ptr::null_mut();
            if unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } != 0 {
                unsafe {
                    PdhCloseQuery(query);
                }
                return None;
            }
            self.query = query as usize;
            self.counter = counter as usize;
            unsafe {
                PdhCollectQueryData(query);
            }
            return None;
        }
        if unsafe { PdhCollectQueryData(self.query as PDH_HQUERY) } != 0 {
            return None;
        }
        for _ in 0..3 {
            let (mut size, mut count) = (0, 0);
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter as PDH_HCOUNTER,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    ptr::null_mut(),
                )
            };
            if status != PDH_MORE_DATA || size == 0 || size > 16 * 1024 * 1024 {
                return None;
            }
            // usize 缓冲保证指针/union 对齐，字符串也保存在同一分配内。
            let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter as PDH_HCOUNTER,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    buffer.as_mut_ptr().cast(),
                )
            };
            if status == PDH_MORE_DATA {
                continue;
            }
            if status != 0
                || count as usize * size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()
                    > buffer.len() * size_of::<usize>()
            {
                return None;
            }
            let items = unsafe {
                std::slice::from_raw_parts(
                    buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                    count as usize,
                )
            };
            let mut samples = Vec::new();
            for item in items {
                if item.FmtValue.CStatus > 1 || item.szName.is_null() {
                    continue;
                }
                let start = buffer.as_ptr() as usize;
                let end = start + buffer.len() * size_of::<usize>();
                let name = item.szName as usize;
                if name < start || name >= end || !name.is_multiple_of(2) {
                    continue;
                }
                let available = (end - name) / 2;
                let text = unsafe { std::slice::from_raw_parts(item.szName, available) };
                let Some(length) = text.iter().position(|n| *n == 0) else {
                    continue;
                };
                samples.push((String::from_utf16_lossy(&text[..length]), unsafe {
                    item.FmtValue.Anonymous.doubleValue
                }));
            }
            return gpu_engine_peak(samples.iter().map(|(name, value)| (name.as_str(), *value)));
        }
        None
    }
}
