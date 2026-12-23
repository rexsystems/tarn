//! Chromecast and everything with Google Cast built in: JSON messages in a
//! small protobuf envelope, over TLS on port 8009. The device runs Google's
//! own Default Media Receiver, so nothing has to be registered.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::{json, Value};

use super::{Device, Doing, Report};

const RECEIVER: &str = "CC1AD845";
const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";

pub struct Cast {
    tls: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    inbox: Vec<u8>,
    request: u64,
    /// The receiver app: its connection and its session.
    app: Option<(String, String)>,
    media: Option<u64>,
    /// The LOAD whose status counts; older ones are of the stream before.
    loading: Option<u64>,
    pinged: Instant,
    heard: Instant,
    asked: Instant,
    now: Report,
}

impl Cast {
    pub fn connect(addr: SocketAddr) -> Result<Self> {
        let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(4))?;
        sock.set_nodelay(true)?;
        sock.set_read_timeout(Some(Duration::from_secs(4)))?;
        sock.set_write_timeout(Some(Duration::from_secs(4)))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(OwnCert(provider)))
            .with_no_client_auth();
        let conn = rustls::ClientConnection::new(Arc::new(config), ServerName::IpAddress(addr.ip().into()))?;
        let now = Instant::now();
        let mut me = Self {
            tls: rustls::StreamOwned::new(conn, sock),
            inbox: vec![],
            request: 0,
            app: None,
            media: None,
            loading: None,
            pinged: now,
            heard: now,
            asked: now,
            now: Report::default(),
        };
        me.send("receiver-0", NS_CONNECTION, json!({ "type": "CONNECT", "origin": {} }))?;
        me.tls.sock.set_read_timeout(Some(Duration::from_millis(40)))?;
        me.launch()?;
        Ok(me)
    }

    fn send(&mut self, to: &str, ns: &str, v: Value) -> Result<()> {
        let m = encode(to, ns, &v.to_string());
        self.tls.write_all(&(m.len() as u32).to_be_bytes())?;
        self.tls.write_all(&m)?;
        self.tls.flush()?;
        Ok(())
    }

    fn ask(&mut self, to: &str, ns: &str, mut v: Value) -> Result<u64> {
        self.request += 1;
        v["requestId"] = json!(self.request);
        self.send(to, ns, v)?;
        Ok(self.request)
    }

    /// Start the player on the device and wait for it.
    fn launch(&mut self) -> Result<()> {
        (self.app, self.media) = (None, None);
        self.ask("receiver-0", NS_RECEIVER, json!({ "type": "LAUNCH", "appId": RECEIVER }))?;
        let t = Instant::now();
        while self.app.is_none() {
            if t.elapsed() > Duration::from_secs(15) {
                bail!("its player didn't start");
            }
            self.read()?;
        }
        Ok(())
    }

    /// Whatever has arrived.
    fn read(&mut self) -> Result<()> {
        let mut b = [0u8; 8192];
        match self.tls.read(&mut b) {
            Ok(0) => bail!("The device closed the connection"),
            Ok(n) => {
                self.inbox.extend_from_slice(&b[..n]);
                self.heard = Instant::now();
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(anyhow::Error::from(e).context("The device closed the connection")),
        }
        while self.inbox.len() >= 4 {
            let n = u32::from_be_bytes([self.inbox[0], self.inbox[1], self.inbox[2], self.inbox[3]]) as usize;
            if n > 256 * 1024 {
                bail!("not a Chromecast");
            }
            if self.inbox.len() < 4 + n {
                break;
            }
            let m: Vec<u8> = self.inbox.drain(..4 + n).skip(4).collect();
            if let Some((from, ns, text)) = decode(&m) {
                let v = serde_json::from_str(&text).unwrap_or(Value::Null);
                self.take(&from, &ns, &v)?;
            }
        }
        Ok(())
    }

    fn take(&mut self, from: &str, ns: &str, v: &Value) -> Result<()> {
        let kind = v["type"].as_str().unwrap_or_default();
        match (ns, kind) {
            (NS_HEARTBEAT, "PING") => self.send(from, NS_HEARTBEAT, json!({ "type": "PONG" }))?,
            (NS_CONNECTION, "CLOSE") if self.app.as_ref().is_some_and(|a| a.0 == from) => self.gone(),
            (NS_RECEIVER, "LAUNCH_ERROR") => bail!("its player didn't start: {}", v["reason"].as_str().unwrap_or("no reason")),
            (NS_RECEIVER, "RECEIVER_STATUS") => {
                if let Some(l) = v.pointer("/status/volume/level").and_then(Value::as_f64) {
                    let muted = v.pointer("/status/volume/muted").and_then(Value::as_bool).unwrap_or(false);
                    self.now.volume = Some(if muted { 0.0 } else { l as f32 });
                }
                let apps = v.pointer("/status/applications").and_then(Value::as_array).cloned().unwrap_or_default();
                let ours = apps.iter().find(|a| a["appId"] == RECEIVER).and_then(|a| Some((a["transportId"].as_str()?.to_string(), a["sessionId"].as_str()?.to_string())));
                match (ours, &self.app) {
                    (Some(a), None) => {
                        self.send(&a.0, NS_CONNECTION, json!({ "type": "CONNECT", "origin": {} }))?;
                        self.app = Some(a);
                    }
                    (Some(a), Some(b)) if a != *b => self.gone(),
                    (None, Some(_)) => self.gone(),
                    _ => {}
                }
            }
            (NS_MEDIA, "MEDIA_STATUS") => {
                let s = &v["status"][0];
                let Some(id) = s["mediaSessionId"].as_u64() else { return Ok(()) };
                if let Some(l) = self.loading {
                    if v["requestId"].as_u64() != Some(l) {
                        return Ok(());
                    }
                    (self.loading, self.media) = (None, Some(id));
                }
                if self.media != Some(id) {
                    // Someone else's song took its place.
                    if self.media.is_some_and(|m| id > m) {
                        self.now.doing = Doing::Gone;
                    }
                    return Ok(());
                }
                self.now.doing = match s["playerState"].as_str().unwrap_or_default() {
                    "PLAYING" => Doing::Playing,
                    "PAUSED" => Doing::Paused,
                    "IDLE" => Doing::Gone,
                    _ => Doing::Unknown,
                };
                self.now.at = (self.now.doing == Doing::Playing).then(|| s["currentTime"].as_f64()).flatten();
            }
            (NS_MEDIA, "LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST") if self.loading.is_some() && v["requestId"].as_u64() == self.loading => {
                bail!("The device couldn't play the stream");
            }
            _ => {}
        }
        Ok(())
    }

    fn gone(&mut self) {
        (self.app, self.media, self.loading, self.now.doing) = (None, None, None, Doing::Gone);
    }
}

impl Device for Cast {
    fn mime(&self) -> &'static str {
        "audio/wav"
    }

    fn load(&mut self, url: &str) -> Result<()> {
        if self.app.is_none() {
            // Left alone for a while, it goes back to its clock.
            self.launch()?;
        }
        let (to, session) = self.app.clone().context("no player")?;
        let art = url.rsplit_once('/').map(|(dir, _)| format!("{dir}/tarn.png")).unwrap_or_default();
        let media = json!({
            "contentId": url, "contentType": "audio/wav", "streamType": "LIVE",
            "metadata": { "metadataType": 0, "title": "Tarn", "images": [{ "url": art }] },
        });
        let id = self.ask(&to, NS_MEDIA, json!({ "type": "LOAD", "sessionId": session, "media": media, "autoplay": true }))?;
        self.loading = Some(id);
        (self.now.doing, self.now.at) = (Doing::Unknown, None);
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if let (Some((to, _)), Some(id)) = (self.app.clone(), self.media) {
            self.ask(&to, NS_MEDIA, json!({ "type": "PAUSE", "mediaSessionId": id }))?;
        }
        Ok(())
    }

    fn set_volume(&mut self, v: f32) -> Result<()> {
        self.ask("receiver-0", NS_RECEIVER, json!({ "type": "SET_VOLUME", "volume": { "level": v, "muted": false } }))?;
        Ok(())
    }

    fn poll(&mut self) -> Result<Report> {
        if self.pinged.elapsed() > Duration::from_secs(5) {
            self.pinged = Instant::now();
            self.send("receiver-0", NS_HEARTBEAT, json!({ "type": "PING" }))?;
        }
        if self.heard.elapsed() > Duration::from_secs(20) {
            bail!("The device stopped answering");
        }
        if self.asked.elapsed() > Duration::from_secs(2) && self.loading.is_none() {
            self.asked = Instant::now();
            if let Some((to, _)) = self.app.clone() {
                self.ask(&to, NS_MEDIA, json!({ "type": "GET_STATUS" }))?;
            }
        }
        self.now.at = None;
        self.read()?;
        Ok(self.now)
    }

    fn close(&mut self) {
        if let Some((to, session)) = self.app.clone() {
            let _ = self.ask("receiver-0", NS_RECEIVER, json!({ "type": "STOP", "sessionId": session }));
            let _ = self.send(&to, NS_CONNECTION, json!({ "type": "CLOSE" }));
        }
        let _ = self.send("receiver-0", NS_CONNECTION, json!({ "type": "CLOSE" }));
        self.tls.conn.send_close_notify();
        let _ = self.tls.flush();
    }
}

/// Cast devices show a certificate they made themselves, for no name, so there
/// is nothing to compare it with. Only addresses of the local network that
/// answered the search are connected to.
#[derive(Debug)]
struct OwnCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for OwnCert {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

// ---- CastMessage: 1 version, 2 source, 3 destination, 4 namespace,
// 5 payload type (0 = text), 6 text. ------------------------------------------

fn varint(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn encode(to: &str, ns: &str, text: &str) -> Vec<u8> {
    let mut m = vec![0x08, 0];
    for (field, s) in [(2, "sender-0"), (3, to), (4, ns)] {
        m.push(field << 3 | 2);
        varint(&mut m, s.len());
        m.extend(s.as_bytes());
    }
    m.extend([0x28, 0, 0x32]);
    varint(&mut m, text.len());
    m.extend(text.as_bytes());
    m
}

/// Sender, namespace and text.
fn decode(m: &[u8]) -> Option<(String, String, String)> {
    let mut at = 0;
    let num = |at: &mut usize| -> Option<u64> {
        let (mut n, mut shift) = (0u64, 0);
        loop {
            let b = *m.get(*at)?;
            *at += 1;
            n |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(n);
            }
            shift += 7;
            if shift > 56 {
                return None;
            }
        }
    };
    let (mut from, mut ns, mut text) = (String::new(), String::new(), String::new());
    while at < m.len() {
        let key = num(&mut at)?;
        match key & 7 {
            0 => {
                num(&mut at)?;
            }
            2 => {
                let n = num(&mut at)? as usize;
                let s = m.get(at..at.checked_add(n)?)?;
                at += n;
                let into = match key >> 3 {
                    2 => &mut from,
                    4 => &mut ns,
                    6 => &mut text,
                    _ => continue,
                };
                *into = String::from_utf8_lossy(s).into_owned();
            }
            _ => return None,
        }
    }
    Some((from, ns, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_envelope() {
        let long = "x".repeat(300);
        let m = encode("receiver-0", NS_RECEIVER, &long);
        assert_eq!(decode(&m), Some(("sender-0".into(), NS_RECEIVER.into(), long)));
        for n in 0..m.len() {
            let _ = decode(&m[..n]);
        }
        // Known bytes: version 0, then the sender.
        assert_eq!(&m[..12], b"\x08\x00\x12\x08sender-0");
    }
}
