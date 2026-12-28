//! Processor, memory, disks, network traffic. Read only while something shows them.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{CallNtPowerInformation, ProcessorInformation};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::IO::DeviceIoControl;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Disk {
    pub letter: char,
    pub label: String,
    pub free: u64,
    pub total: u64,
    /// How much of the time the drive it is on was at work, 0–1.
    pub busy: f32,
    /// Bytes per second.
    pub read: f64,
    pub write: f64,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Gpu {
    pub name: String,
    /// 0–1.
    pub load: f32,
    /// Degrees Celsius.
    pub temperature: Option<f32>,
    pub mhz: Option<u32>,
    /// Bytes of its own memory; 0 total when unknown.
    pub vram_used: u64,
    pub vram_total: u64,
}
/// What Task Manager lists about memory, in bytes. `None`: could not be read.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Memory {
    pub available: u64,
    pub compressed: Option<u64>,
    pub committed: u64,
    pub commit_limit: u64,
    pub cached: u64,
    pub paged: u64,
    pub nonpaged: u64,
    pub reserved: Option<u64>,
    pub modules: smooth_core::hw::Modules,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stats {
    /// 0–1.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<Disk>,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
    /// Current clock of the processor.
    pub cpu_mhz: Option<u32>,
    /// 0–1, read while the processor is on the bar or its panel is open.
    pub gpu_load: Option<f32>,
    /// Only read while the processor panel is open.
    pub gpu: Option<Gpu>,
    /// Only read while the memory panel is open.
    pub memory: Option<Memory>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub exe: String,
    pub cpu: f32,
    pub memory: u64,
}

/// Raw snapshot of one physical drive from `IOCTL_DISK_PERFORMANCE`.
#[derive(Clone, Copy, Debug, Default)]
struct DrivePerf {
    idle: i64,
    time: i64,
    read: i64,
    write: i64,
}

/// RAII wrapper around a single PDH query.
#[derive(Default)]
struct PdhQuery {
    query: PDH_HQUERY,
    opened: bool,
    collected: bool,
}

// PDH handles are only accessed through `&mut Sampler`.
unsafe impl Send for PdhQuery {}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        if self.opened && !self.query.is_invalid() {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }
}

impl PdhQuery {
    fn open(&mut self) -> Option<PDH_HQUERY> {
        if self.opened {
            return (!self.query.is_invalid()).then_some(self.query);
        }
        self.opened = true;
        unsafe {
            if PdhOpenQueryW(None, 0, &mut self.query) != 0 {
                self.query = PDH_HQUERY::default();
                return None;
            }
        }
        Some(self.query)
    }

    fn collect(&mut self) -> bool {
        if !self.opened || self.query.is_invalid() {
            return false;
        }
        let ok = unsafe { PdhCollectQueryData(self.query) == 0 };
        self.collected = ok;
        ok
    }
}

fn add_english_counter(q: PDH_HQUERY, path: PCWSTR) -> Option<PDH_HCOUNTER> {
    let mut h = PDH_HCOUNTER::default();
    unsafe { (PdhAddEnglishCounterW(q, path, 0, &mut h) == 0).then_some(h) }
}

/// CPU-only PDH query so regular `sample()` never touches GPU counters.
#[derive(Default)]
struct CpuPdh {
    q: PdhQuery,
    cpu_perf: Option<PDH_HCOUNTER>,
}

impl CpuPdh {
    fn collect(&mut self) -> bool {
        if !self.q.opened {
            let Some(q) = self.q.open() else { return false };
            self.cpu_perf = add_english_counter(q, w!(r"\Processor Information(_Total)\% Processor Performance"));
        }
        self.q.collect()
    }

    fn cpu_perf_pct(&self) -> Option<f64> {
        let counter = self.cpu_perf?;
        let mut val = PDH_FMT_COUNTERVALUE::default();
        let status = unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &mut val) };
        if status != 0 || (val.CStatus != PDH_CSTATUS_VALID_DATA && val.CStatus != PDH_CSTATUS_NEW_DATA) {
            return None;
        }
        let pct = unsafe { val.Anonymous.doubleValue };
        (pct.is_finite() && pct > 0.0).then_some(pct)
    }
}

/// GPU-only PDH query, lazily opened and collected only while the CPU/GPU panel is open.
#[derive(Default)]
struct GpuPdh {
    q: PdhQuery,
    gpu_engine: Option<PDH_HCOUNTER>,
    gpu_mem: Option<PDH_HCOUNTER>,
}

impl GpuPdh {
    fn collect(&mut self) -> bool {
        if !self.q.opened {
            let Some(q) = self.q.open() else { return false };
            self.gpu_engine = add_english_counter(q, w!(r"\GPU Engine(*)\Utilization Percentage"));
            self.gpu_mem = add_english_counter(q, w!(r"\GPU Adapter Memory(*)\Dedicated Usage"));
        }
        if self.gpu_engine.is_none() && self.gpu_mem.is_none() {
            return false;
        }
        self.q.collect()
    }

    /// Sums utilization per engine type for the given adapter LUID and returns the busiest (0–1).
    fn gpu_load(&self, luid: LUID) -> f32 {
        let Some(counter) = self.gpu_engine else { return 0.0 };
        let mut buf_size = 0u32;
        let mut count = 0u32;
        let st = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut buf_size, &mut count, None) };
        if st != PDH_MORE_DATA || buf_size == 0 {
            return 0.0;
        }
        let stride = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let cap = (buf_size as usize).div_ceil(stride);
        let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); cap];
        let mut actual_size = (cap * stride) as u32;
        let st = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut actual_size, &mut count, Some(buf.as_mut_ptr())) };
        if st != 0 || count == 0 {
            return 0.0;
        }
        let needle = format!("luid_0x{:08x}_0x{:08x}", luid.HighPart, luid.LowPart);
        let mut by_engine: HashMap<String, f64> = HashMap::new();
        let n = (count as usize).min(buf.len());
        for item in &buf[..n] {
            if item.szName.is_null() {
                continue;
            }
            if item.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA && item.FmtValue.CStatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let name = unsafe { item.szName.to_string().unwrap_or_default() }.to_ascii_lowercase();
            if !name.contains(&needle) {
                continue;
            }
            let eng = name.split("engtype_").nth(1).unwrap_or("");
            if eng.is_empty() {
                continue;
            }
            let v = unsafe { item.FmtValue.Anonymous.doubleValue };
            if v.is_finite() && v > 0.0 {
                *by_engine.entry(eng.to_owned()).or_insert(0.0) += v;
            }
        }
        let max_pct = by_engine.values().copied().fold(0.0f64, f64::max);
        (max_pct / 100.0).clamp(0.0, 1.0) as f32
    }

    /// System-wide dedicated VRAM used by the adapter matching `luid`.
    fn gpu_vram_used(&self, luid: LUID) -> Option<u64> {
        let counter = self.gpu_mem?;
        let mut buf_size = 0u32;
        let mut count = 0u32;
        let st = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut buf_size, &mut count, None) };
        if st != PDH_MORE_DATA || buf_size == 0 {
            return None;
        }
        let stride = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let cap = (buf_size as usize).div_ceil(stride);
        let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); cap];
        let mut actual_size = (cap * stride) as u32;
        let st = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut actual_size, &mut count, Some(buf.as_mut_ptr())) };
        if st != 0 || count == 0 {
            return None;
        }
        let needle = format!("luid_0x{:08x}_0x{:08x}", luid.HighPart, luid.LowPart);
        let mut total = 0u64;
        let mut found = false;
        let n = (count as usize).min(buf.len());
        for item in &buf[..n] {
            if item.szName.is_null() {
                continue;
            }
            if item.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA && item.FmtValue.CStatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let name = unsafe { item.szName.to_string().unwrap_or_default() }.to_ascii_lowercase();
            if !name.contains(&needle) {
                continue;
            }
            let v = unsafe { item.FmtValue.Anonymous.largeValue };
            if v >= 0 {
                total = total.saturating_add(v as u64);
                found = true;
            }
        }
        found.then_some(total)
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(system_information_class: u32, system_information: *mut std::ffi::c_void, system_information_length: u32, return_length: *mut u32) -> i32;
}

#[repr(C)]
struct NtUnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
struct SystemProcessInfo {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: NtUnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
}

/// Reads `WorkingSetSize` for the first process whose image name matches any of `names`
/// (case-insensitive) via `NtQuerySystemInformation(SystemProcessInformation)`, without admin rights.
fn process_working_set(names: &[&str]) -> Option<u64> {
    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    const MAX_BYTES: usize = 64 << 20;

    let mut byte_len = 256usize << 10;
    let mut buf: Vec<usize> = Vec::new();
    let mut written = 0u32;
    for _ in 0..4 {
        let words = byte_len.div_ceil(size_of::<usize>());
        buf.resize(words, 0);
        let cap_bytes = buf.len() * size_of::<usize>();
        let st = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr() as _, cap_bytes as u32, &mut written) };
        if st == 0 {
            break;
        }
        if st != STATUS_INFO_LENGTH_MISMATCH {
            return None;
        }
        let next = (written as usize).saturating_add(64 << 10).max(byte_len.saturating_mul(2));
        if next > MAX_BYTES {
            return None;
        }
        byte_len = next;
        written = 0;
    }
    let total = (written as usize).min(buf.len() * size_of::<usize>());
    if total < size_of::<SystemProcessInfo>() {
        return None;
    }
    let base = buf.as_ptr() as *const u8;
    let mut off = 0usize;
    while off + size_of::<SystemProcessInfo>() <= total {
        // SAFETY: `buf` is `usize`-aligned and `off` is verified against `total`; Windows aligns entries to pointer size.
        let info = unsafe { &*(base.add(off) as *const SystemProcessInfo) };
        if !info.image_name.buffer.is_null() && info.image_name.length > 0 && info.image_name.length % 2 == 0 {
            let slice = unsafe { std::slice::from_raw_parts(info.image_name.buffer, (info.image_name.length / 2) as usize) };
            let name = String::from_utf16_lossy(slice);
            if names.iter().any(|n| name.eq_ignore_ascii_case(n)) {
                return Some(info.working_set_size as u64);
            }
        }
        if info.next_entry_offset == 0 {
            break;
        }
        let step = info.next_entry_offset as usize;
        if step < size_of::<SystemProcessInfo>() || !step.is_multiple_of(align_of::<SystemProcessInfo>()) {
            break;
        }
        off = off.checked_add(step)?;
    }
    None
}

fn compressed_memory() -> Option<u64> {
    process_working_set(&["Memory Compression", "MemCompression"])
}

/// RAII guard for a `D3DKMT` adapter handle.
struct KmtAdapter(u32);
impl Drop for KmtAdapter {
    fn drop(&mut self) {
        if self.0 != 0 {
            let close = D3DKMT_CLOSEADAPTER { hAdapter: self.0 };
            unsafe {
                let _ = D3DKMTCloseAdapter(&close);
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorPowerInfo {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

fn base_cpu_mhz() -> Option<u32> {
    unsafe {
        let mut sys = SYSTEM_INFO::default();
        GetSystemInfo(&mut sys);
        let n = sys.dwNumberOfProcessors.max(1) as usize;
        let mut info = vec![ProcessorPowerInfo::default(); n];
        let status = CallNtPowerInformation(ProcessorInformation, None, 0, Some(info.as_mut_ptr() as _), (n * size_of::<ProcessorPowerInfo>()) as u32);
        if status.is_err() {
            return None;
        }
        let mhz = info[0].max_mhz;
        (mhz > 0).then_some(mhz)
    }
}

fn smbios_modules() -> smooth_core::hw::Modules {
    unsafe {
        let size = GetSystemFirmwareTable(RSMB, 0, None);
        if size <= 8 {
            return smooth_core::hw::Modules::default();
        }
        let mut buf = vec![0u8; size as usize];
        let written = GetSystemFirmwareTable(RSMB, 0, Some(&mut buf));
        if written <= 8 || (written as usize) > buf.len() {
            return smooth_core::hw::Modules::default();
        }
        // Windows prepends an 8-byte RawSMBIOSData header before the structure table.
        smooth_core::hw::modules(&buf[8..written as usize])
    }
}

fn query_kmt_perf(luid: LUID) -> (Option<f32>, Option<u32>) {
    unsafe {
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        if D3DKMTOpenAdapterFromLuid(&mut open).is_err() || open.hAdapter == 0 {
            return (None, None);
        }
        let adapter = KmtAdapter(open.hAdapter);

        let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
        let mut qi = D3DKMT_QUERYADAPTERINFO {
            hAdapter: adapter.0,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: &mut perf as *mut _ as _,
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        let temperature = if D3DKMTQueryAdapterInfo(&mut qi).is_ok() && perf.Temperature > 0 {
            // D3DKMT_ADAPTER_PERFDATA.Temperature is in tenths of a degree Celsius on WDDM drivers
            // (some docs say deci-Kelvin; values > 2000 are clearly deci-Kelvin).
            let raw = perf.Temperature as f32 / 10.0;
            let c = if raw > 200.0 { raw - 273.15 } else { raw };
            (-50.0..=150.0).contains(&c).then_some(c)
        } else {
            None
        };

        let mut mhz = None;
        for node_idx in 0..4u32 {
            let mut node = D3DKMT_NODE_PERFDATA { NodeOrdinal: node_idx, PhysicalAdapterIndex: 0, ..Default::default() };
            let mut qi = D3DKMT_QUERYADAPTERINFO {
                hAdapter: adapter.0,
                Type: KMTQAITYPE_NODEPERFDATA,
                pPrivateDriverData: &mut node as *mut _ as _,
                PrivateDriverDataSize: size_of::<D3DKMT_NODE_PERFDATA>() as u32,
            };
            if D3DKMTQueryAdapterInfo(&mut qi).is_ok() && node.Frequency != 0 {
                if let Some(f) = u32::try_from(node.Frequency / 1_000_000).ok().filter(|&f| f > 0) {
                    mhz = Some(mhz.map_or(f, |cur: u32| cur.max(f)));
                }
            }
        }
        (temperature, mhz)
    }
}

fn best_gpu_adapter() -> Option<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> = None;
        let mut i = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            let is_software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x008c);
            if is_software {
                continue;
            }
            if best.as_ref().is_none_or(|(_, b)| desc.DedicatedVideoMemory > b.DedicatedVideoMemory) {
                best = Some((adapter, desc));
            }
        }
        best
    }
}

#[derive(Default)]
pub struct Sampler {
    cpu: (u64, u64),
    net: Option<(u64, u64, Instant)>,
    /// Previous performance snapshot of each drive, by its number.
    drives: HashMap<u32, DrivePerf>,
    /// `(creation_time, kernel + user)` per PID for `top()`.
    per_process: HashMap<u32, (u64, u64)>,
    process_total: u64,
    top_at: Option<Instant>,
    cpu_pdh: CpuPdh,
    gpu_pdh: GpuPdh,
    gpu_luid: Option<Option<LUID>>,
    base_mhz: Option<Option<u32>>,
    modules: Option<smooth_core::hw::Modules>,
}

fn ft(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
fn cpu_times() -> (u64, u64) {
    let (mut i, mut k, mut u) = Default::default();
    unsafe {
        let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
    }
    // Kernel time includes idle time.
    (ft(i), ft(k) + ft(u))
}

impl Sampler {
    pub fn sample(&mut self, disks: bool, disk_activity: bool) -> Stats {
        let (idle, total) = cpu_times();
        let (di, dt) = (idle.saturating_sub(self.cpu.0), total.saturating_sub(self.cpu.1));
        let first = self.cpu.1 == 0;
        self.cpu = (idle, total);
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe {
            let _ = GlobalMemoryStatusEx(&mut m);
        }
        let (rx, tx) = traffic();
        let now = Instant::now();
        let (mut down, mut up) = (0.0, 0.0);
        if let Some((r0, t0, at)) = self.net {
            let s = (now - at).as_secs_f64().max(0.001);
            (down, up) = (rx.saturating_sub(r0) as f64 / s, tx.saturating_sub(t0) as f64 / s);
        }
        self.net = Some((rx, tx, now));
        let mut list = if disks { self::disks() } else { vec![] };
        if disk_activity && !list.is_empty() {
            self.activity(&mut list);
        } else {
            self.drives.clear();
        }
        let cpu_mhz = self.sample_cpu_mhz();
        Stats {
            cpu: if first || dt == 0 { 0.0 } else { 1.0 - di as f32 / dt as f32 },
            mem_used: m.ullTotalPhys.saturating_sub(m.ullAvailPhys),
            mem_total: m.ullTotalPhys,
            disks: list,
            down,
            up,
            cpu_mhz,
            gpu_load: None,
            gpu: None,
            memory: None,
        }
    }

    fn sample_cpu_mhz(&mut self) -> Option<u32> {
        let base = *self.base_mhz.get_or_insert_with(base_cpu_mhz);
        let base = base?;
        if !self.cpu_pdh.collect() {
            return None;
        }
        let pct = self.cpu_pdh.cpu_perf_pct()?;
        let mhz = (base as f64 * (pct / 100.0)).round();
        (mhz.is_finite() && mhz > 0.0).then_some(mhz as u32)
    }

    fn gpu_luid(&mut self) -> Option<LUID> {
        *self.gpu_luid.get_or_insert_with(|| best_gpu_adapter().map(|(_, desc)| desc.AdapterLuid))
    }

    /// Reads GPU load via PDH using the cached adapter LUID without touching D3DKMT or VRAM.
    pub fn gpu_load(&mut self, stats: &mut Stats) {
        let Some(luid) = self.gpu_luid() else {
            stats.gpu_load = None;
            return;
        };
        if !self.gpu_pdh.collect() || self.gpu_pdh.gpu_engine.is_none() {
            stats.gpu_load = None;
            return;
        }
        stats.gpu_load = Some(self.gpu_pdh.gpu_load(luid));
    }

    /// The readings only an open panel shows; `cpu` also reads the graphics card.
    pub fn details(&mut self, stats: &mut Stats, cpu: bool, memory: bool) {
        if !cpu && !memory {
            return;
        }
        if cpu {
            if stats.gpu_load.is_none() {
                self.gpu_load(stats);
            }
            stats.gpu = self.read_gpu(stats.gpu_load);
        }
        if memory {
            stats.memory = Some(self.read_memory());
        }
    }

    fn read_gpu(&self, load: Option<f32>) -> Option<Gpu> {
        let (adapter, desc) = best_gpu_adapter()?;
        let name = crate::util::text(&desc.Description);
        let vram_total = desc.DedicatedVideoMemory as u64;
        let vram_used = self.gpu_pdh.gpu_vram_used(desc.AdapterLuid).unwrap_or_else(|| unsafe {
            adapter
                .cast::<IDXGIAdapter3>()
                .ok()
                .and_then(|a3| {
                    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                    a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).ok().map(|_| info.CurrentUsage)
                })
                .unwrap_or(0)
        });
        let load = load.unwrap_or_else(|| self.gpu_pdh.gpu_load(desc.AdapterLuid));
        let (temperature, mhz) = query_kmt_perf(desc.AdapterLuid);
        Some(Gpu { name, load, temperature, mhz, vram_used, vram_total })
    }

    fn read_memory(&mut self) -> Memory {
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe {
            let _ = GlobalMemoryStatusEx(&mut m);
        }
        let mut pi = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
        let ok = unsafe { GetPerformanceInfo(&mut pi, pi.cb).is_ok() };
        let page = if ok { pi.PageSize as u64 } else { 0 };
        let committed = if ok { (pi.CommitTotal as u64).saturating_mul(page) } else { 0 };
        let commit_limit = if ok { (pi.CommitLimit as u64).saturating_mul(page) } else { 0 };
        let cached = if ok { (pi.SystemCache as u64).saturating_mul(page) } else { 0 };
        let paged = if ok { (pi.KernelPaged as u64).saturating_mul(page) } else { 0 };
        let nonpaged = if ok { (pi.KernelNonpaged as u64).saturating_mul(page) } else { 0 };
        let compressed = compressed_memory();
        let mut installed_kb = 0u64;
        let reserved = unsafe { GetPhysicallyInstalledSystemMemory(&mut installed_kb).ok().map(|_| installed_kb.saturating_mul(1024).saturating_sub(m.ullTotalPhys)) };
        let modules = *self.modules.get_or_insert_with(smbios_modules);
        Memory { available: m.ullAvailPhys, compressed, committed, commit_limit, cached, paged, nonpaged, reserved, modules }
    }

    /// Partitions of one drive share its activity and throughput, as in Task Manager.
    fn activity(&mut self, disks: &mut [Disk]) {
        let mut seen = HashMap::new();
        for d in disks {
            let Some(n) = drive(d.letter) else { continue };
            let Some(now) = seen.get(&n).copied().or_else(|| drive_perf(n)) else { continue };
            seen.insert(n, now);
            if let Some(was) = self.drives.get(&n) {
                d.busy = busy((was.idle, was.time), (now.idle, now.time));
                let (read, write) = throughput(*was, now);
                d.read = read;
                d.write = write;
            }
        }
        self.drives = seen;
    }

    /// Drop cached per-process timings so reopening the widget starts fresh.
    pub fn clear_top(&mut self) {
        self.per_process.clear();
        self.process_total = 0;
        self.top_at = None;
    }

    /// The hungriest programs, processes of one program added together.
    pub fn top(&mut self, n: usize, by_memory: bool) -> Vec<Process> {
        let now = Instant::now();
        // When the widget was closed (e.g. with no stats island on the bar), old deltas are stale.
        if self.top_at.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(5)) {
            self.clear_top();
        }
        let mut by_exe: HashMap<String, (f32, u64)> = HashMap::new();
        let mut seen = HashMap::with_capacity(self.per_process.len());
        let (_, total) = cpu_times();
        let dt = total.saturating_sub(self.process_total).max(1);
        let mut buf = [0u16; 1024];
        unsafe {
            let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(s, &mut e).is_ok();
            while more {
                let pid = e.th32ProcessID;
                if let Some(p) = (pid > 4).then(|| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()).flatten() {
                    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
                    let _ = GetProcessMemoryInfo(p, &mut c as *mut _ as _, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
                    let (mut a, mut b, mut k, mut u) = Default::default();
                    let _ = GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u);
                    let mut len = buf.len() as u32;
                    let exe = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).map(|_| String::from_utf16_lossy(&buf[..len as usize])).unwrap_or_default();
                    let _ = CloseHandle(p);
                    let (created, used) = (ft(a), ft(k) + ft(u));
                    let cpu = process_cpu(self.per_process.get(&pid).copied(), created, used, dt);
                    seen.insert(pid, (created, used));
                    if !exe.is_empty() {
                        let entry = by_exe.entry(exe).or_insert((0.0, 0));
                        entry.0 += cpu;
                        entry.1 += c.PrivateUsage as u64;
                    }
                }
                more = Process32NextW(s, &mut e).is_ok();
            }
            let _ = CloseHandle(s);
        }
        self.per_process = seen;
        self.process_total = total;
        self.top_at = Some(now);
        let mut out: Vec<Process> = by_exe.into_iter().map(|(exe, (cpu, memory))| Process { exe, cpu, memory }).collect();
        if by_memory {
            out.sort_by_key(|p| std::cmp::Reverse(p.memory));
        } else {
            out.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory)));
        }
        out.truncate(n);
        out
    }
}

fn process_cpu(old: Option<(u64, u64)>, created: u64, used: u64, dt: u64) -> f32 {
    match old {
        // Ignore a reused PID so a new process does not inherit an old one's CPU delta.
        Some((old_created, old_used)) if old_created == created && dt > 0 => used.saturating_sub(old_used) as f32 / dt as f32,
        _ => 0.0,
    }
}

fn traffic() -> (u64, u64) {
    unsafe {
        // Only the interface that leads to the internet; virtual ones would count twice.
        let mut i = 0u32;
        if GetBestInterface(u32::from_le_bytes([1, 1, 1, 1]), &mut i) != 0 {
            return (0, 0);
        }
        let mut row = MIB_IF_ROW2 { InterfaceIndex: i, ..Default::default() };
        if GetIfEntry2(&mut row).is_err() {
            return (0, 0);
        }
        (row.InOctets, row.OutOctets)
    }
}

/// The part of the time between two readings of (idle time, clock) that was not idle.
fn busy(was: (i64, i64), now: (i64, i64)) -> f32 {
    let (idle, time) = (now.0.saturating_sub(was.0), now.1.saturating_sub(was.1));
    if time <= 0 {
        return 0.0;
    }
    (1.0 - idle as f64 / time as f64).clamp(0.0, 1.0) as f32
}
/// Bytes per second read and written between two `DISK_PERFORMANCE` snapshots (100-ns clock).
fn throughput(was: DrivePerf, now: DrivePerf) -> (f64, f64) {
    let dt = now.time.saturating_sub(was.time);
    if dt <= 0 {
        return (0.0, 0.0);
    }
    let secs = dt as f64 / 10_000_000.0;
    let r = now.read.saturating_sub(was.read).max(0) as f64 / secs;
    let w = now.write.saturating_sub(was.write).max(0) as f64 / secs;
    (r, w)
}
/// Ask a drive something that needs no rights and does not wake it up.
fn ask<T: Default>(path: &str, code: u32) -> Option<T> {
    unsafe {
        let h = CreateFileW(&HSTRING::from(path), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, Default::default(), None).ok()?;
        let (mut out, mut n) = (T::default(), 0u32);
        let done = DeviceIoControl(h, code, None, 0, Some(&mut out as *mut T as _), size_of::<T>() as u32, Some(&mut n), None);
        let _ = CloseHandle(h);
        done.ok().map(|_| out)
    }
}
/// The number of the drive a letter is on. A volume over several drives has none.
fn drive(letter: char) -> Option<u32> {
    ask::<STORAGE_DEVICE_NUMBER>(&format!(r"\\.\{letter}:"), IOCTL_STORAGE_GET_DEVICE_NUMBER).map(|d| d.DeviceNumber)
}
fn drive_perf(n: u32) -> Option<DrivePerf> {
    ask::<DISK_PERFORMANCE>(&format!(r"\\.\PhysicalDrive{n}"), IOCTL_DISK_PERFORMANCE).map(|p| DrivePerf { idle: p.IdleTime, time: p.QueryTime, read: p.BytesRead, write: p.BytesWritten })
}

/// The letters of the disks that are built in, or behave like it.
pub(crate) fn fixed() -> Vec<char> {
    const FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u32).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i as u8) as char);
    letters.filter(|l| unsafe { GetDriveTypeW(&HSTRING::from(format!("{l}:\\"))) == FIXED }).collect()
}
pub fn disks() -> Vec<Disk> {
    fixed()
        .into_iter()
        .filter_map(|letter| unsafe {
            let root = HSTRING::from(format!("{letter}:\\"));
            let (mut free, mut total) = (0u64, 0u64);
            GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None).ok()?;
            let mut b = [0u16; 64];
            let _ = GetVolumeInformationW(&root, Some(&mut b), None, None, None, None);
            (total > 0).then(|| Disk { letter, label: crate::util::text(&b), free, total, busy: 0.0, read: 0.0, write: 0.0 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_is_the_time_not_idle() {
        assert_eq!(busy((0, 0), (75, 100)), 0.25);
        assert_eq!(busy((50, 100), (50, 200)), 1.0);
        // The two clocks are not read at the very same moment.
        assert_eq!(busy((0, 0), (101, 100)), 0.0);
        assert_eq!(busy((10, 100), (10, 100)), 0.0);
        // After a drive was taken out and another has its number.
        assert_eq!(busy((500, 900), (1, 2)), 0.0);
    }
    #[test]
    fn process_cpu_ignores_reused_pids_and_clears_state() {
        assert_eq!(process_cpu(None, 10, 50, 100), 0.0);
        assert_eq!(process_cpu(Some((10, 20)), 10, 45, 100), 0.25);
        assert_eq!(process_cpu(Some((10, 20)), 99, 45, 100), 0.0);
        let mut s = Sampler { process_total: 123, top_at: Some(Instant::now()), ..Default::default() };
        s.per_process.insert(42, (10, 20));
        s.clear_top();
        assert!(s.per_process.is_empty());
        assert_eq!(s.process_total, 0);
        assert!(s.top_at.is_none());
    }
    #[test]
    fn sample_skips_disks_and_clears_drive_history_when_unused() {
        let mut s = Sampler::default();
        s.drives.insert(0, DrivePerf { idle: 10, time: 20, read: 0, write: 0 });
        let out = s.sample(false, false);
        assert!(out.disks.is_empty());
        assert!(s.drives.is_empty());
    }
    #[test]
    fn closed_or_memory_panel_does_not_touch_gpu() {
        let mut s = Sampler::default();
        let mut out = s.sample(false, false);
        assert!(!s.gpu_pdh.q.opened);
        s.details(&mut out, false, false);
        assert!(out.gpu.is_none());
        assert!(!s.gpu_pdh.q.opened);
        s.details(&mut out, false, true);
        assert!(out.gpu.is_none());
        assert!(out.memory.is_some());
        assert!(!s.gpu_pdh.q.opened);
    }
    #[test]
    fn throughput_handles_edge_cases() {
        let a = DrivePerf { idle: 0, time: 10_000_000, read: 1_000, write: 2_000 };
        let b = DrivePerf { idle: 0, time: 20_000_000, read: 5_000, write: 10_000 };
        assert_eq!(throughput(a, b), (4_000.0, 8_000.0));
        assert_eq!(throughput(b, a), (0.0, 0.0));
        assert_eq!(throughput(a, a), (0.0, 0.0));
        // Counter reset yields 0 instead of negative.
        let c = DrivePerf { idle: 0, time: 30_000_000, read: 100, write: 200 };
        assert_eq!(throughput(b, c), (0.0, 0.0));
    }
    #[test]
    fn system_process_info_layout_and_query_without_admin() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::offset_of!(SystemProcessInfo, image_name), 0x38);
            assert_eq!(std::mem::offset_of!(SystemProcessInfo, unique_process_id), 0x50);
            assert_eq!(std::mem::offset_of!(SystemProcessInfo, working_set_size), 0x90);
        }
        assert!(process_working_set(&["System"]).is_some_and(|b| b > 0));
        assert_eq!(process_working_set(&["__smooth_nonexistent_process__"]), None);
    }
    #[test]
    #[ignore]
    fn print_hardware_readings() {
        let mut s = Sampler::default();
        let t0 = Instant::now();
        let mut s1 = s.sample(true, true);
        let d_sample1 = t0.elapsed();
        let t1 = Instant::now();
        s.details(&mut s1, true, true);
        let d_details1 = t1.elapsed();
        std::thread::sleep(Duration::from_secs(1));
        let t2 = Instant::now();
        let mut s2 = s.sample(true, true);
        let d_sample2 = t2.elapsed();
        let t3 = Instant::now();
        s.details(&mut s2, true, true);
        let d_details2 = t3.elapsed();
        let t4 = Instant::now();
        let mut s3 = s.sample(true, true);
        s.details(&mut s3, false, true);
        let d_mem_only = t4.elapsed();
        println!(
            "timings: sample1={:.2}ms details1(cpu+mem)={:.2}ms | sample2={:.2}ms details2(cpu+mem)={:.2}ms | sample+mem={:.2}ms",
            d_sample1.as_secs_f64() * 1e3,
            d_details1.as_secs_f64() * 1e3,
            d_sample2.as_secs_f64() * 1e3,
            d_details2.as_secs_f64() * 1e3,
            d_mem_only.as_secs_f64() * 1e3
        );
        println!("sample1: cpu={:.3} cpu_mhz={:?} gpu={:?} memory={:?}", s1.cpu, s1.cpu_mhz, s1.gpu, s1.memory);
        println!("sample2: cpu={:.3} cpu_mhz={:?} gpu={:?} memory={:?}", s2.cpu, s2.cpu_mhz, s2.gpu, s2.memory);
    }
}
