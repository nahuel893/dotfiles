//! Network flyout: down/up throughput graph, volumes and a per-interface
//! table (port of scripts/flyout/panel_net.py). psutil is replaced by
//! /proc/net/dev, /proc/net/route, getifaddrs and /sys/class/net.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CStr;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::data::{fmt_bits, fmt_bytes, read};
use crate::widgets::{Col, Graph, GraphOpts, Ramp, TBox, Table, label};

pub const SPEC: Spec = Spec { name: "network", width: Some(720), refresh_ms: 1000, ..Spec::DEFAULT };

/// Rows of the interface table.
const TABLE_ROWS: usize = 6;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct NetDev {
    pub bytes_recv: u64,
    pub packets_recv: u64,
    pub errin: u64,
    pub dropin: u64,
    pub bytes_sent: u64,
    pub packets_sent: u64,
    pub errout: u64,
    pub dropout: u64,
}

/// Interface with the default route in /proc/net/route.
pub fn parse_default_iface(route: &str) -> Option<String> {
    route.lines().skip(1).find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        (f.len() > 2 && f[1] == "00000000").then(|| f[0].to_string())
    })
}

/// Per-interface counters from /proc/net/dev, in file order (psutil's parse).
pub fn parse_net_dev(text: &str) -> Vec<(String, NetDev)> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let colon = line.rfind(':')?;
            let name = line[..colon].trim();
            let f: Vec<u64> = line[colon + 1..].split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
            if name.is_empty() || f.len() < 12 {
                return None;
            }
            let dev = NetDev {
                bytes_recv: f[0],
                packets_recv: f[1],
                errin: f[2],
                dropin: f[3],
                bytes_sent: f[8],
                packets_sent: f[9],
                errout: f[10],
                dropout: f[11],
            };
            Some((name.to_string(), dev))
        })
        .collect()
}

/// (down, up) bytes/s between two samples `dt` seconds apart.
pub fn rates(prev: &NetDev, cur: &NetDev, dt: f64) -> (f64, f64) {
    let d = |a: u64, b: u64| (b as f64 - a as f64) / dt;
    (d(prev.bytes_recv, cur.bytes_recv), d(prev.bytes_sent, cur.bytes_sent))
}

/// The default-route interface first, then the rest alphabetically; ["lo"] if none.
pub fn order_ifaces(mut names: Vec<String>, first: Option<&str>) -> Vec<String> {
    names.sort_by(|a, b| (Some(a.as_str()) != first, a).cmp(&(Some(b.as_str()) != first, b)));
    if names.is_empty() { vec!["lo".to_string()] } else { names }
}

/// Python's `f"{n:,}"`.
pub fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn net_dev() -> HashMap<String, NetDev> {
    parse_net_dev(&read("/proc/net/dev", "")).into_iter().collect()
}

/// Interface flags and first IPv4 address of every interface (getifaddrs, as
/// psutil.net_if_addrs; the flags are the SIOCGIFFLAGS ones psutil reads).
struct IfAddrs {
    flags: HashMap<String, u32>,
    ipv4: HashMap<String, String>,
}

impl IfAddrs {
    fn get() -> Self {
        let mut out = IfAddrs { flags: HashMap::new(), ipv4: HashMap::new() };
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `head` with a list we free below; every
        // pointer is checked for null before use and only read while the list lives.
        unsafe {
            if libc::getifaddrs(&mut head) != 0 {
                return out;
            }
            let mut p = head;
            while !p.is_null() {
                let ifa = &*p;
                p = ifa.ifa_next;
                if ifa.ifa_name.is_null() {
                    continue;
                }
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                out.flags.entry(name.clone()).or_insert(ifa.ifa_flags);
                if !ifa.ifa_addr.is_null() && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    out.ipv4.entry(name).or_insert_with(|| ip.to_string());
                }
            }
            libc::freeifaddrs(head);
        }
        out
    }

    fn ipv4(&self, nic: &str) -> &str {
        self.ipv4.get(nic).map(String::as_str).unwrap_or("-")
    }

    /// psutil's `isup`: the interface is running.
    fn running(&self, nic: &str) -> bool {
        self.flags.get(nic).is_some_and(|f| f & libc::IFF_RUNNING as u32 != 0)
    }
}

/// Link speed in Mb/s, 0 when unknown (psutil's ethtool speed).
fn link_speed(nic: &str) -> i64 {
    read(&format!("/sys/class/net/{nic}/speed"), "").parse::<i64>().unwrap_or(0).max(0)
}

struct NetPanel {
    prev: HashMap<String, NetDev>,
    prev_t: Instant,
    /// Counters at open, for the "esta sesión" volumes.
    base: HashMap<String, NetDev>,
    peak: (f64, f64),
    ifaces: Vec<String>,
    sel: usize,
    l_down: gtk::Label,
    l_up: gtk::Label,
    l_meta: gtk::Label,
    l_vol: gtk::Label,
    l_pkt: gtk::Label,
    graph: Graph,
    gbox: TBox,
    table: Table,
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let prev = net_dev();
    let prev_t = Instant::now();
    let base = prev.clone();
    let addrs = IfAddrs::get();
    let up: Vec<String> = prev.keys().filter(|n| *n != "lo" && addrs.running(n)).cloned().collect();
    let ifaces = order_ifaces(up, parse_default_iface(&read("/proc/net/route", "")).as_deref());

    let top = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 36);
    let l_down = label("▼ 0 bps", &["big", "down"], 0.0);
    let l_up = label("▲ 0 bps", &["big", "up"], 0.0);
    head.append(&l_down);
    head.append(&l_up);
    let [l_meta, l_vol, l_pkt] = [(); 3].map(|_| label("", &["dim", "small"], 0.0));
    let graph = Graph::new(GraphOpts {
        samples: 168,
        rows: 7,
        mirror: true,
        min_scale: 12500.0,
        fmt: Some(Box::new(fmt_bits)),
        colors: Ramp::Grad("primary", "secondary"),
        colors2: Ramp::Grad("tertiary", "error"),
        ..Default::default()
    });
    top.append(&head);
    top.append(&graph.area);
    for l in [&l_meta, &l_vol, &l_pkt] {
        top.append(l);
    }
    let gbox = TBox::new("red", &top, &ifaces[0]);
    let table = Table::new(
        &[
            Col("Interfaz", 14, 0.0, false),
            Col("IPv4", 16, 0.0, true),
            Col("Vel.", 8, 1.0, false),
            Col("▼ ahora", 11, 1.0, false),
            Col("▲ ahora", 11, 1.0, false),
            Col("▼ total", 10, 1.0, false),
            Col("▲ total", 10, 1.0, false),
        ],
        TABLE_ROWS,
    );
    ctx.inner.append(&gbox.root);
    ctx.inner.append(&TBox::new("interfaces", &table.root, "Tab cambia la interfaz del gráfico").root);

    Rc::new(RefCell::new(NetPanel {
        prev,
        prev_t,
        base,
        peak: (0.0, 0.0),
        ifaces,
        sel: 0,
        l_down,
        l_up,
        l_meta,
        l_vol,
        l_pkt,
        graph,
        gbox,
        table,
    }))
}

impl Panel for NetPanel {
    fn on_key(&mut self, key: &str) -> bool {
        if key != "Tab" && key != "ISO_Left_Tab" {
            return false;
        }
        self.sel = (self.sel + 1) % self.ifaces.len();
        self.gbox.set_sub(&self.ifaces[self.sel]);
        self.graph.push(&[0.0, 0.0]);
        self.peak = (0.0, 0.0);
        true
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let cur = net_dev();
        let dt = now.duration_since(self.prev_t).as_secs_f64().max(1e-3);
        let addrs = IfAddrs::get();
        let rate = |n: &str| match (self.prev.get(n), cur.get(n)) {
            (Some(a), Some(b)) => rates(a, b, dt),
            _ => (0.0, 0.0),
        };
        let selected = &self.ifaces[self.sel];

        let rows: Vec<(Vec<String>, u8)> = self
            .ifaces
            .iter()
            .take(TABLE_ROWS)
            .filter_map(|n| {
                let c = cur.get(n)?;
                let r = rate(n);
                let mark = if n == selected { "▸ " } else { "  " };
                let speed = link_speed(n);
                let texts = vec![
                    format!("{mark}{n}"),
                    addrs.ipv4(n).to_string(),
                    if speed > 0 { format!("{speed} Mb") } else { "-".to_string() },
                    fmt_bits(r.0),
                    fmt_bits(r.1),
                    fmt_bytes(c.bytes_recv as f64, 1),
                    fmt_bytes(c.bytes_sent as f64, 1),
                ];
                Some((texts, 0))
            })
            .collect();
        self.table.update(&rows, None);

        let n = selected.clone();
        let (d, u) = rate(&n);
        self.peak = (self.peak.0.max(d), self.peak.1.max(u));
        self.l_down.set_label(&format!("▼ {}", fmt_bits(d)));
        self.l_up.set_label(&format!("▲ {}", fmt_bits(u)));
        self.graph.push(&[d, u]);
        if let Some(c) = cur.get(&n) {
            let b0 = self.base.get(&n).copied().unwrap_or_default();
            let mtu = read(&format!("/sys/class/net/{n}/mtu"), "");
            let mtu = if mtu.is_empty() { "-" } else { mtu.as_str() };
            self.l_meta.set_label(&format!(
                "{n} · {} · MTU {mtu} · pico ▼ {} ▲ {}",
                addrs.ipv4(&n),
                fmt_bits(self.peak.0),
                fmt_bits(self.peak.1)
            ));
            let session = |now: u64, then: u64| fmt_bytes(now as f64 - then as f64, 1);
            self.l_vol.set_label(&format!(
                "desde el arranque ▼ {} ▲ {} · esta sesión ▼ {} ▲ {}",
                fmt_bytes(c.bytes_recv as f64, 1),
                fmt_bytes(c.bytes_sent as f64, 1),
                session(c.bytes_recv, b0.bytes_recv),
                session(c.bytes_sent, b0.bytes_sent)
            ));
            self.l_pkt.set_label(&format!(
                "paquetes ▼ {} ▲ {} · errores {} · descartados {}",
                group_thousands(c.packets_recv),
                group_thousands(c.packets_sent),
                c.errin + c.errout,
                c.dropin + c.dropout
            ));
        }
        self.prev = cur;
        self.prev_t = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
        docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n\
        enp34s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
        enp34s0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";

    const DEV: &str = "Inter-|   Receive                                                |  Transmit\n \
        face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    \
        lo: 72154426  122600    0    0    0     0          0         0 72154426  122600    0    0    0     0       0          0\n\
        enp34s0: 8596095756 7405212    1    2    0     0          0     37056 475162000 1832269    3    4    0     0       0          0\n\
        br-e8a47bd42755:       0       0    0    0    0     0          0         0        0       0    0    8    0     0       0          0\n";

    #[test]
    fn default_iface_is_the_zero_destination_route() {
        assert_eq!(parse_default_iface(ROUTE).as_deref(), Some("enp34s0"));
        assert_eq!(parse_default_iface("Iface\tDestination\n"), None);
        assert_eq!(parse_default_iface(""), None);
        // the header line is skipped even if it looked like a route
        assert_eq!(parse_default_iface("x 00000000 y\n"), None);
    }

    #[test]
    fn parses_proc_net_dev() {
        let devs = parse_net_dev(DEV);
        let names: Vec<&str> = devs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["lo", "enp34s0", "br-e8a47bd42755"]);
        assert_eq!(
            devs[1].1,
            NetDev {
                bytes_recv: 8596095756,
                packets_recv: 7405212,
                errin: 1,
                dropin: 2,
                bytes_sent: 475162000,
                packets_sent: 1832269,
                errout: 3,
                dropout: 4,
            }
        );
        assert_eq!(devs[2].1.dropout, 8);
    }

    #[test]
    fn rate_math_is_bytes_per_second() {
        let a = NetDev { bytes_recv: 1000, bytes_sent: 500, ..Default::default() };
        let b = NetDev { bytes_recv: 3000, bytes_sent: 1500, ..Default::default() };
        assert_eq!(rates(&a, &b, 2.0), (1000.0, 500.0));
        // counters going backwards (interface reset) give a negative rate, like Python
        assert_eq!(rates(&b, &a, 1.0), (-2000.0, -1000.0));
    }

    #[test]
    fn default_iface_sorts_first() {
        let names = vec!["tailscale0".to_string(), "enp34s0".to_string(), "docker0".to_string()];
        assert_eq!(order_ifaces(names.clone(), Some("tailscale0")), ["tailscale0", "docker0", "enp34s0"]);
        assert_eq!(order_ifaces(names, None), ["docker0", "enp34s0", "tailscale0"]);
        assert_eq!(order_ifaces(vec![], Some("enp34s0")), ["lo"]);
    }

    #[test]
    fn thousands_separator_like_python() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
        assert_eq!(group_thousands(7405212), "7,405,212");
    }
}
