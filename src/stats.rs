//! Reads CPU, memory and GPU use straight from Windows. No helper process and no vendor library.
//!
//! GPU numbers come from the graphics kernel's own counters, so they work for any brand.

use std::mem::{size_of, zeroed};
use std::time::Instant;
use windows_sys::Wdk::Graphics::Direct3D::*;
use windows_sys::Win32::Foundation::{FILETIME, LUID};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Debug, Default)]
pub struct GpuUse {
    pub name: String,
    /// Who made the chip. Empty if its name doesn't tell.
    pub maker: &'static str,
    /// Percent use of the busiest engine, which is what Task Manager shows.
    pub load: f32,
    /// Bytes of the card's own memory. The total is 0 for graphics that share the RAM.
    pub memory_used: u64,
    pub memory_total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub cpu: f32,
    pub ram_used: u64,
    pub ram_total: u64,
    /// The card with the most memory of its own comes first.
    pub gpus: Vec<GpuUse>,
}

struct Gpu {
    luid: LUID,
    info: GpuUse,
    /// Running time of each engine at the last reading, in units of 100 ns.
    engines: Vec<i64>,
    read_at: Instant,
    segments: Vec<u32>,
}

pub struct Sampler {
    cpu: Option<(u64, u64)>,
    gpus: Vec<Gpu>,
    looked_for_gpus: Instant,
}

/// Graphics that reserve less than this really live in the shared RAM.
const OWN_MEMORY: u64 = 512 << 20;

impl Default for Sampler {
    fn default() -> Self {
        Sampler { cpu: cpu_times(), gpus: find_gpus(), looked_for_gpus: Instant::now() }
    }
}

impl Sampler {
    /// Use since the previous call.
    pub fn read(&mut self) -> Sample {
        let mut sample = Sample::default();

        let times = cpu_times();
        if let (Some((idle, total)), Some((old_idle, old_total))) = (times, self.cpu) {
            let span = total.saturating_sub(old_total);
            if span > 0 {
                let resting = idle.saturating_sub(old_idle) as f32 / span as f32;
                sample.cpu = ((1.0 - resting) * 100.0).clamp(0.0, 100.0);
            }
        }
        self.cpu = times;

        unsafe {
            let mut memory: MEMORYSTATUSEX = zeroed();
            memory.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut memory) != 0 {
                sample.ram_total = memory.ullTotalPhys;
                sample.ram_used = memory.ullTotalPhys - memory.ullAvailPhys;
            }
        }

        // A driver update or restart gives the card a new identity.
        let healthy = self.gpus.iter_mut().fold(true, |ok, gpu| gpu.read() && ok);
        if (!healthy || self.gpus.is_empty()) && self.looked_for_gpus.elapsed().as_secs() >= 10 {
            self.gpus = find_gpus();
            self.looked_for_gpus = Instant::now();
        }
        sample.gpus = self.gpus.iter().map(|gpu| gpu.info.clone()).collect();
        sample
    }
}

/// Idle and total processor time since the start of Windows.
fn cpu_times() -> Option<(u64, u64)> {
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    unsafe {
        let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = zeroed();
        // Kernel time includes the idle time.
        (GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0).then(|| (ticks(idle), ticks(kernel) + ticks(user)))
    }
}

pub fn cpu_name() -> String {
    let mut text = [0u16; 128];
    let mut bytes = size_of::<[u16; 128]>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows_sys::core::w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            windows_sys::core::w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result == 0 {
        tidy(&text)
    } else {
        String::new()
    }
}

/// Drops the trademark signs and the maker's prefix from a product name.
fn tidy(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    let mut name = String::from_utf16_lossy(&text[..end]);
    for noise in ["(R)", "(TM)", "NVIDIA GeForce ", " CPU"] {
        name = name.replace(noise, "");
    }
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The maker as a short title, from a graphics driver's full product name.
fn maker(text: &[u16]) -> &'static str {
    let name = String::from_utf16_lossy(text);
    let known = [("NVIDIA", "NVIDIA"), ("Intel", "Intel"), ("AMD", "AMD"), ("Radeon", "AMD"), ("Qualcomm", "Qualcomm")];
    known.into_iter().find(|(word, _)| name.contains(word)).map_or("", |(_, maker)| maker)
}

fn ask(luid: LUID, kind: i32, index: u32) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    unsafe {
        let mut query: D3DKMT_QUERYSTATISTICS = zeroed();
        query.Type = kind;
        query.AdapterLuid = luid;
        // Nodes and segments keep their index in the same place.
        query.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: index };
        // Windows writes the answer into the same structure, whatever the binding says.
        (D3DKMTQueryStatistics(&raw mut query) >= 0).then_some(query.QueryResult)
    }
}

impl Gpu {
    fn new(luid: LUID, name: String, maker: &'static str) -> Option<Gpu> {
        let adapter = unsafe { ask(luid, D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?.AdapterInformation };
        let mut gpu = Gpu {
            luid,
            info: GpuUse { name, maker, ..GpuUse::default() },
            engines: vec![0; adapter.NodeCount.min(256) as usize],
            read_at: Instant::now(),
            segments: Vec::new(),
        };
        for index in 0..adapter.NbSegments.min(64) {
            let Some(result) = ask(luid, D3DKMT_QUERYSTATISTICS_SEGMENT, index) else { continue };
            let segment = unsafe { result.SegmentInformation };
            if segment.Aperture == 0 {
                gpu.segments.push(index);
                gpu.info.memory_total += segment.CommitLimit;
            }
        }
        if gpu.info.memory_total < OWN_MEMORY {
            gpu.info.memory_total = 0;
            gpu.segments.clear();
        }
        gpu.read();
        gpu.info.load = 0.0;
        Some(gpu)
    }

    fn read(&mut self) -> bool {
        let span = self.read_at.elapsed().as_nanos() as f32 / 100.0;
        self.read_at = Instant::now();
        let mut ok = true;
        let mut busiest = 0.0f32;
        for (index, last) in self.engines.iter_mut().enumerate() {
            match ask(self.luid, D3DKMT_QUERYSTATISTICS_NODE, index as u32) {
                Some(result) => {
                    let ran = unsafe { result.NodeInformation.GlobalInformation.RunningTime };
                    busiest = busiest.max((ran - *last) as f32 / span.max(1.0));
                    *last = ran;
                }
                None => ok = false,
            }
        }
        self.info.load = (busiest * 100.0).clamp(0.0, 100.0);
        let resident = |index: &u32| {
            ask(self.luid, D3DKMT_QUERYSTATISTICS_SEGMENT, *index)
                .map_or(0, |result| unsafe { result.SegmentInformation.BytesResident })
        };
        self.info.memory_used = self.segments.iter().map(resident).sum();
        ok
    }
}

fn find_gpus() -> Vec<Gpu> {
    let mut found: Vec<Gpu> = Vec::new();
    unsafe {
        let mut adapters: [D3DKMT_ADAPTERINFO; 16] = zeroed();
        let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: 16, pAdapters: adapters.as_mut_ptr() };
        if D3DKMTEnumAdapters2(&mut list) < 0 {
            return found;
        }
        for adapter in &adapters[..list.NumAdapters.min(16) as usize] {
            let mut flags = 0u32;
            let typed = adapter_info(adapter.hAdapter, KMTQAITYPE_ADAPTERTYPE, &mut flags);
            let mut driver: D3DKMT_DRIVER_DESCRIPTION = zeroed();
            let named = adapter_info(adapter.hAdapter, KMTQAITYPE_DRIVER_DESCRIPTION, &mut driver);
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: adapter.hAdapter });
            // Bit 0: can render. Bit 2: made of software.
            if !typed || flags & 0b101 != 0b001 {
                continue;
            }
            let (name, maker) = if named {
                (tidy(&driver.DriverDescription), maker(&driver.DriverDescription))
            } else {
                (String::new(), "")
            };
            found.extend(Gpu::new(adapter.AdapterLuid, name, maker));
        }
    }
    found.sort_by_key(|gpu| std::cmp::Reverse(gpu.info.memory_total));
    found
}

unsafe fn adapter_info<T>(adapter: u32, kind: i32, out: &mut T) -> bool {
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: (out as *mut T).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    D3DKMTQueryAdapterInfo(&mut query) >= 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_are_plausible() {
        let mut sampler = Sampler::default();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let sample = sampler.read();
        assert!((0.0..=100.0).contains(&sample.cpu));
        assert!(sample.ram_used > 0 && sample.ram_used < sample.ram_total);
        for gpu in sample.gpus {
            assert!((0.0..=100.0).contains(&gpu.load) && gpu.memory_used <= gpu.memory_total, "{gpu:?}");
        }
    }

    #[test]
    fn names_lose_their_noise() {
        let wide: Vec<u16> = "Example(R) Core(TM) 5 CPU\0junk".encode_utf16().collect();
        assert_eq!(tidy(&wide), "Example Core 5");
    }

    #[test]
    fn makers_are_read_from_product_names() {
        let of = |name: &str| maker(&name.encode_utf16().collect::<Vec<u16>>());
        assert_eq!(of("NVIDIA GeForce RTX 4060 Laptop GPU"), "NVIDIA");
        assert_eq!(of("Intel(R) UHD Graphics"), "Intel");
        assert_eq!(of("Radeon RX 7600"), "AMD");
        assert_eq!(of("Some Display"), "");
    }
}
