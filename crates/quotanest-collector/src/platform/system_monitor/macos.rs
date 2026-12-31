//! 与 Stats 相同的系统 API，使用 Rust 读取；CoreFoundation 对象按创建规则释放。
use quotanest_core::domain::system_monitor::{MemorySnapshot, percentage, top_memory_programs};
use std::{
    ffi::{CStr, CString, c_void},
    ptr,
};

type CF = *const c_void;

/// 最外层应用包合并主程序与嵌套 Helper；独立程序按完整执行路径归组。
fn program_identity(path: &str) -> Option<(String, String)> {
    if let Some(end) = path.find(".app/") {
        let identity = &path[..end + 4];
        let name = std::path::Path::new(identity).file_stem()?.to_str()?;
        return Some((identity.into(), name.into()));
    }
    let name = std::path::Path::new(path).file_name()?.to_str()?;
    Some((path.into(), name.into()))
}

fn memory_programs() -> Option<Vec<quotanest_core::domain::system_monitor::MemoryProgram>> {
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return None;
    }
    // 为枚举期间新启动的进程留空间，满缓冲区时重试，避免静默截断。
    let mut pids = vec![0_i32; count as usize + 256];
    loop {
        let bytes = i32::try_from(pids.len() * size_of::<i32>()).ok()?;
        let read = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if read <= 0 {
            return None;
        }
        if (read as usize) < pids.len() {
            pids.truncate(read as usize);
            break;
        }
        if pids.len() > 1_000_000 {
            return None;
        }
        pids.resize(pids.len() * 2, 0);
    }
    let processes = pids.into_iter().filter(|pid| *pid > 0).filter_map(|pid| {
        let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V2,
                (&mut usage as *mut libc::rusage_info_v2).cast(),
            )
        } != 0
        {
            return None;
        }
        let mut path = [0_u8; 4096];
        let length =
            unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        if length <= 0 {
            return None;
        }
        let end = path.iter().position(|b| *b == 0).unwrap_or(length as usize);
        let path = String::from_utf8_lossy(&path[..end]);
        let (identity, name) = program_identity(&path)?;
        Some((identity, name, usage.ri_phys_footprint))
    });
    Some(top_memory_programs(processes))
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn helpers_belong_to_outer_application_and_executables_keep_identity() {
        assert_eq!(
            program_identity(
                "/Applications/Browser.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper"
            ),
            Some(("/Applications/Browser.app".into(), "Browser".into()))
        );
        assert_eq!(
            program_identity("/usr/bin/tool"),
            Some(("/usr/bin/tool".into(), "tool".into()))
        );
        assert_eq!(program_identity("/"), None);
    }

    #[test]
    #[ignore = "需要原生进程与 vm.swapusage 读取权限，使用 --ignored 在本机验收"]
    fn native_memory_snapshot_is_sorted_and_contains_only_display_names() {
        let value = Reader::new().memory();
        assert!(value.ram.is_some_and(|n| (0.0..=100.0).contains(&n)));
        assert!(value.swap_used_bytes.is_some());
        let programs = value.programs.expect("本机可枚举进程");
        assert!(!programs.is_empty() && programs.len() <= 5);
        assert!(
            programs
                .windows(2)
                .all(|items| items[0].bytes >= items[1].bytes)
        );
        assert!(
            programs
                .iter()
                .all(|p| !p.name.contains('/') && p.bytes > 0)
        );
    }
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: CF, text: *const i8, encoding: u32) -> CF;
    fn CFStringGetCString(value: CF, buffer: *mut i8, size: isize, encoding: u32) -> bool;
    fn CFRelease(value: CF);
    fn CFGetTypeID(value: CF) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: CF, key: CF) -> CF;
    fn CFNumberGetValue(value: CF, kind: isize, output: *mut c_void) -> bool;
}
#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyValue(store: CF, key: CF) -> CF;
}
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const i8) -> CF;
    fn IOServiceGetMatchingServices(port: u32, matching: CF, iterator: *mut u32) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: CF, allocator: CF, options: u32) -> CF;
    fn IOObjectRelease(object: u32) -> i32;
}
unsafe extern "C" {
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
    fn mach_host_self() -> u32;
    static mach_task_self_: u32;
}

struct Owned(CF);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}
fn string(text: &str) -> Owned {
    let text = CString::new(text).expect("固定系统键不含 NUL");
    Owned(unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), 0x08000100) })
}
fn property(dictionary: CF, key: &str) -> CF {
    if dictionary.is_null() || unsafe { CFGetTypeID(dictionary) != CFDictionaryGetTypeID() } {
        return ptr::null();
    }
    let key = string(key);
    unsafe { CFDictionaryGetValue(dictionary, key.0) }
}
fn number(value: CF) -> Option<f64> {
    if value.is_null() || unsafe { CFGetTypeID(value) != CFNumberGetTypeID() } {
        return None;
    }
    let mut result = 0.0_f64;
    // kCFNumberDoubleType = 13。
    (unsafe { CFNumberGetValue(value, 13, (&mut result as *mut f64).cast()) } && result.is_finite())
        .then_some(result)
}
fn sysctl_u64(name: &CStr) -> Option<u64> {
    let mut value = 0_u64;
    let mut size = size_of::<u64>();
    (unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut u64).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    } == 0)
        .then_some(value)
}
struct Host(u32);
impl Host {
    fn new() -> Self {
        Self(unsafe { mach_host_self() })
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            mach_port_deallocate(mach_task_self_, self.0);
        }
    }
}

#[derive(Default)]
pub struct Reader;
impl Reader {
    pub fn new() -> Self {
        Self
    }
    pub fn memory(&mut self) -> MemorySnapshot {
        let mut swap: libc::xsw_usage = unsafe { std::mem::zeroed() };
        let mut size = size_of::<libc::xsw_usage>();
        let swap_used_bytes = (unsafe {
            libc::sysctlbyname(
                c"vm.swapusage".as_ptr(),
                (&mut swap as *mut libc::xsw_usage).cast(),
                &mut size,
                ptr::null_mut(),
                0,
            )
        } == 0
            && size == size_of::<libc::xsw_usage>())
        .then_some(swap.xsu_used);
        MemorySnapshot {
            ram: self.ram(),
            swap_used_bytes,
            programs: memory_programs(),
        }
    }
    pub fn cpu(&mut self) -> Option<(u64, u64)> {
        let host = Host::new();
        let mut info: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        if unsafe {
            libc::host_statistics(
                host.0,
                libc::HOST_CPU_LOAD_INFO,
                (&mut info as *mut libc::host_cpu_load_info).cast(),
                &mut count,
            )
        } != 0
        {
            return None;
        }
        let total = info.cpu_ticks.iter().map(|n| u64::from(*n)).sum::<u64>();
        Some((
            total - u64::from(info.cpu_ticks[libc::CPU_STATE_IDLE as usize]),
            total,
        ))
    }
    pub fn disk_space(&mut self) -> Option<(u64, u64)> {
        let mut capacity = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // APFS 启动卷共享容器空闲块，按总量与空闲量计算整个容器的占用。
        if unsafe { libc::statfs(c"/".as_ptr(), capacity.as_mut_ptr()) } != 0 {
            return None;
        }
        let capacity = unsafe { capacity.assume_init() };
        Some((capacity.f_blocks, capacity.f_bfree))
    }

    pub fn ram(&mut self) -> Option<f64> {
        let host = Host::new();
        let mut info: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        if unsafe {
            libc::host_statistics64(
                host.0,
                libc::HOST_VM_INFO64,
                (&mut info as *mut libc::vm_statistics64).cast(),
                &mut count,
            )
        } != 0
        {
            return None;
        }
        let pages = (u64::from(info.active_count)
            + u64::from(info.inactive_count)
            + u64::from(info.speculative_count)
            + u64::from(info.wire_count)
            + u64::from(info.compressor_page_count))
        .saturating_sub(u64::from(info.purgeable_count) + u64::from(info.external_page_count));
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page_size <= 0 {
            return None;
        }
        percentage(
            pages.saturating_mul(page_size as u64),
            sysctl_u64(c"hw.memsize")?,
        )
    }
    pub fn gpu(&mut self) -> Option<f64> {
        let mut iterator = 0;
        if unsafe {
            IOServiceGetMatchingServices(
                0,
                IOServiceMatching(c"IOAccelerator".as_ptr()),
                &mut iterator,
            )
        } != 0
        {
            return None;
        }
        let key = string("PerformanceStatistics");
        let mut peak: Option<f64> = None;
        loop {
            let service = unsafe { IOIteratorNext(iterator) };
            if service == 0 {
                break;
            }
            let statistics =
                Owned(unsafe { IORegistryEntryCreateCFProperty(service, key.0, ptr::null(), 0) });
            let value = number(property(statistics.0, "Device Utilization %"))
                .or_else(|| number(property(statistics.0, "GPU Activity(%)")));
            if let Some(value) = value {
                peak = Some(peak.map_or(value, |old| old.max(value)));
            }
            unsafe {
                IOObjectRelease(service);
            }
        }
        unsafe {
            IOObjectRelease(iterator);
        }
        peak.map(|n| n.clamp(0.0, 100.0))
    }
    pub fn network(&mut self) -> Option<(String, u64, u64)> {
        let mut primary = None;
        for key in ["State:/Network/Global/IPv4", "State:/Network/Global/IPv6"] {
            let key = string(key);
            let global = Owned(unsafe { SCDynamicStoreCopyValue(ptr::null(), key.0) });
            let interface = property(global.0, "PrimaryInterface");
            if !interface.is_null() && unsafe { CFGetTypeID(interface) == CFStringGetTypeID() } {
                let mut buffer = [0_i8; 128];
                if unsafe { CFStringGetCString(interface, buffer.as_mut_ptr(), 128, 0x08000100) } {
                    let name = unsafe { CStr::from_ptr(buffer.as_ptr()) }
                        .to_string_lossy()
                        .into_owned();
                    if name.starts_with("en") {
                        primary = Some(name);
                        break;
                    }
                }
            }
        }
        let mut list = ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return None;
        }
        let mut current = list;
        let mut candidates = Vec::new();
        while !current.is_null() {
            let entry = unsafe { &*current };
            if !entry.ifa_addr.is_null()
                && !entry.ifa_data.is_null()
                && unsafe { (*entry.ifa_addr).sa_family } == libc::AF_LINK as u8
                && entry.ifa_flags & (libc::IFF_UP | libc::IFF_RUNNING) as u32
                    == (libc::IFF_UP | libc::IFF_RUNNING) as u32
            {
                let name = unsafe { CStr::from_ptr(entry.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                if name.starts_with("en") {
                    // getifaddrs 提供接口选择；字节数随后用路由表的 64 位计数替换。
                    let data = unsafe { &*(entry.ifa_data as *const libc::if_data) };
                    candidates.push((name, u64::from(data.ifi_obytes), u64::from(data.ifi_ibytes)));
                }
            }
            current = entry.ifa_next;
        }
        unsafe {
            libc::freeifaddrs(list);
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        let (name, _, _) = primary
            .and_then(|name| candidates.iter().find(|item| item.0 == name).cloned())
            .or_else(|| candidates.into_iter().next())?;
        let cname = CString::new(name.as_str()).ok()?;
        let index = unsafe { libc::if_nametoindex(cname.as_ptr()) };
        let mut mib = [
            libc::CTL_NET,
            libc::PF_ROUTE,
            0,
            0,
            libc::NET_RT_IFLIST2,
            index as i32,
        ];
        let mut size = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                6,
                ptr::null_mut(),
                &mut size,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        let mut buffer = vec![0_u8; size];
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                6,
                buffer.as_mut_ptr().cast(),
                &mut size,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        let mut offset = 0;
        while offset + 4 <= size {
            let length = u16::from_ne_bytes([buffer[offset], buffer[offset + 1]]) as usize;
            if length == 0 || offset + length > size {
                break;
            }
            if buffer[offset + 3] == libc::RTM_IFINFO2 as u8
                && length >= size_of::<libc::if_msghdr2>()
            {
                let message = unsafe {
                    ptr::read_unaligned(buffer.as_ptr().add(offset).cast::<libc::if_msghdr2>())
                };
                if u32::from(message.ifm_index) == index {
                    return Some((
                        name,
                        message.ifm_data.ifi_obytes,
                        message.ifm_data.ifi_ibytes,
                    ));
                }
            }
            offset += length;
        }
        None
    }
}
