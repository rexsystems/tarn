//! Devices of the network that play audio sent to them: Chromecasts announce
//! themselves over mDNS, DLNA renderers over SSDP.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Kind {
    Cast,
    Dlna,
}

#[derive(Clone, Debug, Serialize)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    #[serde(skip)]
    pub addr: SocketAddr,
    #[serde(skip)]
    pub url: String,
}

const LOOK: Duration = Duration::from_millis(2600);

/// Everything that answers within a few seconds, by name.
pub fn find() -> Vec<Target> {
    let Some(ip) = crate::remote::lan_ip() else { return vec![] };
    let cast = std::thread::spawn(move || chromecasts(ip));
    let mut all = renderers(ip);
    let cast = cast.join().unwrap_or_default();
    // A TV that is both plays better as a Chromecast.
    all.retain(|t| !cast.iter().any(|c| c.addr.ip() == t.addr.ip()));
    all.extend(cast);
    all.sort_by_key(|t| t.name.to_lowercase());
    crate::diag::log(format!("tv: found {} devices", all.len()));
    all
}

/// Send `ask` to `group` a few times and hand each answer to `f`.
fn ask(ip: IpAddr, group: (Ipv4Addr, u16), ask: &[&[u8]], mut f: impl FnMut(&[u8], IpAddr)) {
    let Ok(s) = UdpSocket::bind((ip, 0)) else { return };
    let _ = s.set_multicast_ttl_v4(4);
    let _ = s.set_read_timeout(Some(Duration::from_millis(120)));
    let start = Instant::now();
    let mut sent = 0;
    let mut b = [0u8; 9000];
    while start.elapsed() < LOOK {
        if sent < 3 && start.elapsed() >= Duration::from_millis(500) * sent {
            for a in ask {
                let _ = s.send_to(a, group);
            }
            sent += 1;
        }
        if let Ok((n, from)) = s.recv_from(&mut b) {
            // Only the network's own devices get to name an address to visit.
            if crate::remote::is_local_peer(from.ip()) {
                f(&b[..n], from.ip());
            }
        }
    }
}

// ---- Chromecast ------------------------------------------------------------

const SERVICE: &str = "_googlecast._tcp.local";

fn chromecasts(ip: IpAddr) -> Vec<Target> {
    let mut found: HashMap<String, Target> = HashMap::new();
    ask(ip, (Ipv4Addr::new(224, 0, 0, 251), 5353), &[&question(SERVICE)], |b, from| {
        for t in cast_answer(b, from) {
            found.insert(t.id.clone(), t);
        }
    });
    found.into_values().collect()
}

/// "Who offers `name`", answered to the sender alone.
fn question(name: &str) -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in name.split('.') {
        q.push(part.len() as u8);
        q.extend(part.as_bytes());
    }
    q.extend([0, 0, 12, 0x80, 1]);
    q
}

fn name_at(b: &[u8], mut at: usize) -> Option<(String, usize)> {
    let (mut out, mut end) = (String::new(), None);
    for _ in 0..64 {
        let n = *b.get(at)? as usize;
        match n {
            0 => return Some((out, end.unwrap_or(at + 1))),
            n if n & 0xc0 == 0xc0 => {
                end.get_or_insert(at + 2);
                at = (n & 0x3f) << 8 | *b.get(at + 1)? as usize;
            }
            n => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&String::from_utf8_lossy(b.get(at + 1..at + 1 + n)?));
                at += 1 + n;
            }
        }
    }
    None
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some((*b.get(at)? as usize) << 8 | *b.get(at + 1)? as usize)
}

fn cast_answer(b: &[u8], from: IpAddr) -> Vec<Target> {
    let mut srv: HashMap<String, (u16, String)> = HashMap::new();
    let mut txt: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut ips: HashMap<String, IpAddr> = HashMap::new();
    let mut read = || -> Option<()> {
        let (questions, records) = (u16_at(b, 4)?, u16_at(b, 6)? + u16_at(b, 8)? + u16_at(b, 10)?);
        let mut at = 12;
        for _ in 0..questions {
            at = name_at(b, at)?.1 + 4;
        }
        for _ in 0..records {
            let (name, a) = name_at(b, at)?;
            let (kind, len) = (u16_at(b, a)?, u16_at(b, a + 8)?);
            let data = a + 10;
            let body = b.get(data..data + len)?;
            at = data + len;
            match kind {
                1 if len == 4 => {
                    ips.insert(name, IpAddr::from([body[0], body[1], body[2], body[3]]));
                }
                33 => {
                    srv.insert(name, (u16_at(b, data + 4)? as u16, name_at(b, data + 6)?.0));
                }
                16 => {
                    let mut i = 0;
                    let t = txt.entry(name).or_default();
                    while let Some(n) = body.get(i).map(|n| *n as usize) {
                        let s = String::from_utf8_lossy(body.get(i + 1..i + 1 + n)?).into_owned();
                        if let Some((k, v)) = s.split_once('=') {
                            t.insert(k.to_string(), v.to_string());
                        }
                        i += 1 + n;
                    }
                }
                _ => {}
            }
        }
        Some(())
    };
    // What was read before a damaged record still counts.
    let _ = read();
    srv.into_iter()
        .filter(|(name, _)| name.to_lowercase().ends_with(SERVICE))
        .map(|(name, (port, host))| {
            let info = txt.remove(&name).unwrap_or_default();
            let ip = ips.get(&host).copied().filter(|ip| crate::remote::is_local_peer(*ip)).unwrap_or(from);
            Target {
                id: format!("cast:{}", info.get("id").unwrap_or(&name)),
                name: info.get("fn").cloned().unwrap_or_else(|| name.split('.').next().unwrap_or("Chromecast").to_string()),
                kind: Kind::Cast,
                addr: SocketAddr::new(ip, port),
                url: String::new(),
            }
        })
        .collect()
}

// ---- DLNA ------------------------------------------------------------------

fn renderers(ip: IpAddr) -> Vec<Target> {
    let search = |what: &str| {
        format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {what}\r\nUSER-AGENT: Tarn UPnP/1.1\r\n\r\n")
    };
    let (a, b) = (search("urn:schemas-upnp-org:device:MediaRenderer:1"), search("urn:schemas-upnp-org:service:AVTransport:1"));
    let mut urls: Vec<String> = vec![];
    ask(ip, (Ipv4Addr::new(239, 255, 255, 250), 1900), &[a.as_bytes(), b.as_bytes()], |b, _| {
        if let Some(u) = location(&String::from_utf8_lossy(b)) {
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
    });
    let jobs: Vec<_> = urls.into_iter().map(|u| std::thread::spawn(move || super::dlna::describe(&u).ok())).collect();
    let mut all: Vec<Target> = vec![];
    for d in jobs.into_iter().filter_map(|j| j.join().ok().flatten()) {
        if !all.iter().any(|t| t.id == d.id) {
            all.push(d);
        }
    }
    all
}

fn location(answer: &str) -> Option<String> {
    if !answer.starts_with("HTTP/1.1 200") {
        return None;
    }
    let (_, v) = answer.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("location"))?;
    Some(v.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_chromecast_answer() {
        // PTR, SRV, TXT and A as a Chromecast sends them, with compression.
        let mut b = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
        let label = |s: &str| [&[s.len() as u8], s.as_bytes()].concat();
        let service = b.len(); // 12
        b.extend([label("_googlecast"), label("_tcp"), label("local"), vec![0]].concat());
        b.extend([0, 12, 0, 1, 0, 0, 0, 120, 0, 0]);
        let len_at = b.len() - 2;
        let instance = b.len();
        b.extend([label("Chromecast-abc"), vec![0xc0, service as u8]].concat());
        let n = b.len() - instance;
        b[len_at + 1] = n as u8;
        let host = |b: &mut Vec<u8>| b.extend([label("dev1"), vec![0xc0, service as u8 + 17]].concat());
        // SRV
        b.extend([0xc0, instance as u8, 0, 33, 0x80, 1, 0, 0, 0, 120, 0, 13, 0, 0, 0, 0, 0x1f, 0x49]);
        host(&mut b);
        // TXT
        let t = [label("id=77"), label("fn=Sufragerie"), label("md=TV")].concat();
        b.extend([0xc0, instance as u8, 0, 16, 0x80, 1, 0, 0, 0, 120, 0, t.len() as u8]);
        b.extend(&t);
        // A
        host(&mut b);
        b.extend([0, 1, 0x80, 1, 0, 0, 0, 120, 0, 4, 192, 168, 1, 40]);
        let got = cast_answer(&b, IpAddr::from([10, 0, 0, 9]));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].name.as_str(), got[0].id.as_str()), ("Sufragerie", "cast:77"));
        assert_eq!(got[0].addr, "192.168.1.40:8009".parse().unwrap());
        // Cut short: whatever was whole, and no panic.
        for n in 0..b.len() {
            cast_answer(&b[..n], IpAddr::from([10, 0, 0, 9]));
        }
    }

    #[test]
    fn asks_the_way_mdns_wants() {
        let q = question(SERVICE);
        assert_eq!(name_at(&q, 12).unwrap(), (SERVICE.to_string(), q.len() - 4));
        assert_eq!(&q[q.len() - 4..], &[0, 12, 0x80, 1]);
    }

    #[test]
    fn a_loop_of_names_ends() {
        let mut b = vec![0u8; 12];
        b.extend([0xc0, 12]);
        assert!(name_at(&b, 12).is_none());
    }

    #[test]
    fn finds_the_address_in_an_ssdp_answer() {
        let a = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLocation: http://192.168.1.5:49152/d.xml\r\nST: x\r\n\r\n";
        assert_eq!(location(a).as_deref(), Some("http://192.168.1.5:49152/d.xml"));
        assert_eq!(location("NOTIFY * HTTP/1.1\r\nLocation: http://x/\r\n"), None);
    }
}
