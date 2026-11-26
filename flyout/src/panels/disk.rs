//! Disk flyout: per-volume usage, read/write throughput graph, per-disk
//! activity, top I/O processes (port of scripts/flyout/panel_disk.py).
//! psutil.disk_partitions/disk_usage/disk_io_counters are replaced by
//! /proc/self/mounts + /proc/filesystems, statvfs and /proc/diskstats.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::data::{Procs, fmt_bytes, fmt_bytes_short, read};
use crate::widgets::{Col, Graph, GraphOpts, MeterRow, Ramp, TBox, Table, label};

pub const SPEC: Spec = Spec { name: "disk", width: Some(720), refresh_ms: 1000, ..Spec::DEFAULT };

/// One mounted filesystem.
#[derive(Debug, Clone, PartialEq)]
pub struct Mount {
    pub device: String,
    pub mountpoint: String,
    pub fstype: String,
}

/// Cumulative counters of one /proc/diskstats line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiskIo {
    pub read_bytes: u64,
    pub write_bytes: u64,
    /// io_ticks: ms spent doing I/O.
    pub busy_ms: u64,
}

/// Filesystem types psutil.disk_partitions(all=False) accepts: the
/// non-"nodev" lines of /proc/filesystems, plus zfs.
pub fn parse_filesystems(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for line in text.lines() {
        let line = line.trim();
        match line.strip_prefix("nodev") {
            None if !line.is_empty() => {
                out.insert(line.to_string());
            }
            Some(rest) if rest.trim() == "zfs" => {
                out.insert("zfs".to_string());
            }
            _ => {}
        }
    }
    out
}

/// getmntent unescaping: "\040" -> ' ', "\011" -> '\t', "\134" -> '\\', ...
fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = b
            .get(i + 1..i + 4)
            .filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)))
            .map(|d| d.iter().fold(0u16, |acc, c| acc * 8 + u16::from(c - b'0')))
            .and_then(|v| u8::try_from(v).ok());
        if let Some(c) = code {
            out.push(c);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// /proc/self/mounts (or /etc/mtab) lines, in order. Device "none" becomes "".
pub fn parse_mounts(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let mut it = line.split_ascii_whitespace();
            let (device, mountpoint, fstype) = (it.next()?, it.next()?, it.next()?);
            let device = if device == "none" { String::new() } else { unescape_octal(device) };
            Some(Mount { device, mountpoint: unescape_octal(mountpoint), fstype: unescape_octal(fstype) })
        })
        .collect()
}

const SKIP_FS: [&str; 8] = ["tmpfs", "devtmpfs", "squashfs", "overlay", "proc", "sysfs", "efivarfs", "ramfs"];

/// One entry per block device (btrfs subvolumes share a device): shortest
/// mountpoint wins, the first one on ties. Sorted by mountpoint.
pub fn volumes(mounts: Vec<Mount>, fstypes: &HashSet<String>) -> Vec<Mount> {
    let mut best: Vec<Mount> = Vec::new();
    for p in mounts {
        // psutil.disk_partitions(all=False)
        if p.device.is_empty() || !fstypes.contains(&p.fstype) {
            continue;
        }
        if SKIP_FS.contains(&p.fstype.as_str()) || !p.device.starts_with("/dev/") || p.device.contains("/loop") {
            continue;
        }
        match best.iter_mut().find(|b| b.device == p.device) {
            Some(b) if p.mountpoint.chars().count() < b.mountpoint.chars().count() => *b = p,
            Some(_) => {}
            None => best.push(p),
        }
    }
    best.sort_by(|a, b| a.mountpoint.cmp(&b.mountpoint));
    best
}

const SECTOR: u64 = 512;

/// /proc/diskstats in file order, with psutil's line-length rules.
pub fn parse_diskstats(text: &str) -> Vec<(String, DiskIo)> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_ascii_whitespace().collect();
            let n = |i: usize| f[i].parse::<u64>().ok();
            let (name, rd, wr, busy) = match f.len() {
                15 => (f[3], n(5)?, n(9)?, n(12)?),
                14 | 18.. => (f[2], n(5)?, n(9)?, n(12)?),
                7 => (f[2], n(4)?, n(6)?, 0),
                _ => return None,
            };
            Some((name.to_string(), DiskIo { read_bytes: rd * SECTOR, write_bytes: wr * SECTOR, busy_ms: busy }))
        })
        .collect()
}

/// % of `dt` seconds the disk was busy, from io_ticks (ms), capped at 100.
pub fn busy_percent(prev_ms: u64, cur_ms: u64, dt: f64) -> f64 {
    (cur_ms.saturating_sub(prev_ms) as f64 / (dt * 10.0)).min(100.0)
}

/// `^(sd[a-z]+|nvme\d+n\d+|vd[a-z]+|mmcblk\d+)$`
pub fn is_physical(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let letters = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase());
    if let Some(r) = name.strip_prefix("sd").or_else(|| name.strip_prefix("vd")) {
        return letters(r);
    }
    if let Some(r) = name.strip_prefix("nvme") {
        return r.split_once('n').is_some_and(|(a, b)| digits(a) && digits(b));
    }
    name.strip_prefix("mmcblk").is_some_and(digits)
}

/// psutil.disk_usage semantics from statvfs numbers: total/used over all
/// blocks, free and percent as seen by an unprivileged user.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub percent: f64,
}

pub fn usage_from(blocks: u64, bfree: u64, bavail: u64, frsize: u64) -> Usage {
    let total = blocks * frsize;
    let used = total.saturating_sub(bfree * frsize);
    let free = bavail * frsize;
    let total_user = used + free;
    let percent = if total_user == 0 {
        0.0
    } else {
        (used as f64 / total_user as f64 * 100.0 * 10.0).round_ties_even() / 10.0
    };
    Usage { total, used, free, percent }
}

fn disk_usage(path: &str) -> Option<Usage> {
    let c = std::ffi::CString::new(path).ok()?;
    // SAFETY: zeroed statvfs is a valid out-parameter.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is NUL-terminated and `st` is valid for writes.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some(usage_from(st.f_blocks as u64, st.f_bfree as u64, st.f_bavail as u64, st.f_frsize as u64))
}

fn mounts() -> Vec<Mount> {
    // psutil reads /etc/mtab when it is a file (usually a symlink to /proc/self/mounts)
    let text = std::fs::read_to_string("/etc/mtab").unwrap_or_else(|_| read("/proc/self/mounts", ""));
    parse_mounts(&text)
}

/// Physical disks' counters, keyed by name.
fn disk_io(disks: &[(String, String)]) -> HashMap<String, DiskIo> {
    parse_diskstats(&read("/proc/diskstats", ""))
        .into_iter()
        .filter(|(n, _)| disks.iter().any(|(d, _)| d == n))
        .collect()
}

fn short_dev(device: &str) -> String {
    device.replace("/dev/", "")
}

struct DiskPanel {
    procs: Procs,
    prev_io: HashMap<String, DiskIo>,
    prev_t: Instant,
    vols: Vec<Mount>,
    vrows: Vec<(MeterRow, gtk::Label)>,
    /// (name, model) of each physical disk, in /proc/diskstats order.
    disks: Vec<(String, String)>,
    l_read: gtk::Label,
    l_write: gtk::Label,
    graph: Graph,
    dtable: Table,
    ptable: Table,
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let procs = Procs::new();
    let stats = parse_diskstats(&read("/proc/diskstats", ""));
    let prev_t = Instant::now();
    let disks: Vec<(String, String)> = stats
        .iter()
        .filter(|(n, _)| is_physical(n))
        .map(|(n, _)| {
            let model: String = read(&format!("/sys/block/{n}/device/model"), n).chars().take(28).collect();
            (n.clone(), model)
        })
        .collect();
    let prev_io = stats.into_iter().filter(|(n, _)| disks.iter().any(|(d, _)| d == n)).collect();

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 7);
    let vols = volumes(mounts(), &parse_filesystems(&read("/proc/filesystems", "")));
    let vrows = vols
        .iter()
        .map(|p| {
            let name: String = p.mountpoint.chars().take(16).collect();
            let row = MeterRow::new(&name, 16, 19, Ramp::Heat, "cell");
            let sub = label(&format!("{} · {}", short_dev(&p.device), p.fstype), &["dim", "small"], 0.0);
            sub.set_margin_start(2);
            vbox.append(&row.root);
            vbox.append(&sub);
            (row, sub)
        })
        .collect();
    ctx.inner.append(&TBox::new("discos", &vbox, &format!("{} volúmenes", vols.len())).root);

    let io = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 30);
    let l_read = label("", &["mid", "up"], 0.0);
    let l_write = label("", &["mid", "down"], 0.0);
    head.append(&l_read);
    head.append(&l_write);
    let graph = Graph::new(GraphOpts {
        samples: 168,
        rows: 6,
        mirror: true,
        min_scale: (1u64 << 20) as f64,
        fmt: Some(Box::new(|v| fmt_bytes_short(v) + "/s")),
        colors: Ramp::Grad("secondary", "primary"),
        colors2: Ramp::Grad("tertiary", "error"),
        ..Default::default()
    });
    let dtable = Table::new(
        &[
            Col("Disco", 9, 0.0, false),
            Col("Modelo", 22, 0.0, true),
            Col("Lectura", 11, 1.0, false),
            Col("Escritura", 11, 1.0, false),
            Col("Activo", 7, 1.0, false),
        ],
        disks.len().max(1),
    );
    io.append(&head);
    io.append(&graph.area);
    io.append(&dtable.root);
    ctx.inner.append(&TBox::new("i/o", &io, "lectura ▲ / escritura ▼").root);

    let ptable = Table::new(
        &[
            Col("PID", 7, 1.0, false),
            Col("Programa", 17, 0.0, true),
            Col("Usuario", 10, 0.0, false),
            Col("I/O por segundo", 16, 1.0, false),
        ],
        6,
    );
    ctx.inner.append(&TBox::new("procesos", &ptable.root, "por I/O · solo tus procesos").root);

    Rc::new(RefCell::new(DiskPanel {
        procs,
        prev_io,
        prev_t,
        vols,
        vrows,
        disks,
        l_read,
        l_write,
        graph,
        dtable,
        ptable,
    }))
}

impl Panel for DiskPanel {
    fn tick(&mut self) {
        for ((row, sub), p) in self.vrows.iter().zip(&self.vols) {
            let Some(u) = disk_usage(&p.mountpoint) else { continue };
            row.set(
                u.percent / 100.0,
                &format!("{}/{} {:3.0}%", fmt_bytes(u.used as f64, 1), fmt_bytes(u.total as f64, 0), u.percent),
            );
            sub.set_label(&format!("{} · {} · libre {}", short_dev(&p.device), p.fstype, fmt_bytes(u.free as f64, 1)));
        }

        let now = Instant::now();
        let cur = disk_io(&self.disks);
        let dt = now.duration_since(self.prev_t).as_secs_f64().max(1e-3);
        let (mut rd, mut wr) = (0.0, 0.0);
        let mut rows: Vec<(Vec<String>, u8)> = Vec::with_capacity(self.disks.len());
        for (d, model) in &self.disks {
            let (Some(a), Some(b)) = (self.prev_io.get(d), cur.get(d)) else { continue };
            let r = (b.read_bytes as f64 - a.read_bytes as f64) / dt;
            let w = (b.write_bytes as f64 - a.write_bytes as f64) / dt;
            let busy = busy_percent(a.busy_ms, b.busy_ms, dt);
            rd += r;
            wr += w;
            let level = if busy >= 80.0 { 2 } else if busy >= 40.0 { 1 } else { 0 };
            rows.push((
                vec![
                    d.clone(),
                    model.clone(),
                    fmt_bytes_short(r) + "/s",
                    fmt_bytes_short(w) + "/s",
                    format!("{busy:.0}%"),
                ],
                level,
            ));
        }
        self.prev_io = cur;
        self.prev_t = now;
        self.l_read.set_label(&format!("▲ {}/s lectura", fmt_bytes_short(rd)));
        self.l_write.set_label(&format!("▼ {}/s escritura", fmt_bytes_short(wr)));
        self.graph.push(&[rd, wr]);
        self.dtable.update(&rows, Some(4));

        let rows: Vec<(Vec<String>, u8)> = self
            .procs
            .io_top(6)
            .into_iter()
            .map(|(r, rate)| {
                let level = if rate >= (50u64 << 20) as f64 {
                    2
                } else if rate >= (5u64 << 20) as f64 {
                    1
                } else {
                    0
                };
                (vec![r.pid.to_string(), r.name, r.user, fmt_bytes_short(rate) + "/s"], level)
            })
            .collect();
        self.ptable.update(&rows, Some(3));
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    // Expected values come from psutil 7.2.2 run with PROCFS_PATH on these fixtures.
    const FILESYSTEMS: &str = "nodev\tsysfs\nnodev\ttmpfs\nnodev\tproc\n\text4\n\tvfat\n\tbtrfs\nnodev\tzfs\n\tsquashfs\n";
    const MOUNTS: &str = "proc /proc proc rw,nosuid 0 0\n\
        /dev/nvme0n1p2 / btrfs rw,subvol=/@ 0 0\n\
        /dev/nvme0n1p2 /home btrfs rw,subvol=/@home 0 0\n\
        /dev/nvme0n1p2 /var/log btrfs rw,subvol=/@log 0 0\n\
        /dev/nvme0n1p1 /boot/efi vfat rw 0 0\n\
        tmpfs /tmp tmpfs rw 0 0\n\
        /dev/loop0 /snap/core squashfs ro 0 0\n\
        /dev/sda1 /mnt/My\\040Disk ext4 rw 0 0\n\
        pool/data /pool zfs rw 0 0\n\
        /dev/sdb1 /media/usb ntfs3 rw 0 0\n";

    fn m(device: &str, mountpoint: &str, fstype: &str) -> Mount {
        Mount { device: device.into(), mountpoint: mountpoint.into(), fstype: fstype.into() }
    }

    #[test]
    fn filesystems_keep_block_types_and_zfs() {
        let fs = parse_filesystems(FILESYSTEMS);
        let mut v: Vec<_> = fs.into_iter().collect();
        v.sort();
        assert_eq!(v, ["btrfs", "ext4", "squashfs", "vfat", "zfs"]);
    }

    #[test]
    fn parses_mounts_and_unescapes_octal() {
        let ms = parse_mounts(MOUNTS);
        assert_eq!(ms.len(), 10);
        assert_eq!(ms[1], m("/dev/nvme0n1p2", "/", "btrfs"));
        assert_eq!(ms[7], m("/dev/sda1", "/mnt/My Disk", "ext4"));
        assert_eq!(parse_mounts("a\\011b /x\\134y ext4 rw 0 0\n")[0], m("a\tb", "/x\\y", "ext4"));
    }

    #[test]
    fn volumes_dedupe_by_device_and_skip_virtual() {
        let vols = volumes(parse_mounts(MOUNTS), &parse_filesystems(FILESYSTEMS));
        assert_eq!(
            vols,
            [
                m("/dev/nvme0n1p2", "/", "btrfs"),
                m("/dev/nvme0n1p1", "/boot/efi", "vfat"),
                m("/dev/sda1", "/mnt/My Disk", "ext4"),
            ]
        );
    }

    #[test]
    fn volumes_shortest_mountpoint_wins_first_on_ties() {
        let fs: HashSet<String> = ["ext4".to_string()].into();
        let mounts = vec![
            m("/dev/sdc1", "/mnt/a/b", "ext4"),
            m("/dev/sdc1", "/zz", "ext4"),
            m("/dev/sdc1", "/yy", "ext4"),
            m("/dev/sdd1", "/data", "ext4"),
            m("/dev/root", "/", "ext4"),
        ];
        assert_eq!(
            volumes(mounts, &fs),
            [m("/dev/root", "/", "ext4"), m("/dev/sdd1", "/data", "ext4"), m("/dev/sdc1", "/zz", "ext4")]
        );
    }

    #[test]
    fn parses_diskstats_in_order() {
        let text = " 259       0 nvme0n1 1000 10 204800 500 2000 20 409600 800 0 1500 1300 0 0 0 0 10 20\n \
            259       1 nvme0n1p1 900 10 102400 400 1900 20 309600 700 0 1400 1100 0 0 0 0 0 0\n   \
            8       0 sda 2516 1812 81450 29241 12 1 64 123 0 7023 29487\n   \
            7       0 loop0 10 0 20 0 0 0 0 0 0 5 0 0 0 0 0 0 0\n   \
            1       1 short 1 2 3 4\n";
        let ds = parse_diskstats(text);
        let names: Vec<&str> = ds.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "nvme0n1p1", "sda", "loop0", "short"]);
        assert_eq!(ds[0].1, DiskIo { read_bytes: 104857600, write_bytes: 209715200, busy_ms: 1500 });
        assert_eq!(ds[2].1, DiskIo { read_bytes: 41702400, write_bytes: 32768, busy_ms: 7023 });
        // 7-field (old kernel partition) lines: sectors read/written, no busy time
        assert_eq!(ds[4].1, DiskIo { read_bytes: 2 * 512, write_bytes: 4 * 512, busy_ms: 0 });
    }

    #[test]
    fn busy_percent_from_io_ticks() {
        assert_eq!(busy_percent(1000, 1500, 1.0), 50.0);
        assert_eq!(busy_percent(1000, 1600, 2.0), 30.0);
        assert_eq!(busy_percent(0, 1500, 1.0), 100.0); // capped
        assert_eq!(busy_percent(1500, 1000, 1.0), 0.0); // counter reset
    }

    #[test]
    fn usage_matches_psutil_disk_usage() {
        // used/total over all blocks; percent over used + user-available
        let u = usage_from(1000, 300, 250, 4096);
        assert_eq!(u, Usage { total: 4096000, used: 2867200, free: 1024000, percent: 73.7 });
        assert_eq!(usage_from(0, 0, 0, 4096).percent, 0.0);
    }

    #[test]
    fn physical_disk_names() {
        for d in ["sda", "sdab", "nvme0n1", "nvme12n3", "vda", "mmcblk0"] {
            assert!(is_physical(d), "{d}");
        }
        for d in ["sda1", "nvme0n1p1", "nvme0", "loop0", "dm-0", "mmcblk0p1", "sd", "zram0", "sdA"] {
            assert!(!is_physical(d), "{d}");
        }
    }
}
