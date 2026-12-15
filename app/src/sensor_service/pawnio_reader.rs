// =====================================================================
//  app/src/sensor_service/pawnio_reader.rs
//  ---------------------------------------------------------------------
//  LocalSystem 传感器服务侧的 PawnIO 硬件读数采集器（纯 Win32 IOCTL）。
//  只提供只读 CPU 封装温度（℃）与 RAPL 功耗（W），带 800ms 采样缓存与 SHA-256 校验。
// =====================================================================

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_ABANDONED,
    WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorPackage,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject, SYNCHRONIZATION_ACCESS_RIGHTS,
};

const PIO_DEVICE_TYPE: u32 = 41394;
const fn ctl_code_buffered(function: u32) -> u32 {
    (PIO_DEVICE_TYPE << 16) | (function << 2)
}
const IOCTL_PIO_LOAD_BINARY: u32 = ctl_code_buffered(0x821);
const IOCTL_PIO_EXECUTE_FN: u32 = ctl_code_buffered(0x841);
const IOCTL_PIO_VERSION: u32 = ctl_code_buffered(0x861);
const MIN_PAWNIO_VERSION: u32 = (2 << 16) | (2 << 8);

const RETRY_INTERVAL: Duration = Duration::from_secs(30);
const CACHE_TTL: Duration = Duration::from_millis(800);

const SHA256_INTEL_MSR: [u8; 32] = [
    0xd6, 0xed, 0x85, 0xd6, 0x5a, 0xb1, 0x7a, 0x22, 0xf8, 0x13, 0xef, 0x98, 0x20, 0x7d, 0x6d, 0x53,
    0x71, 0x55, 0xee, 0x2d, 0xed, 0x59, 0x76, 0xa2, 0x1c, 0xb4, 0x84, 0x13, 0xc9, 0xb9, 0x2e, 0x5f,
];
const SHA256_AMD_FAMILY17: [u8; 32] = [
    0xda, 0xe7, 0x46, 0x15, 0x76, 0x1b, 0x78, 0xbd, 0xf0, 0x64, 0xdf, 0xb3, 0xe1, 0x36, 0x25, 0x2d,
    0xdc, 0xc6, 0xfc, 0x72, 0x7d, 0x88, 0xf1, 0x47, 0x38, 0xd0, 0xe5, 0x80, 0x0d, 0x42, 0x7a, 0x91,
];
const SHA256_AMD_FAMILY10: [u8; 32] = [
    0x64, 0x43, 0x08, 0x0b, 0x29, 0x68, 0x47, 0x4f, 0xfb, 0xc3, 0x8a, 0xa4, 0x35, 0x6c, 0xc5, 0x6f,
    0x96, 0x64, 0x34, 0x9f, 0xa4, 0xb9, 0x17, 0xaf, 0xdb, 0x33, 0x02, 0x7d, 0x6b, 0xb5, 0x05, 0x25,
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

struct PawnIoDevice {
    handle: HANDLE,
}

unsafe impl Send for PawnIoDevice {}

impl PawnIoDevice {
    fn open() -> Option<Self> {
        let handle = unsafe {
            CreateFileW(
                w!(r"\\?\GLOBALROOT\Device\PawnIO"),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .ok()?
        };
        if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let dev = Self { handle };
        let ver = dev.query_version()?;
        if ver < MIN_PAWNIO_VERSION {
            return None;
        }
        Some(dev)
    }

    fn query_version(&self) -> Option<u32> {
        let mut ver: u32 = 0;
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_VERSION,
                None,
                0,
                Some(&mut ver as *mut u32 as *mut c_void),
                std::mem::size_of::<u32>() as u32,
                Some(&mut returned),
                None,
            )
        };
        (ok.is_ok() && returned == 4).then_some(ver)
    }

    fn load_binary(&self, binary: &[u8]) -> bool {
        if binary.is_empty() || binary.len() > 256 * 1024 {
            return false;
        }
        let mut returned: u32 = 0;
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_LOAD_BINARY,
                Some(binary.as_ptr() as *const c_void),
                binary.len() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )
            .is_ok()
        }
    }

    fn execute(&self, fn_name: &[u8], inputs: &[u64], outputs: &mut [u64]) -> bool {
        if fn_name.len() >= 32 || inputs.len() > 8 {
            return false;
        }
        let in_bytes = 32 + inputs.len() * 8;
        let mut in_buf = [0u8; 32 + 8 * 8];
        in_buf[..fn_name.len()].copy_from_slice(fn_name);
        for (i, &val) in inputs.iter().enumerate() {
            in_buf[32 + i * 8..32 + (i + 1) * 8].copy_from_slice(&val.to_ne_bytes());
        }
        let out_bytes = outputs.len() * 8;
        let out_ptr = if out_bytes > 0 {
            Some(outputs.as_mut_ptr() as *mut c_void)
        } else {
            None
        };
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_EXECUTE_FN,
                Some(in_buf.as_ptr() as *const c_void),
                in_bytes as u32,
                out_ptr,
                out_bytes as u32,
                Some(&mut returned),
                None,
            )
        };
        ok.is_ok() && returned as usize == out_bytes
    }

    fn read_msr(&self, reg: u32) -> Option<u64> {
        let mut out = [0u64; 1];
        self.execute(b"ioctl_read_msr", &[reg as u64], &mut out)
            .then_some(out[0])
    }
}

impl Drop for PawnIoDevice {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

struct RaplTracker {
    energy_unit_j: Option<f64>,
    prev_raw: Option<u32>,
    prev_ts: Option<Instant>,
}

impl RaplTracker {
    fn new(energy_unit_j: Option<f64>) -> Self {
        Self {
            energy_unit_j,
            prev_raw: None,
            prev_ts: None,
        }
    }

    fn update(&mut self, raw: u32, now: Instant) -> Option<f64> {
        let unit = self.energy_unit_j?;
        let out = match (self.prev_raw, self.prev_ts) {
            (Some(prev_r), Some(prev_t)) => {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if (0.2..=60.0).contains(&dt) {
                    let delta = raw.wrapping_sub(prev_r) as f64;
                    let watts = (delta * unit) / dt;
                    (0.0..=1500.0).contains(&watts).then_some(watts)
                } else {
                    None
                }
            }
            _ => None,
        };
        self.prev_raw = Some(raw);
        self.prev_ts = Some(now);
        out
    }
}

struct PciMutex(HANDLE);
unsafe impl Send for PciMutex {}

impl PciMutex {
    fn open_or_create() -> Option<Self> {
        const ACCESS: u32 = 0x0010_0001;
        unsafe {
            let h = OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(ACCESS), false, w!("Global\\Access_PCI"))
                .or_else(|_| CreateMutexW(None, false, w!("Global\\Access_PCI")))
                .ok()?;
            (!h.is_invalid()).then_some(Self(h))
        }
    }

    fn try_lock(&self) -> Option<PciLockGuard> {
        let wait = unsafe { WaitForSingleObject(self.0, 20) };
        (wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED).then_some(PciLockGuard(self.0))
    }
}

impl Drop for PciMutex {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct PciLockGuard(HANDLE);
impl Drop for PciLockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
        }
    }
}

enum Backend {
    Intel {
        dev: PawnIoDevice,
        tj_max: Option<f64>,
        has_pkg_therm: bool,
        has_core_therm: bool,
        rapl: RaplTracker,
    },
    AmdZen {
        dev: PawnIoDevice,
        pci_mutex: Option<PciMutex>,
        tctl_offset_c: f64,
        cached_temp: Option<(f64, Instant)>,
        rapl: RaplTracker,
    },
    AmdLegacy {
        dev: PawnIoDevice,
        use_smu_register: bool,
    },
}

pub struct PawnIoServiceReader {
    backend: Option<Backend>,
    last_attempt: Option<Instant>,
    unsupported_forever: bool,
    last_reading: Option<(Reading, Instant)>,
}

impl PawnIoServiceReader {
    pub fn new() -> Self {
        Self {
            backend: None,
            last_attempt: None,
            unsupported_forever: false,
            last_reading: None,
        }
    }

    pub fn sample(&mut self, want_temp: bool, want_power: bool) -> Option<Reading> {
        let now = Instant::now();
        if let Some((cached, ts)) = self.last_reading {
            if now.duration_since(ts) < CACHE_TTL {
                return Some(Reading {
                    temp_c: if want_temp { cached.temp_c } else { None },
                    power_w: if want_power { cached.power_w } else { None },
                });
            }
        }

        if self.backend.is_none() {
            self.try_init(now);
        }
        let backend = self.backend.as_mut()?;

        // 服务侧始终同步刷新温/功，确保 800ms 缓存对两者都完整有效
        let reading = match backend {
            Backend::Intel {
                dev,
                tj_max,
                has_pkg_therm,
                has_core_therm,
                rapl,
            } => {
                let mut r = Reading::default();
                if let Some(tj) = *tj_max {
                    if *has_pkg_therm {
                        if let Some(raw) = dev.read_msr(0x1B1) {
                            r.temp_c = decode_intel_dts(tj, raw);
                        }
                    }
                    if r.temp_c.is_none() && *has_core_therm {
                        if let Some(raw) = dev.read_msr(0x19C) {
                            r.temp_c = decode_intel_dts(tj, raw);
                        }
                    }
                }
                if let Some(raw) = dev.read_msr(0x611) {
                    r.power_w = rapl.update(raw as u32, now);
                }
                r
            }
            Backend::AmdZen {
                dev,
                pci_mutex,
                tctl_offset_c,
                cached_temp,
                rapl,
            } => {
                let mut r = Reading::default();
                let mut got_temp = None;
                let lock = pci_mutex.as_ref().and_then(|m| m.try_lock());
                if pci_mutex.is_none() || lock.is_some() {
                    let mut out = [0u64; 1];
                    if dev.execute(b"ioctl_read_smn", &[0x0005_9800], &mut out) {
                        if let Some(tctl) = decode_amd_zen_smn_temp(out[0] as u32) {
                            let tdie = tctl - *tctl_offset_c;
                            if (-20.0..=150.0).contains(&tdie) {
                                *cached_temp = Some((tdie, now));
                                got_temp = Some(tdie);
                            }
                        }
                    }
                }
                drop(lock);
                r.temp_c = got_temp.or_else(|| {
                    cached_temp
                        .filter(|(_, ts)| now.duration_since(*ts) <= Duration::from_secs(3))
                        .map(|(t, _)| t)
                });
                if let Some(raw) = dev.read_msr(0xC001_029B) {
                    r.power_w = rapl.update(raw as u32, now);
                }
                r
            }
            Backend::AmdLegacy {
                dev,
                use_smu_register,
            } => {
                let mut r = Reading::default();
                let mut out = [0u64; 1];
                let ok = if *use_smu_register {
                    dev.execute(b"ioctl_read_smu", &[0xD820_0CA4], &mut out)
                } else {
                    dev.execute(b"ioctl_read_miscctl", &[0, 0xA4], &mut out)
                };
                if ok {
                    let raw = out[0] as u32;
                    if raw != 0 && raw != u32::MAX {
                        let temp = ((raw >> 21) & 0x7FF) as f64 * 0.125;
                        if (-20.0..=150.0).contains(&temp) {
                            r.temp_c = Some(temp);
                        }
                    }
                }
                r
            }
        };

        self.last_reading = Some((reading, now));
        Some(Reading {
            temp_c: if want_temp { reading.temp_c } else { None },
            power_w: if want_power { reading.power_w } else { None },
        })
    }

    fn try_init(&mut self, now: Instant) {
        if self.unsupported_forever {
            return;
        }
        if let Some(last) = self.last_attempt {
            if now.duration_since(last) < RETRY_INTERVAL {
                return;
            }
        }
        self.last_attempt = Some(now);

        #[cfg(not(target_arch = "x86_64"))]
        {
            self.unsupported_forever = true;
            return;
        }

        #[cfg(target_arch = "x86_64")]
        {
            let id = detect_cpu_identity();
            if id.socket_count > 1 {
                self.unsupported_forever = true;
                return;
            }

            let (module_name, expected_sha) = match id.vendor {
                CpuVendor::Intel if id.family == 6 => ("IntelMSR.bin", SHA256_INTEL_MSR),
                CpuVendor::Amd if (0x17..=0x1A).contains(&id.family) => {
                    ("AMDFamily17.bin", SHA256_AMD_FAMILY17)
                }
                CpuVendor::Amd if (0x10..=0x16).contains(&id.family) => {
                    ("AMDFamily10.bin", SHA256_AMD_FAMILY10)
                }
                _ => {
                    self.unsupported_forever = true;
                    return;
                }
            };

            let Some(binary) = load_verified_module(module_name, &expected_sha) else {
                return;
            };
            let Some(dev) = PawnIoDevice::open() else {
                return;
            };
            if !dev.load_binary(&binary) {
                return;
            }

            self.backend = Some(match id.vendor {
                CpuVendor::Intel => {
                    let tj_max = dev.read_msr(0x1A2).and_then(|v| {
                        let target = ((v >> 16) & 0xFF) as f64;
                        (50.0..=125.0).contains(&target).then_some(target)
                    });
                    let energy_unit = dev
                        .read_msr(0x606)
                        .and_then(|v| intel_energy_unit_joules(id.model, v));
                    Backend::Intel {
                        dev,
                        tj_max,
                        has_pkg_therm: (id.cpuid6_eax & (1 << 6)) != 0,
                        has_core_therm: (id.cpuid6_eax & 1) != 0,
                        rapl: RaplTracker::new(energy_unit),
                    }
                }
                CpuVendor::Amd if (0x17..=0x1A).contains(&id.family) => {
                    let energy_unit = dev
                        .read_msr(0xC001_0299)
                        .and_then(amd_energy_unit_joules);
                    Backend::AmdZen {
                        dev,
                        pci_mutex: PciMutex::open_or_create(),
                        tctl_offset_c: amd_tctl_offset_from_brand(&id.brand),
                        cached_temp: None,
                        rapl: RaplTracker::new(energy_unit),
                    }
                }
                _ => Backend::AmdLegacy {
                    dev,
                    use_smu_register: id.family == 0x15 && (0x60..=0x7F).contains(&id.model),
                },
            });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CpuVendor {
    Intel,
    Amd,
    Other,
}

struct CpuIdentity {
    vendor: CpuVendor,
    family: u32,
    model: u32,
    cpuid6_eax: u32,
    brand: String,
    socket_count: usize,
}

#[cfg(target_arch = "x86_64")]
fn detect_cpu_identity() -> CpuIdentity {
    use std::arch::x86_64::__cpuid;
    let r0 = __cpuid(0);
    let mut vendor_bytes = [0u8; 12];
    vendor_bytes[0..4].copy_from_slice(&r0.ebx.to_le_bytes());
    vendor_bytes[4..8].copy_from_slice(&r0.edx.to_le_bytes());
    vendor_bytes[8..12].copy_from_slice(&r0.ecx.to_le_bytes());
    let vendor = match &vendor_bytes {
        b"GenuineIntel" => CpuVendor::Intel,
        b"AuthenticAMD" => CpuVendor::Amd,
        _ => CpuVendor::Other,
    };

    let r1 = __cpuid(1);
    let base_family = (r1.eax >> 8) & 0xF;
    let ext_family = (r1.eax >> 20) & 0xFF;
    let base_model = (r1.eax >> 4) & 0xF;
    let ext_model = (r1.eax >> 16) & 0xF;
    let family = if base_family == 0xF {
        base_family + ext_family
    } else {
        base_family
    };
    let model = if base_family == 6 || base_family == 0xF {
        (ext_model << 4) | base_model
    } else {
        base_model
    };

    let cpuid6_eax = if r0.eax >= 6 { __cpuid(6).eax } else { 0 };

    let max_ext = __cpuid(0x8000_0000).eax;
    let mut brand_bytes = [0u8; 48];
    if max_ext >= 0x8000_0004 {
        for i in 0..3u32 {
            let r = __cpuid(0x8000_0002 + i);
            let off = (i as usize) * 16;
            brand_bytes[off..off + 4].copy_from_slice(&r.eax.to_le_bytes());
            brand_bytes[off + 4..off + 8].copy_from_slice(&r.ebx.to_le_bytes());
            brand_bytes[off + 8..off + 12].copy_from_slice(&r.ecx.to_le_bytes());
            brand_bytes[off + 12..off + 16].copy_from_slice(&r.edx.to_le_bytes());
        }
    }
    let brand = String::from_utf8_lossy(&brand_bytes)
        .trim_end_matches('\0')
        .trim()
        .to_string();

    CpuIdentity {
        vendor,
        family,
        model,
        cpuid6_eax,
        brand,
        socket_count: count_physical_sockets(),
    }
}

fn count_physical_sockets() -> usize {
    let mut len: u32 = 0;
    unsafe {
        let _ = GetLogicalProcessorInformationEx(RelationProcessorPackage, None, &mut len);
    }
    if len == 0 {
        return 1;
    }
    let mut buf = vec![0u8; len as usize];
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorPackage,
            Some(buf.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX),
            &mut len,
        )
    };
    if ok.is_err() {
        return 1;
    }
    let mut count = 0usize;
    let mut offset = 0usize;
    while offset + 8 <= len as usize {
        let size = u32::from_ne_bytes(buf[offset + 4..offset + 8].try_into().unwrap_or([0; 4]))
            as usize;
        if size == 0 || offset + size > len as usize {
            break;
        }
        count += 1;
        offset += size;
    }
    count.max(1)
}

fn decode_intel_dts(tj_max: f64, msr_val: u64) -> Option<f64> {
    if (msr_val & (1u64 << 31)) == 0 {
        return None;
    }
    let delta = ((msr_val >> 16) & 0x7F) as f64;
    let temp = tj_max - delta;
    (-20.0..=125.0).contains(&temp).then_some(temp)
}

fn intel_energy_unit_joules(model: u32, rapl_unit_msr: u64) -> Option<f64> {
    let exp = ((rapl_unit_msr >> 8) & 0x1F) as u32;
    let is_silvermont_atom = matches!(model, 0x37 | 0x4A | 0x4C | 0x4D | 0x5A);
    if is_silvermont_atom {
        (exp < 32).then(|| 1e-6 * (1u64 << exp) as f64)
    } else {
        (exp > 0 && exp < 32).then(|| 1.0 / (1u64 << exp) as f64)
    }
}

fn amd_energy_unit_joules(rapl_unit_msr: u64) -> Option<f64> {
    let exp = ((rapl_unit_msr >> 8) & 0x1F) as u32;
    (exp > 0 && exp < 32).then(|| 1.0 / (1u64 << exp) as f64)
}

fn decode_amd_zen_smn_temp(raw: u32) -> Option<f64> {
    if raw == 0 || raw == u32::MAX {
        return None;
    }
    let has_range_offset = (raw & (1 << 19)) != 0 || ((raw >> 16) & 0x3) == 0x3;
    let range_offset = if has_range_offset { 49.0 } else { 0.0 };
    let tctl = (raw >> 21) as f64 * 0.125 - range_offset;
    (-20.0..=150.0).contains(&tctl).then_some(tctl)
}

fn amd_tctl_offset_from_brand(brand: &str) -> f64 {
    let b = brand.to_ascii_uppercase();
    if b.contains("THREADRIPPER 19") || b.contains("THREADRIPPER 29") {
        27.0
    } else if b.contains("RYZEN 5 1600X")
        || b.contains("RYZEN 7 1700X")
        || b.contains("RYZEN 7 1800X")
    {
        20.0
    } else if b.contains("RYZEN 7 2700X") {
        10.0
    } else {
        0.0
    }
}

fn load_verified_module(file_name: &str, expected_sha256: &[u8; 32]) -> Option<Vec<u8>> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let candidates: [PathBuf; 3] = [
        exe_dir.join("pawnio").join(file_name),
        exe_dir.join("resources").join("pawnio").join(file_name),
        Path::new(file_name).to_path_buf(),
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if sha256(&bytes) == *expected_sha256 {
                return Some(bytes);
            }
        }
    }
    None
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
