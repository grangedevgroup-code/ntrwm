//! Reads what the system monitor shows from the files of the kernel.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use smithay::reexports::calloop::channel::Sender;

use crate::services::ServiceEvent;

/// Time between two samples.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// Samples kept for each graph, one minute at one sample a second.
pub const HISTORY_LENGTH: usize = 60;
const BYTES_PER_KIB: u64 = 1024;
const KHZ_PER_MHZ: u64 = 1000;
const MILLIDEGREES_PER_DEGREE: f32 = 1000.0;
const PERCENT: f32 = 100.0;
const TOP_PROCESS_COUNT: usize = 5;
const MAX_DISKS: usize = 4;
/// Sensor names that report the processor temperature, the best first.
const CPU_SENSORS: [&str; 5] = ["k10temp", "coretemp", "zenpower", "cpu_thermal", "acpitz"];
/// File systems on real disks that the monitor lists.
const DISK_FILE_SYSTEMS: [&str; 9] = ["ext4", "ext3", "btrfs", "xfs", "f2fs", "vfat", "exfat", "ntfs3", "bcachefs"];
/// Places where distributions keep the list of PCI device names.
const PCI_ID_FILES: [&str; 2] = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"];
/// Field of the process stat line that holds user time, counted after the closing parenthesis.
const USER_TIME_FIELD: usize = 11;
/// Field of the process stat line that holds the kernel flags, counted after the closing parenthesis.
const FLAGS_FIELD: usize = 6;
/// Kernel flag of threads that belong to the kernel itself, which Task Manager does not list.
const KERNEL_THREAD_FLAG: u64 = 0x0020_0000;
/// An address from the documentation range that a UDP connect routes without sending a packet.
const ROUTE_PROBE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9);
/// File of a hardware sensor that holds its first temperature in thousandths of a degree.
const TEMPERATURE_FILE: &str = "temp1_input";

/// What does not change while the monitor is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemIdentity {
    pub distribution: String,
    /// Name of the distribution logo in the icon theme.
    pub logo: String,
    pub kernel: String,
    pub host: String,
    pub user: String,
    pub cpu_model: String,
    pub gpu: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub used: u64,
    pub total: u64,
}

impl Usage {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.used as f32 / self.total as f32
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub mount: String,
    pub space: Usage,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkLink {
    pub interface: String,
    pub address: Option<IpAddr>,
    pub received_per_second: u64,
    pub sent_per_second: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessUse {
    pub name: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
}

/// One reading of everything the monitor shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemSample {
    pub identity: SystemIdentity,
    pub uptime: Duration,
    pub cpu_percent: f32,
    pub core_percents: Vec<f32>,
    pub cpu_history: Vec<f32>,
    pub cpu_mhz: Option<u64>,
    pub cpu_celsius: Option<f32>,
    pub memory: Usage,
    pub swap: Usage,
    pub gpu_percent: Option<f32>,
    pub gpu_memory: Option<Usage>,
    pub gpu_celsius: Option<f32>,
    pub disks: Vec<Disk>,
    pub network: Option<NetworkLink>,
    pub received_history: Vec<u64>,
    pub sent_history: Vec<u64>,
    pub load: [f32; 3],
    pub process_count: usize,
    pub top_processes: Vec<ProcessUse>,
}

/// Processor time counters of one line of the stat file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CpuTimes {
    busy: u64,
    total: u64,
}

impl CpuTimes {
    fn percent_since(self, before: CpuTimes) -> f32 {
        let total = self.total.saturating_sub(before.total);
        if total == 0 {
            return 0.0;
        }
        self.busy.saturating_sub(before.busy) as f32 / total as f32 * PERCENT
    }
}

/// Byte counters of the default interface at one moment.
struct NetworkCounters {
    interface: String,
    received: u64,
    sent: u64,
    time: Instant,
}

/// Keeps the counters of the last sample, so the next one can tell how fast they grew.
struct Sampler {
    identity: SystemIdentity,
    cpus: Vec<CpuTimes>,
    network: Option<NetworkCounters>,
    processes: HashMap<u32, u64>,
    cpu_history: VecDeque<f32>,
    received_history: VecDeque<u64>,
    sent_history: VecDeque<u64>,
    gpu_folder: Option<PathBuf>,
    /// Temperature file of the processor, found once.
    cpu_sensor: Option<PathBuf>,
    /// Temperature file of the graphics card, found once.
    gpu_sensor: Option<PathBuf>,
}

/// Sends a sample every second until the sending end of the stop channel is dropped.
pub fn run(stop: &Receiver<()>, events: &Sender<ServiceEvent>) {
    let mut sampler = Sampler::new();
    loop {
        if events.send(ServiceEvent::System(Box::new(sampler.sample()))).is_err() {
            return;
        }
        match stop.recv_timeout(SAMPLE_INTERVAL) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl Sampler {
    fn new() -> Self {
        let gpu_folder = gpu_device_folder();
        Self {
            identity: read_identity(gpu_folder.as_deref()),
            cpu_sensor: sensor_file(&CPU_SENSORS),
            gpu_sensor: gpu_folder.as_deref().and_then(device_sensor_file),
            gpu_folder,
            cpus: Vec::new(),
            network: None,
            processes: HashMap::new(),
            cpu_history: VecDeque::with_capacity(HISTORY_LENGTH),
            received_history: VecDeque::with_capacity(HISTORY_LENGTH),
            sent_history: VecDeque::with_capacity(HISTORY_LENGTH),
        }
    }

    fn sample(&mut self) -> SystemSample {
        let cpus = parse_cpu_times(&read("/proc/stat"));
        let percents: Vec<f32> = if self.cpus.len() == cpus.len() {
            cpus.iter()
                .zip(&self.cpus)
                .map(|(now, before)| now.percent_since(*before))
                .collect()
        } else {
            vec![0.0; cpus.len()]
        };
        let elapsed_ticks = match (cpus.first(), self.cpus.first()) {
            (Some(now), Some(before)) => now.total.saturating_sub(before.total),
            _ => 0,
        };
        self.cpus = cpus;
        let cpu_percent = percents.first().copied().unwrap_or_default();
        push_limited(&mut self.cpu_history, cpu_percent);
        let (memory, swap) = parse_memory(&read("/proc/meminfo"));
        let network = self.sample_network();
        let (received, sent) = network
            .as_ref()
            .map_or((0, 0), |link| (link.received_per_second, link.sent_per_second));
        push_limited(&mut self.received_history, received);
        push_limited(&mut self.sent_history, sent);
        let (load, process_count) = parse_load(&read("/proc/loadavg"));
        let gpu_number = |name: &str| self.gpu_folder.as_ref().and_then(|folder| read_number(&folder.join(name)));
        let gpu_memory = gpu_number("mem_info_vram_used").zip(gpu_number("mem_info_vram_total"));
        SystemSample {
            identity: self.identity.clone(),
            uptime: parse_uptime(&read("/proc/uptime")),
            cpu_percent,
            core_percents: percents.into_iter().skip(1).collect(),
            cpu_history: self.cpu_history.iter().copied().collect(),
            cpu_mhz: average_cpu_mhz(),
            cpu_celsius: self.cpu_sensor.as_deref().and_then(celsius_from),
            memory,
            swap,
            gpu_percent: gpu_number("gpu_busy_percent").map(|percent| percent as f32),
            gpu_memory: gpu_memory.map(|(used, total)| Usage { used, total }),
            gpu_celsius: self.gpu_sensor.as_deref().and_then(celsius_from),
            disks: read_disks(),
            network,
            received_history: self.received_history.iter().copied().collect(),
            sent_history: self.sent_history.iter().copied().collect(),
            load,
            process_count,
            top_processes: self.sample_processes(elapsed_ticks),
        }
    }

    fn sample_network(&mut self) -> Option<NetworkLink> {
        let interface = default_interface(&read("/proc/net/route"))?;
        let (received, sent) = interface_bytes(&read("/proc/net/dev"), &interface)?;
        let now = Instant::now();
        let rate = |now_bytes: u64, before_bytes: u64, seconds: f64| (now_bytes.saturating_sub(before_bytes) as f64 / seconds) as u64;
        let rates = match &self.network {
            Some(before) if before.interface == interface => {
                let seconds = now.duration_since(before.time).as_secs_f64().max(f64::EPSILON);
                (rate(received, before.received, seconds), rate(sent, before.sent, seconds))
            }
            _ => (0, 0),
        };
        self.network = Some(NetworkCounters {
            interface: interface.clone(),
            received,
            sent,
            time: now,
        });
        Some(NetworkLink {
            address: default_route_address(),
            interface,
            received_per_second: rates.0,
            sent_per_second: rates.1,
        })
    }

    /// Returns the programs that used the most processor time since the last sample.
    fn sample_processes(&mut self, elapsed_ticks: u64) -> Vec<ProcessUse> {
        let page_bytes = rustix::param::page_size() as u64;
        let mut seen = HashMap::new();
        let mut busy = Vec::new();
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
                continue;
            };
            let Some(process) = parse_process_stat(&read(entry.path().join("stat"))).filter(|process| !process.is_kernel_thread) else {
                continue;
            };
            seen.insert(pid, process.ticks);
            if let Some(before) = self.processes.get(&pid) {
                busy.push((process.ticks.saturating_sub(*before), process.ticks, pid, process.name));
            }
        }
        self.processes = seen;
        busy.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        busy.truncate(TOP_PROCESS_COUNT);
        busy.into_iter()
            .map(|(recent_ticks, _, pid, name)| ProcessUse {
                name,
                cpu_percent: recent_ticks as f32 / elapsed_ticks.max(1) as f32 * PERCENT,
                memory_bytes: resident_pages(pid) * page_bytes,
            })
            .collect()
    }
}

/// Returns the memory pages a process holds in RAM.
fn resident_pages(pid: u32) -> u64 {
    let statm = read(format!("/proc/{pid}/statm"));
    statm
        .split_whitespace()
        .nth(1)
        .and_then(|pages| pages.parse().ok())
        .unwrap_or_default()
}

fn push_limited<T>(history: &mut VecDeque<T>, value: T) {
    if history.len() == HISTORY_LENGTH {
        history.pop_front();
    }
    history.push_back(value);
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn read_number(path: &Path) -> Option<u64> {
    read(path).trim().parse().ok()
}

fn read_identity(gpu_folder: Option<&Path>) -> SystemIdentity {
    let release = read("/etc/os-release");
    let field = |name: &str| os_release_field(&release, name);
    let cpu_info = read("/proc/cpuinfo");
    let cpu_model = cpu_info
        .lines()
        .find_map(|line| {
            line.strip_prefix("model name")
                .and_then(|rest| rest.split_once(':'))
                .map(|(_, model)| model)
        })
        .map_or_else(String::new, |model| tidy_cpu_model(model.trim()));
    SystemIdentity {
        distribution: field("PRETTY_NAME").or_else(|| field("NAME")).unwrap_or_else(|| "Linux".to_owned()),
        logo: field("LOGO").unwrap_or_else(|| "distributor-logo".to_owned()),
        kernel: read("/proc/sys/kernel/osrelease").trim().to_owned(),
        host: read("/proc/sys/kernel/hostname").trim().to_owned(),
        user: std::env::var("USER").unwrap_or_default(),
        cpu_model,
        gpu: gpu_folder.and_then(gpu_name),
    }
}

/// Returns a value of the os-release file without its quotes.
fn os_release_field(release: &str, name: &str) -> Option<String> {
    let value = release.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='))?;
    let value = value.trim().trim_matches('"').trim_matches('\'');
    (!value.is_empty()).then(|| value.to_owned())
}

/// Drops the trademark marks and repeated spaces that processor names carry.
fn tidy_cpu_model(model: &str) -> String {
    let cleaned = model.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the total line first and then one line for each processor.
fn parse_cpu_times(stat: &str) -> Vec<CpuTimes> {
    const IDLE_FIELDS: [usize; 2] = [3, 4];
    const COUNTED_FIELDS: usize = 8;
    stat.lines()
        .take_while(|line| line.starts_with("cpu"))
        .map(|line| {
            let values: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .take(COUNTED_FIELDS)
                .filter_map(|value| value.parse().ok())
                .collect();
            let total: u64 = values.iter().sum();
            let idle: u64 = IDLE_FIELDS.iter().filter_map(|index| values.get(*index)).sum();
            CpuTimes {
                busy: total.saturating_sub(idle),
                total,
            }
        })
        .collect()
}

/// Returns memory in use and swap in use, both in bytes.
fn parse_memory(meminfo: &str) -> (Usage, Usage) {
    let value = |name: &str| {
        let kib = meminfo
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok());
        kib.unwrap_or_default() * BYTES_PER_KIB
    };
    let memory = Usage {
        used: value("MemTotal").saturating_sub(value("MemAvailable")),
        total: value("MemTotal"),
    };
    let swap = Usage {
        used: value("SwapTotal").saturating_sub(value("SwapFree")),
        total: value("SwapTotal"),
    };
    (memory, swap)
}

fn parse_uptime(uptime: &str) -> Duration {
    let seconds = uptime.split_whitespace().next().and_then(|value| value.parse::<f64>().ok());
    Duration::from_secs_f64(seconds.unwrap_or_default().max(0.0))
}

/// Returns the load averages and the number of processes.
fn parse_load(loadavg: &str) -> ([f32; 3], usize) {
    const PROCESSES_FIELD: usize = 3;
    let fields: Vec<&str> = loadavg.split_whitespace().collect();
    let average = |index: usize| fields.get(index).and_then(|value| value.parse().ok()).unwrap_or_default();
    let processes = fields
        .get(PROCESSES_FIELD)
        .and_then(|value| value.split_once('/'))
        .and_then(|(_, total)| total.parse().ok());
    ([average(0), average(1), average(2)], processes.unwrap_or_default())
}

/// The parts of a process stat line the monitor uses.
#[derive(Debug, PartialEq)]
struct ProcessStat {
    name: String,
    /// Processor time in clock ticks, in user and kernel mode together.
    ticks: u64,
    is_kernel_thread: bool,
}

/// Reads a process stat line, whose name may itself hold spaces and parentheses.
fn parse_process_stat(stat: &str) -> Option<ProcessStat> {
    let (_, rest) = stat.split_once(" (")?;
    let (name, fields) = rest.rsplit_once(") ")?;
    let values: Vec<&str> = fields.split_whitespace().collect();
    let number = |index: usize| values.get(index)?.parse::<u64>().ok();
    Some(ProcessStat {
        name: name.to_owned(),
        ticks: number(USER_TIME_FIELD)? + number(USER_TIME_FIELD + 1)?,
        is_kernel_thread: number(FLAGS_FIELD)? & KERNEL_THREAD_FLAG != 0,
    })
}

/// Returns the interface that carries the default route.
fn default_interface(routes: &str) -> Option<String> {
    const ANY_DESTINATION: &str = "00000000";
    routes.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let interface = fields.next()?;
        (fields.next()? == ANY_DESTINATION).then(|| interface.to_owned())
    })
}

/// Returns the bytes an interface received and sent since it came up.
fn interface_bytes(dev: &str, interface: &str) -> Option<(u64, u64)> {
    const SENT_FIELD: usize = 8;
    let line = dev
        .lines()
        .find_map(|line| line.trim_start().strip_prefix(interface)?.strip_prefix(':'))?;
    let fields: Vec<u64> = line.split_whitespace().filter_map(|value| value.parse().ok()).collect();
    Some((*fields.first()?, *fields.get(SENT_FIELD)?))
}

/// Returns the address the default route sends from, which a UDP connect finds without sending anything.
fn default_route_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(ROUTE_PROBE).ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_unspecified()).then_some(address)
}

fn average_cpu_mhz() -> Option<u64> {
    let entries = fs::read_dir("/sys/devices/system/cpu").ok()?;
    let is_processor = |name: &str| name.strip_prefix("cpu").is_some_and(|rest| rest.parse::<u32>().is_ok());
    let speeds: Vec<u64> = entries
        .flatten()
        .filter(|entry| is_processor(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| read_number(&entry.path().join("cpufreq/scaling_cur_freq")))
        .collect();
    (!speeds.is_empty()).then(|| speeds.iter().sum::<u64>() / speeds.len() as u64 / KHZ_PER_MHZ)
}

fn celsius_from(path: &Path) -> Option<f32> {
    read_number(path).map(|millidegrees| millidegrees as f32 / MILLIDEGREES_PER_DEGREE)
}

/// Returns the temperature file of the first sensor with one of the names.
fn sensor_file(names: &[&str]) -> Option<PathBuf> {
    let sensors: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon").ok()?.flatten().map(|entry| entry.path()).collect();
    names.iter().find_map(|wanted| {
        let sensor = sensors.iter().find(|sensor| read(sensor.join("name")).trim() == *wanted)?;
        let file = sensor.join(TEMPERATURE_FILE);
        file.exists().then_some(file)
    })
}

/// Returns the temperature file a graphics card reports about itself.
fn device_sensor_file(device: &Path) -> Option<PathBuf> {
    let sensor = fs::read_dir(device.join("hwmon")).ok()?.flatten().next()?.path();
    let file = sensor.join(TEMPERATURE_FILE);
    file.exists().then_some(file)
}

/// Returns the device folder of the first graphics card.
fn gpu_device_folder() -> Option<PathBuf> {
    let is_card = |name: &str| name.strip_prefix("card").is_some_and(|rest| rest.parse::<u32>().is_ok());
    let mut cards: Vec<PathBuf> = fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter(|entry| is_card(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path().join("device"))
        .collect();
    cards.sort();
    cards.into_iter().next()
}

/// Returns the maker and model of a graphics card.
fn gpu_name(device: &Path) -> Option<String> {
    const VENDORS: [(&str, &str); 4] = [("0x10de", "NVIDIA"), ("0x1002", "AMD"), ("0x8086", "Intel"), ("0x1af4", "Virtual")];
    let vendor_id = read(device.join("vendor"));
    let vendor = VENDORS.iter().find(|(id, _)| *id == vendor_id.trim()).map(|(_, name)| *name)?;
    let model = PCI_ID_FILES
        .iter()
        .find_map(|file| fs::read_to_string(file).ok())
        .and_then(|ids| pci_device_name(&ids, &vendor_id, &read(device.join("device"))));
    if let Some(model) = model {
        return Some(format!("{vendor} {model}"));
    }
    let driver = read(device.join("uevent"))
        .lines()
        .find_map(|line| line.strip_prefix("DRIVER=").map(str::to_owned));
    Some(match driver {
        Some(driver) => format!("{vendor} graphics ({driver})"),
        None => format!("{vendor} graphics"),
    })
}

/// Returns the marketing name of a device from the PCI ID list, such as GeForce GTX 950.
fn pci_device_name(ids: &str, vendor_id: &str, device_id: &str) -> Option<String> {
    let vendor = vendor_id.trim().trim_start_matches("0x");
    let device = device_id.trim().trim_start_matches("0x");
    let mut lines = ids.lines().skip_while(|line| !line.starts_with(&format!("{vendor}  ")));
    lines.next()?;
    let name = lines
        .take_while(|line| line.starts_with('\t') || line.starts_with('#'))
        .find_map(|line| line.strip_prefix('\t')?.strip_prefix(device)?.strip_prefix("  "))?;
    let marketing = name
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(inside, _)| inside);
    Some(marketing.unwrap_or(name).trim().to_owned())
}

/// Returns the disks mounted from real devices, one entry for each device.
fn read_disks() -> Vec<Disk> {
    let mut seen_devices = Vec::new();
    let mut disks = Vec::new();
    for line in read("/proc/mounts").lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [device, mount, file_system, ..] = fields[..] else {
            continue;
        };
        let is_real = device.starts_with("/dev/") && !device.starts_with("/dev/loop") && DISK_FILE_SYSTEMS.contains(&file_system);
        if !is_real || seen_devices.contains(&device) || disks.len() == MAX_DISKS {
            continue;
        }
        let mount = mount.replace("\\040", " ");
        let Ok(stats) = rustix::fs::statvfs(mount.as_str()) else {
            continue;
        };
        seen_devices.push(device);
        let block_bytes = stats.f_frsize;
        disks.push(Disk {
            space: Usage {
                used: stats.f_blocks.saturating_sub(stats.f_bfree) * block_bytes,
                total: stats.f_blocks * block_bytes,
            },
            mount,
        });
    }
    disks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_use_comes_from_the_growth_of_the_counters() {
        let before = parse_cpu_times("cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\nintr 1");
        let after = parse_cpu_times("cpu  150 0 150 900 0 0 0 0 0 0\ncpu0 100 0 50 450 0 0 0 0 0 0\nintr 1");
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].percent_since(before[0]), 50.0);
        assert_eq!(after[1].percent_since(before[1]), 50.0);
    }

    #[test]
    fn memory_in_use_leaves_out_what_is_available() {
        let meminfo = "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nSwapTotal: 200 kB\nSwapFree: 150 kB\n";
        let (memory, swap) = parse_memory(meminfo);
        assert_eq!(
            memory,
            Usage {
                used: 600 * 1024,
                total: 1000 * 1024
            }
        );
        assert_eq!(
            swap,
            Usage {
                used: 50 * 1024,
                total: 200 * 1024
            }
        );
    }

    #[test]
    fn process_names_may_hold_spaces_and_parentheses() {
        let stat = "42 (Web Content (x)) S 1 42 42 0 -1 4194560 100 0 0 0 30 12 0 0 20 0 1 0 100 0 0";
        let expected = ProcessStat {
            name: "Web Content (x)".to_owned(),
            ticks: 42,
            is_kernel_thread: false,
        };
        assert_eq!(parse_process_stat(stat), Some(expected));
    }

    #[test]
    fn kernel_threads_are_marked() {
        let stat = "7 (kworker/u16:19-btrfs-endio) I 2 0 0 0 -1 69238880 0 0 0 0 5 9 0 0 20 0 1 0 30 0 0";
        assert!(parse_process_stat(stat).is_some_and(|process| process.is_kernel_thread && process.ticks == 14));
    }

    #[test]
    fn the_default_route_names_the_interface() {
        let routes = "Iface\tDestination\tGateway\nwlan0\t0001A8C0\t00000000\nwlan0\t00000000\t0101A8C0\n";
        assert_eq!(default_interface(routes).as_deref(), Some("wlan0"));
        let dev = "Inter-|   Receive\n face |bytes\n  wlan0: 5000 10 0 0 0 0 0 0 7000 9 0 0 0 0 0 0\n";
        assert_eq!(interface_bytes(dev, "wlan0"), Some((5000, 7000)));
    }

    #[test]
    fn release_and_load_fields_are_read() {
        let release = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nLOGO=archlinux-logo\n";
        assert_eq!(os_release_field(release, "LOGO").as_deref(), Some("archlinux-logo"));
        assert_eq!(os_release_field(release, "NAME").as_deref(), Some("Arch Linux"));
        assert_eq!(parse_load("0.52 0.40 0.31 2/523 999"), ([0.52, 0.40, 0.31], 523));
        assert_eq!(
            tidy_cpu_model("Intel(R) Core(TM) i5-8250U  CPU @ 1.60GHz"),
            "Intel Core i5-8250U CPU @ 1.60GHz"
        );
    }

    #[test]
    fn graphics_cards_get_their_marketing_name() {
        let ids = "10de  NVIDIA Corporation\n\t1401  GM206 [GeForce GTX 960]\n\t1402  GM206 [GeForce GTX 950]\n\t\t1043 8520  Strix\n10df  Emulex\n\t1402  Other\n";
        assert_eq!(pci_device_name(ids, "0x10de", "0x1402\n").as_deref(), Some("GeForce GTX 950"));
        assert_eq!(pci_device_name(ids, "0x10df", "0x1402").as_deref(), Some("Other"));
        assert_eq!(pci_device_name(ids, "0x10de", "0x9999"), None);
    }
}
