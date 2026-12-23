//! DLNA / UPnP renderers: most smart TVs, network speakers and AV receivers.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use super::find::{Kind, Target};
use super::{Device, Doing, Report};

const TRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:";
const RENDERING: &str = "urn:schemas-upnp-org:service:RenderingControl:";
const CONNECTION: &str = "urn:schemas-upnp-org:service:ConnectionManager:";

/// A service of the device: its full type and where to send commands.
struct Service {
    kind: String,
    url: String,
}

pub struct Renderer {
    transport: Service,
    rendering: Option<Service>,
    mime: &'static str,
    asked: Option<Instant>,
    /// Polls that failed in a row: a busy TV misses one now and then.
    missed: u32,
    last: Report,
}

pub fn describe(url: &str) -> Result<Target> {
    let xml = http("GET", url, &[], "")?;
    let (addr, _) = split(url)?;
    if !xml.contains(TRANSPORT) {
        bail!("not a renderer");
    }
    Ok(Target {
        id: format!("dlna:{}", tag(&xml, "UDN").unwrap_or_else(|| url.to_string())),
        name: tag(&xml, "friendlyName").filter(|n| !n.is_empty()).context("no name")?,
        kind: Kind::Dlna,
        addr,
        url: url.to_string(),
    })
}

impl Renderer {
    pub fn connect(url: &str) -> Result<Self> {
        let xml = http("GET", url, &[], "")?;
        let transport = service(&xml, url, TRANSPORT).context("no AVTransport")?;
        let rendering = service(&xml, url, RENDERING);
        let takes = service(&xml, url, CONNECTION).and_then(|c| call(&c, "GetProtocolInfo", "").ok()).unwrap_or_default().to_lowercase();
        let mime = ["audio/wav", "audio/x-wav", "audio/wave"]
            .into_iter()
            .find(|m| takes.contains(m))
            .unwrap_or(if takes.contains("audio/l16") { super::stream::L16 } else { "audio/wav" });
        Ok(Self { transport, rendering, mime, asked: None, missed: 0, last: Report::default() })
    }

    fn ask(&mut self) -> Result<Report> {
        let state = call(&self.transport, "GetTransportInfo", "<InstanceID>0</InstanceID>")?;
        let doing = match tag(&state, "CurrentTransportState").unwrap_or_default().as_str() {
            "PLAYING" => Doing::Playing,
            "PAUSED_PLAYBACK" => Doing::Paused,
            "STOPPED" | "NO_MEDIA_PRESENT" => Doing::Gone,
            _ => Doing::Unknown,
        };
        let at = (doing == Doing::Playing)
            .then(|| call(&self.transport, "GetPositionInfo", "<InstanceID>0</InstanceID>").ok())
            .flatten()
            .and_then(|x| clock(&tag(&x, "RelTime")?))
            .filter(|t| *t > 0.0);
        let volume = self
            .rendering
            .as_ref()
            .and_then(|r| call(r, "GetVolume", "<InstanceID>0</InstanceID><Channel>Master</Channel>").ok())
            .and_then(|x| tag(&x, "CurrentVolume")?.parse::<f32>().ok())
            .map(|v| (v / 100.0).clamp(0.0, 1.0));
        Ok(Report { doing, volume, at })
    }
}

impl Device for Renderer {
    fn mime(&self) -> &'static str {
        self.mime
    }

    fn load(&mut self, url: &str) -> Result<()> {
        let meta = format!(
            "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"><item id=\"0\" parentID=\"-1\" restricted=\"1\"><dc:title>Tarn</dc:title><upnp:class>object.item.audioItem.musicTrack</upnp:class><res protocolInfo=\"http-get:*:{}:DLNA.ORG_OP=00;DLNA.ORG_FLAGS=01700000000000000000000000000000\">{url}</res></item></DIDL-Lite>",
            self.mime
        );
        let _ = call(&self.transport, "Stop", "<InstanceID>0</InstanceID>");
        let set = format!("<InstanceID>0</InstanceID><CurrentURI>{url}</CurrentURI><CurrentURIMetaData>{}</CurrentURIMetaData>", escape(&meta));
        call(&self.transport, "SetAVTransportURI", &set)?;
        let play = || call(&self.transport, "Play", "<InstanceID>0</InstanceID><Speed>1</Speed>");
        if play().is_err() {
            // Still taking the address in.
            std::thread::sleep(Duration::from_millis(700));
            play()?;
        }
        self.last.doing = Doing::Unknown;
        self.asked = Some(Instant::now());
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if call(&self.transport, "Pause", "<InstanceID>0</InstanceID>").is_err() {
            call(&self.transport, "Stop", "<InstanceID>0</InstanceID>")?;
        }
        Ok(())
    }

    fn set_volume(&mut self, v: f32) -> Result<()> {
        if let Some(r) = &self.rendering {
            let v = (v * 100.0).round() as u32;
            let _ = call(r, "SetVolume", &format!("<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>{v}</DesiredVolume>"));
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<Report> {
        if self.asked.is_none_or(|t| t.elapsed() > Duration::from_millis(900)) {
            self.asked = Some(Instant::now());
            match self.ask() {
                Ok(r) => (self.last, self.missed) = (r, 0),
                Err(e) => {
                    self.missed += 1;
                    if self.missed > 6 {
                        return Err(e.context("The device stopped answering"));
                    }
                }
            }
        } else {
            // Said once: an old position would look like lag.
            self.last.at = None;
        }
        Ok(self.last)
    }

    fn close(&mut self) {
        let _ = call(&self.transport, "Stop", "<InstanceID>0</InstanceID>");
    }
}

fn service(xml: &str, base: &str, kind: &str) -> Option<Service> {
    let s = xml.split("<service>").skip(1).find(|s| tag(s, "serviceType").is_some_and(|t| t.starts_with(kind)))?;
    let path = tag(s, "controlURL")?;
    let root = tag(xml, "URLBase").filter(|u| u.starts_with("http://")).unwrap_or_else(|| base.to_string());
    let url = url::Url::parse(&root).ok()?.join(&path).ok()?;
    Some(Service { kind: tag(s, "serviceType")?, url: url.to_string() })
}

fn call(s: &Service, action: &str, args: &str) -> Result<String> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{}\">{args}</u:{action}></s:Body></s:Envelope>",
        s.kind
    );
    let soap = format!("\"{}#{action}\"", s.kind);
    http("POST", &s.url, &[("Content-Type", "text/xml; charset=\"utf-8\""), ("SOAPACTION", &soap)], &body).with_context(|| action.to_string())
}

/// `H:MM:SS`, as renderers tell the time.
fn clock(s: &str) -> Option<f64> {
    let mut t = 0.0;
    for p in s.split(':') {
        t = t * 60.0 + p.parse::<f64>().ok()?;
    }
    Some(t)
}

/// The text of the first `<name>`, whatever its prefix.
fn tag(xml: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = xml[from..].find('<').map(|i| i + from) {
        let end = xml[i..].find('>')? + i;
        let open = &xml[i + 1..end];
        let word = open.split_whitespace().next().unwrap_or_default();
        if word.rsplit(':').next() == Some(name) && !open.ends_with('/') {
            let len = xml[end + 1..].find("</")?;
            return Some(unescape(xml[end + 1..end + 1 + len].trim()));
        }
        from = end;
    }
    None
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

/// Host and path of a plain `http` address of the local network. These come
/// from devices, so nothing else is visited.
fn split(url: &str) -> Result<(SocketAddr, String)> {
    let u = url::Url::parse(url)?;
    if u.scheme() != "http" {
        bail!("not http");
    }
    let addr = (u.host_str().context("no host")?, u.port_or_known_default().unwrap_or(80)).to_socket_addrs()?.next().context("no address")?;
    if !crate::remote::is_local_peer(addr.ip()) {
        bail!("not in this network");
    }
    let mut path = u.path().to_string();
    if let Some(q) = u.query() {
        path = format!("{path}?{q}");
    }
    Ok((addr, path))
}

/// A small HTTP exchange with a device.
fn http(method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<String> {
    let (addr, path) = split(url)?;
    let mut sock = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    sock.set_read_timeout(Some(Duration::from_secs(4)))?;
    sock.set_write_timeout(Some(Duration::from_secs(4)))?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nUser-Agent: Tarn UPnP/1.1\r\n");
    for (k, v) in headers {
        req += &format!("{k}: {v}\r\n");
    }
    req += &format!("Content-Length: {}\r\n\r\n{body}", body.len());
    sock.write_all(req.as_bytes())?;
    let mut all = Vec::new();
    let mut b = [0u8; 4096];
    let start = Instant::now();
    loop {
        if let Some(text) = answer(&all, false) {
            return text;
        }
        if all.len() > 512 * 1024 || start.elapsed() > Duration::from_secs(8) {
            bail!("answer too long");
        }
        match sock.read(&mut b)? {
            0 => return answer(&all, true).unwrap_or_else(|| bail!("no answer")),
            n => all.extend_from_slice(&b[..n]),
        }
    }
}

/// The body once it is whole; `closed` when nothing more comes.
fn answer(all: &[u8], closed: bool) -> Option<Result<String>> {
    let cut = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&all[..cut]).into_owned();
    let rest = &all[cut + 4..];
    let header = |name: &str| head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_lowercase());
    let status = head.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let body = if header("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        match unchunk(rest) {
            Some(b) => b,
            None if closed => return Some(Err(anyhow::anyhow!("cut short"))),
            None => return None,
        }
    } else {
        let want = header("content-length").and_then(|v| v.parse::<usize>().ok());
        if !closed && want.is_none_or(|w| rest.len() < w) {
            return None;
        }
        rest[..want.unwrap_or(rest.len()).min(rest.len())].to_vec()
    };
    let text = String::from_utf8_lossy(&body).into_owned();
    Some(if status == 200 {
        Ok(text)
    } else {
        Err(anyhow::anyhow!("HTTP {status} {}", tag(&text, "errorDescription").unwrap_or_default()))
    })
}

fn unchunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let i = b.windows(2).position(|w| w == b"\r\n")?;
        let n = usize::from_str_radix(std::str::from_utf8(&b[..i]).ok()?.split(';').next()?.trim(), 16).ok()?;
        if n == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(i + 2..(i + 2).checked_add(n)?)?);
        b = b.get(i + 4 + n..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><friendlyName>TV &amp; sound</friendlyName><UDN>uuid:1</UDN><serviceList>
<service><serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType><controlURL>/rc</controlURL></service>
<service><serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType><controlURL>av/ctl</controlURL></service></serviceList></device></root>"#;

    #[test]
    fn reads_the_description() {
        assert_eq!(tag(D, "friendlyName").unwrap(), "TV & sound");
        let s = service(D, "http://192.168.1.5:80/x/d.xml", TRANSPORT).unwrap();
        assert_eq!((s.kind.as_str(), s.url.as_str()), ("urn:schemas-upnp-org:service:AVTransport:1", "http://192.168.1.5/x/av/ctl"));
        assert_eq!(service(D, "http://192.168.1.5:80/x/d.xml", RENDERING).unwrap().url, "http://192.168.1.5/rc");
        assert!(service(D, "http://192.168.1.5/", CONNECTION).is_none());
        assert_eq!(tag("<u:R xmlns:u=\"a\"><CurrentVolume>31</CurrentVolume></u:R>", "CurrentVolume").unwrap(), "31");
    }

    #[test]
    fn only_visits_the_local_network() {
        assert!(split("http://192.168.1.5:49152/d.xml?a=1").is_ok_and(|(a, p)| a.port() == 49152 && p == "/d.xml?a=1"));
        assert!(split("http://93.184.215.14/d.xml").is_err());
        assert!(split("https://192.168.1.5/d.xml").is_err());
    }

    #[test]
    fn reads_answers_of_every_kind() {
        let ok = |b: &str, closed| answer(b.as_bytes(), closed).map(|r| r.map_err(|e| e.to_string()));
        assert_eq!(ok("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi", false), Some(Ok("hi".into())));
        assert_eq!(ok("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhi", false), None);
        assert_eq!(ok("HTTP/1.1 200 OK\r\n\r\nhi", true), Some(Ok("hi".into())));
        assert_eq!(ok("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n1\r\n!\r\n0\r\n\r\n", false), Some(Ok("hi!".into())));
        assert_eq!(ok("HTTP/1.1 500 X\r\nContent-Length: 41\r\n\r\n<errorDescription>Busy</errorDescription>", false), Some(Err("HTTP 500 Busy".into())));
    }

    #[test]
    fn tells_the_time() {
        assert_eq!(clock("0:01:05"), Some(65.0));
        assert_eq!(clock("NOT_IMPLEMENTED"), None);
    }
}
