//! Plays a video on a television in the house, by DLNA, which most of them know.
//!
//! The television fetches the video from a small server here, which reads it from Telegram as it
//! goes, as the player does. Only that one device is answered, and only at an address that cannot
//! be guessed. What a device says about itself is not trusted: it may only point at itself.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;

use crate::stream::{Hub, Stream};
use crate::web::Web;

const SERVICE: &str = "urn:schemas-upnp-org:service:AVTransport:1";

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    control: String,
    ip: Ipv4Addr,
}

/// What there is to show.
pub struct Show {
    pub hub: Arc<Hub>,
    pub file: i32,
    pub size: u64,
    pub seconds: i64,
    pub title: String,
    pub file_name: String,
    /// Where to start, in seconds.
    pub from: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub time: f64,
    pub duration: f64,
    pub playing: bool,
    /// The television has begun.
    pub begun: bool,
    pub over: bool,
    pub error: Option<String>,
}

enum Order {
    Play,
    Pause,
    Seek(f64),
}

/// A video playing elsewhere. Dropping it stops that.
pub struct Session {
    pub device: String,
    now: Arc<Mutex<Now>>,
    orders: Sender<Order>,
}

impl Session {
    pub fn now(&self) -> Now {
        self.now.lock().clone()
    }

    pub fn pause(&self, on: bool) {
        self.now.lock().playing = !on;
        let _ = self.orders.send(if on { Order::Pause } else { Order::Play });
    }

    pub fn seek(&self, to: f64) {
        self.now.lock().time = to;
        let _ = self.orders.send(Order::Seek(to));
    }

    pub fn start(device: &Device, show: Show, wake: impl Fn() + Send + 'static) -> Result<Session, String> {
        let (orders, todo) = crossbeam_channel::unbounded();
        let now = Arc::new(Mutex::new(Now { time: show.from, duration: show.seconds as f64, playing: true, ..Default::default() }));
        let (d, n) = (device.clone(), now.clone());
        let server = Server::start(d.ip, &show)?;
        let r = std::thread::Builder::new().name("cast".into()).spawn(move || {
            if let Err(e) = conduct(&d, &server, &show, &todo, &n, &wake) {
                log::warn!("cast: {e}");
                n.lock().error = Some(e);
                wake();
            }
            let _ = order(&Web::near(), &d, "Stop", "");
        });
        r.map_err(|e| e.to_string())?;
        Ok(Session { device: device.name.clone(), now, orders })
    }
}

fn conduct(d: &Device, server: &Server, show: &Show, todo: &Receiver<Order>, now: &Mutex<Now>, wake: &dyn Fn()) -> Result<(), String> {
    let web = Web::near();
    let about = escape(&format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"><item id=\"0\" parentID=\"-1\" restricted=\"1\"><dc:title>{}</dc:title><upnp:class>object.item.videoItem</upnp:class><res protocolInfo=\"http-get:*:{}:DLNA.ORG_OP=01\" size=\"{}\">{}</res></item></DIDL-Lite>",
        escape(&show.title), kind(&show.file_name), show.size, server.address
    ));
    order(&web, d, "SetAVTransportURI", &format!("<CurrentURI>{}</CurrentURI><CurrentURIMetaData>{about}</CurrentURIMetaData>", server.address))?;
    order(&web, d, "Play", "<Speed>1</Speed>")?;
    let begun = Instant::now();
    // Most televisions take a jump only once the picture is there.
    let mut first = (show.from > 5.0).then_some(show.from);
    let mut silent = 0;
    loop {
        match todo.recv_timeout(Duration::from_millis(1000)) {
            Ok(Order::Play) => drop(order(&web, d, "Play", "<Speed>1</Speed>")?),
            Ok(Order::Pause) => drop(order(&web, d, "Pause", "")?),
            Ok(Order::Seek(mut to)) => {
                // Only the last of several counts, as when the bar is dragged.
                while let Ok(Order::Seek(t)) = todo.try_recv() {
                    to = t;
                }
                first = None;
                let _ = seek(&web, d, to);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        let state = order(&web, d, "GetTransportInfo", "").map(|x| tag(&x, "CurrentTransportState").unwrap_or_default());
        let place = order(&web, d, "GetPositionInfo", "");
        let (Ok(state), Ok(place)) = (state, place) else {
            silent += 1;
            if silent > 8 {
                return Err("The television does not answer any more.".into());
            }
            continue;
        };
        silent = 0;
        let mut n = now.lock();
        let was = n.clone();
        let playing = state == "PLAYING";
        if playing && !n.begun {
            n.begun = true;
        }
        if let Some(to) = first.filter(|_| playing) {
            drop(n);
            first = None;
            let _ = seek(&web, d, to);
            continue;
        }
        if matches!(state.as_str(), "STOPPED" | "NO_MEDIA_PRESENT") {
            if n.begun {
                n.over = true;
                drop(n);
                wake();
                return Ok(());
            }
            if begun.elapsed() > Duration::from_secs(40) {
                return Err("The television did not start. It may not know this kind of video.".into());
            }
        }
        if state != "TRANSITIONING" && n.begun {
            n.playing = playing;
            if let Some(t) = tag(&place, "RelTime").and_then(|t| seconds(&t)) {
                n.time = t;
            }
        }
        if let Some(t) = tag(&place, "TrackDuration").and_then(|t| seconds(&t)).filter(|t| *t > 0.0) {
            n.duration = t;
        }
        if *n != was {
            drop(n);
            wake();
        }
    }
}

fn seek(web: &Web, d: &Device, to: f64) -> Result<String, String> {
    let s = to.max(0.0) as u64;
    order(web, d, "Seek", &format!("<Unit>REL_TIME</Unit><Target>{:02}:{:02}:{:02}</Target>", s / 3600, s / 60 % 60, s % 60))
}

/// Tells the device something, and returns its answer.
fn order(web: &Web, d: &Device, what: &str, with: &str) -> Result<String, String> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{what} xmlns:u=\"{SERVICE}\"><InstanceID>0</InstanceID>{with}</u:{what}></s:Body></s:Envelope>"
    );
    let action = format!("\"{SERVICE}#{what}\"");
    let r = web.ask(&d.control, &[("Content-Type", "text/xml; charset=\"utf-8\""), ("SOAPAction", &action)], Some(&body), 1 << 18)?;
    let text = String::from_utf8_lossy(&r.body).into_owned();
    if (200..300).contains(&r.code) {
        return Ok(text);
    }
    let why = tag(&text, "errorDescription").unwrap_or_default();
    log::info!("cast: {what} gave {} {why}", r.code);
    Err(if why.is_empty() { format!("The television refused ({}).", r.code) } else { format!("The television says: {why}") })
}

// Finding them.

/// The televisions that answer within a few seconds.
pub fn find() -> Vec<Device> {
    let Ok(s) = UdpSocket::bind((here(Ipv4Addr::new(239, 255, 255, 250)).unwrap_or(Ipv4Addr::UNSPECIFIED), 0)) else { return vec![] };
    let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = s.set_multicast_ttl_v4(2);
    let ask = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {SERVICE}\r\n\r\n");
    let begun = Instant::now();
    let (mut asked, mut seen, mut out) = (0, vec![], vec![]);
    let web = Web::near();
    while begun.elapsed() < Duration::from_millis(3500) {
        // Said three times, since any one of them may be lost.
        if asked < 3 && begun.elapsed() > Duration::from_millis(400 * asked) {
            asked += 1;
            let _ = s.send_to(ask.as_bytes(), "239.255.255.250:1900");
        }
        let mut b = [0; 4096];
        let Ok((n, SocketAddr::V4(from))) = s.recv_from(&mut b) else { continue };
        let Some(at) = location(&String::from_utf8_lossy(&b[..n]), *from.ip()) else { continue };
        if seen.contains(&at) || seen.len() > 30 {
            continue;
        }
        seen.push(at.clone());
        let Ok(r) = web.ask(&at, &[], None, 1 << 19) else { continue };
        if let Some(d) = describe(&String::from_utf8_lossy(&r.body), &at, *from.ip()) {
            out.push(d);
        }
    }
    out.sort_by(|a: &Device, b| a.name.cmp(&b.name));
    out
}

/// This computer's own address on the way to another.
fn here(to: Ipv4Addr) -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((to, 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Where a device's description is, if it is on the device itself and that is in the house.
fn location(answer: &str, from: Ipv4Addr) -> Option<String> {
    let at = answer.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("location")))?.1.trim();
    (near(from) && host(at)? == from.to_string()).then(|| at.to_string())
}

fn near(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || cfg!(test) && ip.is_loopback()
}

fn host(url: &str) -> Option<&str> {
    url.strip_prefix("http://")?.split(['/', '?', '#']).next()?.split(':').next()
}

fn describe(xml: &str, at: &str, ip: Ipv4Addr) -> Option<Device> {
    let service = xml.split("<service>").skip(1).find(|s| tag(s, "serviceType").is_some_and(|t| t.contains(":AVTransport:")))?;
    let path = tag(service, "controlURL")?;
    let root = at.find('/').and_then(|i| at[i + 2..].find('/').map(|j| &at[..i + 2 + j])).unwrap_or(at);
    let control = if path.starts_with("http://") { path } else { format!("{root}/{}", path.trim_start_matches('/')) };
    if host(&control)? != ip.to_string() {
        return None;
    }
    let name: String = tag(xml, "friendlyName").unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect();
    Some(Device { name: if name.trim().is_empty() { ip.to_string() } else { name }, control, ip })
}

/// What stands in the first `<name>` or `<x:name>`.
fn tag(xml: &str, name: &str) -> Option<String> {
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = rest.find('>')?;
        let head = &rest[..end];
        let is = head.split_whitespace().next().is_some_and(|t| t == name || t.rsplit_once(':').is_some_and(|(_, t)| t == name));
        if is && !head.ends_with('/') {
            let body = &rest[end + 1..];
            return Some(unescape(body[..body.find("</")?].trim()));
        }
    }
    None
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// "1:02:03.5" in seconds.
fn seconds(t: &str) -> Option<f64> {
    let mut all = 0.0;
    let parts: Vec<&str> = t.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    for p in parts {
        all = all * 60.0 + p.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)?;
    }
    Some(all)
}

fn kind(file: &str) -> &'static str {
    match file.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" => "video/mp2t",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    }
}

// The server.

struct Server {
    address: String,
    inner: Arc<Serving>,
}

struct Serving {
    path: String,
    allowed: Ipv4Addr,
    hub: Arc<Hub>,
    file: i32,
    size: u64,
    seconds: u64,
    kind: &'static str,
    over: AtomicBool,
    guests: AtomicUsize,
    streams: Mutex<Vec<Weak<Stream>>>,
}

impl Server {
    fn start(to: Ipv4Addr, show: &Show) -> Result<Server, String> {
        let ip = here(to).ok_or("This computer is not on a network.")?;
        let listener = TcpListener::bind((ip, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        // Two hashers, each with keys of its own from the system's randomness.
        use std::hash::{BuildHasher, RandomState};
        let secret = format!("{:016x}{:016x}", RandomState::new().hash_one(port), RandomState::new().hash_one(Instant::now()));
        let end = show.file_name.rsplit_once('.').map(|e| e.1).filter(|e| e.len() < 5 && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("mp4");
        let path = format!("/{secret}/video.{end}");
        let inner = Arc::new(Serving {
            path: path.clone(),
            allowed: to,
            hub: show.hub.clone(),
            file: show.file,
            size: show.size,
            seconds: show.seconds.max(0) as u64,
            kind: kind(&show.file_name),
            over: AtomicBool::new(false),
            guests: AtomicUsize::new(0),
            streams: Mutex::new(vec![]),
        });
        let weak = Arc::downgrade(&inner);
        let run = move || {
            for c in listener.incoming() {
                let Some(s) = weak.upgrade().filter(|s| !s.over.load(Ordering::Acquire)) else { return };
                let Ok(c) = c else { continue };
                let known = c.peer_addr().is_ok_and(|a| a.ip() == IpAddr::V4(s.allowed));
                if !known || s.guests.load(Ordering::Acquire) >= 8 {
                    continue;
                }
                s.guests.fetch_add(1, Ordering::AcqRel);
                std::thread::spawn(move || {
                    if let Err(e) = s.answer(c) {
                        log::debug!("cast: {e}");
                    }
                    s.guests.fetch_sub(1, Ordering::AcqRel);
                });
            }
        };
        std::thread::Builder::new().name("cast server".into()).spawn(run).map_err(|e| e.to_string())?;
        Ok(Server { address: format!("http://{ip}:{port}{path}"), inner })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.inner.over.store(true, Ordering::Release);
        for s in self.inner.streams.lock().iter().filter_map(Weak::upgrade) {
            s.cancel();
        }
        // One last knock, so the one who waits at the door sees that it is over.
        if let Some(a) = self.address.strip_prefix("http://").and_then(|a| a.split('/').next()).and_then(|a| a.parse().ok()) {
            let _ = TcpStream::connect_timeout(&a, Duration::from_millis(300));
        }
    }
}

impl Serving {
    fn answer(&self, mut c: TcpStream) -> std::io::Result<()> {
        c.set_read_timeout(Some(Duration::from_secs(10)))?;
        // A paused television stops reading for as long as it likes.
        c.set_write_timeout(Some(Duration::from_secs(3600)))?;
        let mut head = BufReader::new(c.try_clone()?.take(16 * 1024));
        let (mut first, mut line, mut range) = (String::new(), String::new(), None);
        head.read_line(&mut first)?;
        loop {
            line.clear();
            if head.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("range")) {
                let _ = k;
                range = Some(v.trim().to_string());
            }
        }
        let mut words = first.split_whitespace();
        let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        if path != self.path || !matches!(method, "GET" | "HEAD") {
            return c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        let Some((from, to)) = stretch(range.as_deref(), self.size) else {
            return c.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", self.size).as_bytes());
        };
        let mut h = if range.is_some() { format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n", to - 1, self.size) } else { "HTTP/1.1 200 OK\r\n".into() };
        h += &format!("Content-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\ntransferMode.dlna.org: Streaming\r\ncontentFeatures.dlna.org: DLNA.ORG_OP=01\r\nConnection: close\r\n\r\n", self.kind, to - from);
        c.write_all(h.as_bytes())?;
        if method == "HEAD" {
            return Ok(());
        }
        let Some(s) = Stream::open(&self.hub, self.file, self.seconds, false).map(Arc::new) else { return Ok(()) };
        {
            let mut all = self.streams.lock();
            all.retain(|s| s.strong_count() > 0);
            all.push(Arc::downgrade(&s));
        }
        s.seek(from as i64);
        let (mut left, mut buf) = (to - from, vec![0; 256 * 1024]);
        while left > 0 && !self.over.load(Ordering::Acquire) {
            let most = buf.len().min(left as usize);
            let n = s.read(&mut buf[..most]);
            if n <= 0 {
                break;
            }
            c.write_all(&buf[..n as usize])?;
            left -= n as u64;
        }
        Ok(())
    }
}

/// The bytes a `Range` line asks for, the end not included. `None` when there are none such.
fn stretch(range: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let Some((a, b)) = range.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split(',').next()).and_then(|r| r.split_once('-')) else {
        return Some((0, size));
    };
    let (from, to) = match (a.trim(), b.trim()) {
        ("", n) => (size.saturating_sub(n.parse().ok()?), size),
        (a, "") => (a.parse().ok()?, size),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.saturating_add(1).min(size)),
    };
    (from < to).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Source;
    use serde_json::json;

    struct Nobody;
    impl Source for Nobody {
        fn download(&self, _: i32, _: u64, _: u64, _: Box<dyn FnOnce(String) + Send>) {}
        fn on_disk(&self, _: i32, _: u64) -> u64 {
            0
        }
    }

    const ME: Ipv4Addr = Ipv4Addr::LOCALHOST;

    fn show(name: &str) -> (Show, std::path::PathBuf, Vec<u8>) {
        let bytes: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let path = std::env::temp_dir().join(format!("tmplayer-cast-{name}-{}", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let hub = Arc::new(Hub::default());
        hub.connect(Arc::new(Nobody));
        hub.absorb(&json!({"id": 3, "size": bytes.len(), "local": {"path": path.to_string_lossy(), "is_downloading_completed": true}}));
        let s = Show { hub, file: 3, size: bytes.len() as u64, seconds: 100, title: "A & B".into(), file_name: "clip.mkv".into(), from: 30.0 };
        (s, path, bytes)
    }

    fn fetch(address: &str, head: &str) -> (String, Vec<u8>) {
        let rest = address.strip_prefix("http://").unwrap();
        let (at, path) = rest.split_once('/').unwrap();
        let mut c = TcpStream::connect(at).unwrap();
        c.write_all(format!("GET /{path} HTTP/1.1\r\n{head}\r\n").as_bytes()).unwrap();
        let mut all = vec![];
        let _ = c.read_to_end(&mut all);
        let i = all.windows(4).position(|w| w == b"\r\n\r\n").map_or(all.len(), |i| i + 4);
        (String::from_utf8_lossy(&all[..i]).into_owned(), all[i..].to_vec())
    }

    #[test]
    fn the_server_gives_the_video_to_one_address_only() {
        let (show, path, bytes) = show("serve");
        let s = Server::start(ME, &show).unwrap();
        let (h, b) = fetch(&s.address, "");
        assert!(h.starts_with("HTTP/1.1 200") && h.contains("video/x-matroska") && b == bytes);
        let (h, b) = fetch(&s.address, "Range: bytes=650000-\r\n");
        assert!(h.contains("206") && h.contains("bytes 650000-699999/700000") && b == bytes[650_000..]);
        assert!(fetch(&s.address, "Range: bytes=800000-\r\n").0.contains("416"));
        assert!(fetch(&s.address.replace("/video", "/other"), "").0.contains("404"));
        let door = s.address.clone();
        drop(s);
        std::thread::sleep(Duration::from_millis(100));
        let at: SocketAddr = door[7..].split('/').next().unwrap().parse().unwrap();
        assert!(TcpStream::connect_timeout(&at, Duration::from_millis(300)).is_err(), "it closes");
        let _ = std::fs::remove_file(path);
    }

    /// A television of our own: it takes orders, and says where it is.
    #[test]
    fn a_television_plays_jumps_and_ends() {
        let (show, path, _) = show("play");
        let l = TcpListener::bind((ME, 0)).unwrap();
        let control = format!("http://127.0.0.1:{}/control", l.local_addr().unwrap().port());
        let heard = Arc::new(Mutex::new(vec![]));
        let h = heard.clone();
        std::thread::spawn(move || {
            let (mut at, mut asked) = ("0:00:00".to_string(), 0);
            for c in l.incoming().flatten() {
                let mut c = c;
                let mut r = BufReader::new(c.try_clone().unwrap());
                let (mut what, mut n) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let low = line.to_lowercase();
                    if low.starts_with("soapaction") {
                        what = line.split('#').nth(1).unwrap().trim_end().trim_end_matches('"').into();
                    }
                    if let Some(v) = low.strip_prefix("content-length:") {
                        n = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; n];
                r.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let answer = match what.as_str() {
                    "Seek" => {
                        at = tag(&body, "Target").unwrap();
                        String::new()
                    }
                    "GetTransportInfo" => {
                        asked += 1;
                        format!("<CurrentTransportState>{}</CurrentTransportState>", if asked < 4 { "PLAYING" } else { "STOPPED" })
                    }
                    "GetPositionInfo" => format!("<TrackDuration>0:01:40</TrackDuration><RelTime>{at}</RelTime>"),
                    _ => String::new(),
                };
                if !what.starts_with("Get") {
                    h.lock().push((what, body));
                }
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            }
        });
        let tv = Device { name: "Test".into(), control, ip: ME };
        let s = Session::start(&tv, show, || {}).unwrap();
        let begun = Instant::now();
        let mut best = 0.0f64;
        while !s.now().over && begun.elapsed() < Duration::from_secs(15) {
            best = best.max(s.now().time);
            std::thread::sleep(Duration::from_millis(50));
        }
        let end = s.now();
        assert!(end.over && end.begun && end.error.is_none(), "{end:?}");
        assert_eq!((best, end.duration), (30.0, 100.0));
        let all = heard.lock();
        let names: Vec<&str> = all.iter().map(|h| h.0.as_str()).collect();
        assert!(names.starts_with(&["SetAVTransportURI", "Play", "Seek"]), "{names:?}");
        // The title is escaped once for its own text, and once more for travelling inside.
        assert!(all[0].1.contains("A &amp;amp; B") && all[0].1.contains("/video.mkv</CurrentURI>"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn devices_are_read_with_care() {
        let ip = Ipv4Addr::new(192, 168, 1, 9);
        let at = "http://192.168.1.9:80/d.xml";
        let say = |l: &str| format!("HTTP/1.1 200 OK\r\nLocation: {l}\r\n\r\n");
        assert_eq!(location(&say(at), ip).as_deref(), Some(at));
        assert_eq!(location(&say("http://example.org/d.xml"), ip), None);
        assert_eq!(location(&say("http://8.8.8.8/d.xml"), Ipv4Addr::new(8, 8, 8, 8)), None);
        let xml = |c: &str| format!("<root><friendlyName>TV &amp; co</friendlyName><service><serviceType>urn:x:RenderingControl:1</serviceType><controlURL>/no</controlURL></service><service><serviceType>{SERVICE}</serviceType><controlURL>{c}</controlURL></service></root>");
        let d = describe(&xml("/av/control"), at, ip).unwrap();
        assert_eq!((d.name.as_str(), d.control.as_str()), ("TV & co", "http://192.168.1.9:80/av/control"));
        assert!(describe(&xml("http://192.168.1.1/admin"), at, ip).is_none(), "it points at another machine");
        for bad in ["", "<", "<service>", "<service><serviceType>", "<friendlyName/>", "</><>>>"] {
            assert!(describe(bad, at, ip).is_none(), "{bad}");
            assert!(tag(bad, "friendlyName").is_none());
        }
    }

    #[test]
    fn times_and_stretches() {
        assert_eq!((seconds("1:02:03"), seconds("0:00:01.5")), (Some(3723.0), Some(1.5)));
        for bad in ["NOT_IMPLEMENTED", "", "1:2", "a:b:c", "0:-1:0", "0:0:inf"] {
            assert_eq!(seconds(bad), None, "{bad}");
        }
        assert_eq!(stretch(None, 10), Some((0, 10)));
        assert_eq!(stretch(Some("bytes=2-4"), 10), Some((2, 5)));
        assert_eq!(stretch(Some("bytes=-3"), 10), Some((7, 10)));
        assert_eq!(stretch(Some("bytes=4-99999999999999999999"), 10), None);
        assert_eq!((stretch(Some("bytes=10-"), 10), stretch(Some("bytes=5-2"), 10), stretch(Some("rubbish"), 10)), (None, None, Some((0, 10))));
    }
}
