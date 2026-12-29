//! BLUEORB_DISCORD_NAT_V1 — connexion à un salon SANS redirection de port manuelle (std uniquement).
//!
//! Chaîne de secours, essayée dans cet ordre par le joiner :
//!   1. candidats TCP directs : IP LAN (même réseau), IPv6 global, IPv4 publique + port ouvert par UPnP (côté hôte)
//!   2. perçage de NAT UDP (hole punching) : l'hôte et le joiner se découvrent leur adresse publique par STUN, se
//!      l'échangent par un canal de signalisation public (ntfy.sh, HTTP, sans compte), puis s'envoient des paquets en
//!      même temps ; un flux fiable (ARQ maison : fenêtre, ACK + SACK, retransmission) est tunnelé par-dessus et exposé
//!      à `room::Connection::join` comme un simple `127.0.0.1:port` local.
//!   Pas de relais : si les deux NAT sont symétriques (ou CGNAT des deux côtés) la connexion échoue franchement.
//!
//! Le secret Discord (128 octets max) porte un `InviteToken` (≈ 40–90 octets, base64url).
//! Confidentialité : une requête STUN révèle l'IP publique (inhérent) ; le signal ntfy publie IP:port UDP du joiner
//! sur un sujet aléatoire de 64 bits, en HTTP clair. Aucun pseudo, aucun nom, aucune donnée de sauvegarde.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ───────────────────────────── utilitaires ─────────────────────────────

pub fn rand_u64() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.finish()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(B64[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(B64[n as usize & 63] as char);
        }
    }
    out
}

pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = B64.iter().position(|&b| b == c)? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ───────────────────────────── jeton d'invitation ─────────────────────────────

pub const TOKEN_PREFIX: &str = "BO1-";
/// Taille maximale d'un secret Discord.
pub const DISCORD_SECRET_MAX: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InviteToken {
    pub room_id: [u8; 8],
    /// port TCP du salon sur la machine de l'hôte (LAN / IPv6)
    pub tcp_port: u16,
    /// port UDP du tunnel sur la machine de l'hôte (LAN)
    pub udp_lan_port: u16,
    pub lan4: Option<Ipv4Addr>,
    /// IPv4 publique + port UDP public du tunnel
    pub pub4: Option<(Ipv4Addr, u16)>,
    /// port TCP public ouvert par UPnP (None = pas ouvert)
    pub tcp_open: Option<u16>,
    pub v6: Option<Ipv6Addr>,
    /// l'hôte écoute le canal de signalisation (nécessaire pour le perçage)
    pub signaling: bool,
    pub password: String,
}

impl InviteToken {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut flags = 0u8;
        if self.pub4.is_some() {
            flags |= 1;
        }
        if self.lan4.is_some() {
            flags |= 2;
        }
        if self.v6.is_some() {
            flags |= 4;
        }
        if self.tcp_open.is_some() {
            flags |= 8;
        }
        if !self.password.is_empty() {
            flags |= 16;
        }
        if self.signaling {
            flags |= 32;
        }
        let mut b = vec![1u8, flags];
        b.extend_from_slice(&self.room_id);
        b.extend_from_slice(&self.tcp_port.to_be_bytes());
        b.extend_from_slice(&self.udp_lan_port.to_be_bytes());
        if let Some((ip, port)) = self.pub4 {
            b.extend_from_slice(&ip.octets());
            b.extend_from_slice(&port.to_be_bytes());
        }
        if let Some(ip) = self.lan4 {
            b.extend_from_slice(&ip.octets());
        }
        if let Some(ip) = self.v6 {
            b.extend_from_slice(&ip.octets());
        }
        if let Some(p) = self.tcp_open {
            b.extend_from_slice(&p.to_be_bytes());
        }
        if !self.password.is_empty() {
            let pw = self.password.as_bytes();
            let n = pw.len().min(24);
            b.push(n as u8);
            b.extend_from_slice(&pw[..n]);
        }
        b
    }

    pub fn encode(&self) -> String {
        format!("{TOKEN_PREFIX}{}", b64_encode(&self.to_bytes()))
    }

    pub fn decode(text: &str) -> Option<InviteToken> {
        let t = text.trim();
        // tolère un lien « blueorb://join/BO1-… » ou du texte autour
        let start = t.find(TOKEN_PREFIX)?;
        let body: String = t[start + TOKEN_PREFIX.len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let b = b64_decode(&body)?;
        let mut i = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let s = b.get(i..i + n)?;
            i += n;
            Some(s)
        };
        let head = take(2)?;
        if head[0] != 1 {
            return None;
        }
        let flags = head[1];
        let mut t = InviteToken::default();
        t.room_id.copy_from_slice(take(8)?);
        t.tcp_port = u16::from_be_bytes(take(2)?.try_into().ok()?);
        t.udp_lan_port = u16::from_be_bytes(take(2)?.try_into().ok()?);
        if flags & 1 != 0 {
            let ip: [u8; 4] = take(4)?.try_into().ok()?;
            let port = u16::from_be_bytes(take(2)?.try_into().ok()?);
            t.pub4 = Some((Ipv4Addr::from(ip), port));
        }
        if flags & 2 != 0 {
            let ip: [u8; 4] = take(4)?.try_into().ok()?;
            t.lan4 = Some(Ipv4Addr::from(ip));
        }
        if flags & 4 != 0 {
            let ip: [u8; 16] = take(16)?.try_into().ok()?;
            t.v6 = Some(Ipv6Addr::from(ip));
        }
        if flags & 8 != 0 {
            t.tcp_open = Some(u16::from_be_bytes(take(2)?.try_into().ok()?));
        }
        if flags & 16 != 0 {
            let n = take(1)?[0] as usize;
            t.password = String::from_utf8(take(n)?.to_vec()).ok()?;
        }
        t.signaling = flags & 32 != 0;
        Some(t)
    }

    pub fn topic(&self) -> String {
        format!("blueorb-{}", hex(&self.room_id))
    }

    pub fn tcp_candidates(&self) -> Vec<SocketAddr> {
        let mut v = Vec::new();
        if let Some(ip) = self.lan4 {
            v.push(SocketAddr::new(IpAddr::V4(ip), self.tcp_port));
        }
        if let Some(ip) = self.v6 {
            v.push(SocketAddr::new(IpAddr::V6(ip), self.tcp_port));
        }
        if let (Some((ip, _)), Some(port)) = (self.pub4, self.tcp_open) {
            v.push(SocketAddr::new(IpAddr::V4(ip), port));
        }
        v
    }

    pub fn udp_candidates(&self) -> Vec<SocketAddr> {
        let mut v = Vec::new();
        if let Some(ip) = self.lan4 {
            v.push(SocketAddr::new(IpAddr::V4(ip), self.udp_lan_port));
        }
        if let Some((ip, port)) = self.pub4 {
            v.push(SocketAddr::new(IpAddr::V4(ip), port));
        }
        v
    }
}

// ───────────────────────────── STUN ─────────────────────────────

const STUN_COOKIE: u32 = 0x2112_A442;
pub const STUN_SERVERS: [&str; 3] = ["stun.l.google.com:19302", "stun.cloudflare.com:3478", "stun1.l.google.com:19302"];

pub fn stun_request(txid: &[u8; 12]) -> [u8; 20] {
    let mut r = [0u8; 20];
    r[0..2].copy_from_slice(&1u16.to_be_bytes()); // Binding Request
    r[4..8].copy_from_slice(&STUN_COOKIE.to_be_bytes());
    r[8..20].copy_from_slice(txid);
    r
}

pub fn is_stun_packet(buf: &[u8]) -> bool {
    buf.len() >= 20 && buf[4..8] == STUN_COOKIE.to_be_bytes() && buf[0] & 0xC0 == 0
}

pub fn parse_stun_response(buf: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if buf.len() < 20 || buf[0..2] != [0x01, 0x01] || buf[4..8] != STUN_COOKIE.to_be_bytes() || buf[8..20] != txid[..] {
        return None;
    }
    let total = (20 + u16::from_be_bytes([buf[2], buf[3]]) as usize).min(buf.len());
    let mut i = 20;
    let mut plain: Option<SocketAddr> = None;
    while i + 4 <= total {
        let ty = u16::from_be_bytes([buf[i], buf[i + 1]]);
        let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        let val = buf.get(i + 4..i + 4 + len)?;
        if (ty == 0x0020 || ty == 0x0001) && len >= 8 && val[1] == 1 {
            let (port, ip) = if ty == 0x0020 {
                let p = u16::from_be_bytes([val[2], val[3]]) ^ (STUN_COOKIE >> 16) as u16;
                let ip = u32::from_be_bytes([val[4], val[5], val[6], val[7]]) ^ STUN_COOKIE;
                (p, ip)
            } else {
                (u16::from_be_bytes([val[2], val[3]]), u32::from_be_bytes([val[4], val[5], val[6], val[7]]))
            };
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port);
            if ty == 0x0020 {
                return Some(addr);
            }
            plain = Some(addr);
        }
        i += 4 + len.div_ceil(4) * 4;
    }
    plain
}

#[derive(Debug, Clone, Default)]
pub struct StunResult {
    pub mapped: Option<SocketAddr>,
    /// deux serveurs voient des ports différents : NAT symétrique, le perçage échouera presque sûrement
    pub symmetric: bool,
}

/// Interroge jusqu'à deux serveurs STUN depuis `sock` (révèle l'IP publique, c'est inhérent à STUN).
pub fn stun_discover(sock: &UdpSocket) -> StunResult {
    let old = sock.read_timeout().ok().flatten();
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    let mut seen: Vec<SocketAddr> = Vec::new();
    for server in STUN_SERVERS {
        if seen.len() >= 2 {
            break;
        }
        let Some(target) = server.to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4())) else { continue };
        let mut txid = [0u8; 12];
        txid[..8].copy_from_slice(&rand_u64().to_be_bytes());
        txid[8..].copy_from_slice(&(rand_u64() as u32).to_be_bytes());
        for _try in 0..3 {
            if sock.send_to(&stun_request(&txid), target).is_err() {
                break;
            }
            let deadline = Instant::now() + Duration::from_millis(700);
            let mut buf = [0u8; 600];
            let mut got = None;
            while Instant::now() < deadline {
                if let Ok((n, from)) = sock.recv_from(&mut buf) {
                    if from == target {
                        if let Some(a) = parse_stun_response(&buf[..n], &txid) {
                            got = Some(a);
                            break;
                        }
                    }
                }
            }
            if let Some(a) = got {
                seen.push(a);
                break;
            }
        }
    }
    let _ = sock.set_read_timeout(old);
    StunResult { mapped: seen.first().copied(), symmetric: seen.len() >= 2 && seen[0].port() != seen[1].port() }
}

// ───────────────────────────── adresses locales ─────────────────────────────

/// IPv4 locale de sortie (aucun paquet envoyé : `connect` UDP ne fait que choisir la route).
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// IPv6 globale (2000::/3) si la machine en a une.
pub fn global_ipv6() -> Option<Ipv6Addr> {
    let s = UdpSocket::bind("[::]:0").ok()?;
    s.connect("[2001:4860:4860::8888]:9").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V6(ip) if ip.segments()[0] & 0xE000 == 0x2000 => Some(ip),
        _ => None,
    }
}

pub fn is_private_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private() || ip.is_loopback() || ip.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1])) || o[0] == 0
}

// ───────────────────────────── HTTP minimal (UPnP + signal) ─────────────────────────────

fn http_connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .min_by_key(|a| !a.is_ipv4())
        .ok_or_else(|| format!("{host}: pas d'adresse"))?;
    let s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("{host}:{port}: {e}"))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    Ok(s)
}

fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = body.windows(2).position(|w| w == b"\r\n") else { break };
        let size = usize::from_str_radix(std::str::from_utf8(&body[..eol]).unwrap_or("0").split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        body = &body[eol + 2..];
        if size == 0 || body.len() < size {
            out.extend_from_slice(&body[..body.len().min(size)]);
            break;
        }
        out.extend_from_slice(&body[..size]);
        body = body.get(size + 2..).unwrap_or(&[]);
    }
    out
}

/// Requête HTTP/1.1 `Connection: close`, renvoie (statut, corps).
pub fn http_request(host: &str, port: u16, method: &str, path: &str, extra_headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<(u16, String), String> {
    let mut s = http_connect(host, port, timeout)?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nUser-Agent: BlueOrb\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    s.write_all(body).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| "réponse HTTP vide".to_owned())?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut payload = raw[split + 4..].to_vec();
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        payload = decode_chunked(&payload);
    }
    Ok((status, String::from_utf8_lossy(&payload).to_string()))
}

fn split_http_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse().ok()?),
        None => (hostport.to_owned(), 80),
    };
    Some((host, port, path.to_owned()))
}

// ───────────────────────────── UPnP IGD ─────────────────────────────

fn xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&format!("</{tag}>"))? + s;
    Some(xml[s..e].trim())
}

/// Cherche `<service>` WANIPConnection / WANPPPConnection : (serviceType, controlURL).
pub fn parse_igd_description(xml: &str) -> Option<(String, String)> {
    let mut rest = xml;
    while let Some(i) = rest.find("<service>") {
        let end = rest[i..].find("</service>")? + i;
        let block = &rest[i..end];
        if let (Some(ty), Some(ctl)) = (xml_tag(block, "serviceType"), xml_tag(block, "controlURL")) {
            if ty.contains("WANIPConnection") || ty.contains("WANPPPConnection") {
                return Some((ty.to_owned(), ctl.to_owned()));
            }
        }
        rest = &rest[end..];
    }
    None
}

pub fn parse_ssdp_location(resp: &str) -> Option<String> {
    resp.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_owned())
    })
}

#[derive(Debug, Clone)]
pub struct Igd {
    host: String,
    port: u16,
    control_path: String,
    service: String,
    pub gateway: Ipv4Addr,
    pub local_ip: Ipv4Addr,
}

impl Igd {
    pub fn discover(wait: Duration) -> Result<Igd, String> {
        let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        sock.set_read_timeout(Some(Duration::from_millis(400))).map_err(|e| e.to_string())?;
        let mut found: Option<(String, Ipv4Addr)> = None;
        let deadline = Instant::now() + wait;
        let mut buf = [0u8; 2048];
        'outer: while Instant::now() < deadline && found.is_none() {
            for st in ["urn:schemas-upnp-org:device:InternetGatewayDevice:1", "upnp:rootdevice"] {
                let msg = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n");
                let _ = sock.send_to(msg.as_bytes(), "239.255.255.250:1900");
            }
            let round = Instant::now() + Duration::from_millis(900);
            while Instant::now() < round {
                if let Ok((n, from)) = sock.recv_from(&mut buf) {
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let (Some(loc), IpAddr::V4(gw)) = (parse_ssdp_location(&text), from.ip()) {
                        if text.contains("InternetGatewayDevice") {
                            found = Some((loc, gw));
                            break 'outer;
                        }
                    }
                }
            }
        }
        let (loc, gateway) = found.ok_or_else(|| "aucun routeur UPnP n'a répondu".to_owned())?;
        let (host, port, path) = split_http_url(&loc).ok_or_else(|| format!("LOCATION illisible : {loc}"))?;
        let (status, xml) = http_request(&host, port, "GET", &path, &[], b"", Duration::from_secs(3))?;
        if status != 200 {
            return Err(format!("description UPnP : HTTP {status}"));
        }
        let (service, control) = parse_igd_description(&xml).ok_or_else(|| "pas de service WANIPConnection".to_owned())?;
        let control_path = if control.starts_with("http://") { split_http_url(&control).map(|x| x.2).unwrap_or(control) } else if control.starts_with('/') { control } else { format!("/{control}") };
        let probe = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        probe.connect((gateway, 1900)).map_err(|e| e.to_string())?;
        let local_ip = match probe.local_addr().map_err(|e| e.to_string())?.ip() {
            IpAddr::V4(ip) => ip,
            _ => return Err("IP locale IPv6 ?".into()),
        };
        Ok(Igd { host, port, control_path, service, gateway, local_ip })
    }

    fn soap(&self, action: &str, args: &str) -> Result<String, String> {
        let body = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{svc}\">{args}</u:{action}></s:Body></s:Envelope>",
            svc = self.service
        );
        let soap_action = format!("\"{}#{action}\"", self.service);
        let (status, resp) = http_request(&self.host, self.port, "POST", &self.control_path, &[("Content-Type", "text/xml; charset=\"utf-8\""), ("SOAPAction", &soap_action)], body.as_bytes(), Duration::from_secs(4))?;
        if status == 200 {
            Ok(resp)
        } else {
            Err(format!("{action}: HTTP {status} code {}", xml_tag(&resp, "errorCode").unwrap_or("?")))
        }
    }

    pub fn external_ip(&self) -> Result<Ipv4Addr, String> {
        let r = self.soap("GetExternalIPAddress", "")?;
        xml_tag(&r, "NewExternalIPAddress").and_then(|s| s.parse().ok()).ok_or_else(|| "IP externe illisible".to_owned())
    }

    pub fn add_mapping(&self, proto: &str, ext: u16, internal: u16, desc: &str, lease: u32) -> Result<(), String> {
        let args = format!(
            "<NewRemoteHost></NewRemoteHost><NewExternalPort>{ext}</NewExternalPort><NewProtocol>{proto}</NewProtocol><NewInternalPort>{internal}</NewInternalPort><NewInternalClient>{}</NewInternalClient><NewEnabled>1</NewEnabled><NewPortMappingDescription>{desc}</NewPortMappingDescription><NewLeaseDuration>{lease}</NewLeaseDuration>",
            self.local_ip
        );
        self.soap("AddPortMapping", &args).map(|_| ())
    }

    pub fn delete_mapping(&self, proto: &str, ext: u16) -> Result<(), String> {
        self.soap("DeletePortMapping", &format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{ext}</NewExternalPort><NewProtocol>{proto}</NewProtocol>")).map(|_| ())
    }

    /// (client interne, port interne) si la redirection existe
    pub fn get_mapping(&self, proto: &str, ext: u16) -> Result<(String, u16), String> {
        let r = self.soap("GetSpecificPortMappingEntry", &format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{ext}</NewExternalPort><NewProtocol>{proto}</NewProtocol>"))?;
        let client = xml_tag(&r, "NewInternalClient").unwrap_or("").to_owned();
        let port = xml_tag(&r, "NewInternalPort").and_then(|s| s.parse().ok()).unwrap_or(0);
        Ok((client, port))
    }

    /// essaie `want`, `want+1`… ; renvoie le port externe obtenu
    pub fn map_first_free(&self, proto: &str, want: u16, internal: u16, desc: &str) -> Result<u16, String> {
        let mut last = String::new();
        for off in 0..6u16 {
            let ext = want.saturating_add(off);
            // certains routeurs refusent un bail > 0 ou = 0 : on essaie les deux
            for lease in [3600u32, 0] {
                match self.add_mapping(proto, ext, internal, desc, lease) {
                    Ok(()) => return Ok(ext),
                    Err(e) => last = e,
                }
            }
        }
        Err(last)
    }
}

// ───────────────────────────── ARQ fiable sur UDP ─────────────────────────────

pub const MSS: usize = 1100;
const WINDOW: usize = 256;
const MAGIC: [u8; 2] = [0xB0, 0x7A];
pub const K_PUNCH: u8 = 1;
pub const K_PUNCH_ACK: u8 = 2;
const K_DATA: u8 = 3;
const K_ACK: u8 = 4;
const K_FIN: u8 = 5;
const K_KEEP: u8 = 6;
const HDR: usize = 15;

pub fn encode_packet(kind: u8, conv: u32, seq: u32, ack: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(HDR + payload.len());
    p.extend_from_slice(&MAGIC);
    p.push(kind);
    p.extend_from_slice(&conv.to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ack.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

pub struct PacketView<'a> {
    pub kind: u8,
    pub conv: u32,
    pub seq: u32,
    pub ack: u32,
    pub payload: &'a [u8],
}

pub fn decode_packet(b: &[u8]) -> Option<PacketView<'_>> {
    if b.len() < HDR || b[0..2] != MAGIC {
        return None;
    }
    Some(PacketView {
        kind: b[2],
        conv: u32::from_be_bytes(b[3..7].try_into().ok()?),
        seq: u32::from_be_bytes(b[7..11].try_into().ok()?),
        ack: u32::from_be_bytes(b[11..15].try_into().ok()?),
        payload: &b[HDR..],
    })
}

struct Seg {
    seq: u32,
    data: Vec<u8>,
    fin: bool,
    sent: Option<Instant>,
    tx: u32,
    sacked: bool,
}

pub struct Arq {
    conv: u32,
    next_seq: u32,
    inflight: VecDeque<Seg>,
    out_buf: VecDeque<u8>,
    recv_next: u32,
    ooo: BTreeMap<u32, (bool, Vec<u8>)>,
    in_buf: Vec<u8>,
    ack_pending: bool,
    srtt_ms: f64,
    rttvar_ms: f64,
    rto: Duration,
    pub last_recv: Instant,
    last_send: Instant,
    fin_queued: bool,
    fin_enqueued: bool,
    peer_closed: bool,
    last_ack_seen: u32,
    dup_acks: u32,
    pub retransmits: u64,
}

impl Arq {
    pub fn new(conv: u32, now: Instant) -> Arq {
        Arq {
            conv,
            next_seq: 0,
            inflight: VecDeque::new(),
            out_buf: VecDeque::new(),
            recv_next: 0,
            ooo: BTreeMap::new(),
            in_buf: Vec::new(),
            ack_pending: false,
            srtt_ms: 0.0,
            rttvar_ms: 0.0,
            rto: Duration::from_millis(300),
            last_recv: now,
            last_send: now,
            fin_queued: false,
            fin_enqueued: false,
            peer_closed: false,
            last_ack_seen: 0,
            dup_acks: 0,
            retransmits: 0,
        }
    }

    pub fn conv(&self) -> u32 {
        self.conv
    }
    pub fn writable(&self) -> bool {
        self.out_buf.len() < 512 * 1024
    }
    pub fn write(&mut self, data: &[u8]) {
        self.out_buf.extend(data);
    }
    pub fn read(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.in_buf)
    }
    pub fn close(&mut self) {
        self.fin_queued = true;
    }
    pub fn peer_closed(&self) -> bool {
        self.peer_closed
    }
    pub fn dead(&self, now: Instant) -> bool {
        now.duration_since(self.last_recv) > Duration::from_secs(20)
    }

    fn sample_rtt(&mut self, rtt: Duration) {
        let ms = rtt.as_secs_f64() * 1000.0;
        if self.srtt_ms == 0.0 {
            self.srtt_ms = ms;
            self.rttvar_ms = ms / 2.0;
        } else {
            self.rttvar_ms = 0.75 * self.rttvar_ms + 0.25 * (self.srtt_ms - ms).abs();
            self.srtt_ms = 0.875 * self.srtt_ms + 0.125 * ms;
        }
        let rto = self.srtt_ms + 4.0 * self.rttvar_ms;
        self.rto = Duration::from_millis(rto.clamp(80.0, 2000.0) as u64);
    }

    fn process_ack(&mut self, ack: u32, sack: &[(u32, u16)], now: Instant) {
        while let Some(front) = self.inflight.front() {
            if front.seq < ack {
                let seg = self.inflight.pop_front().unwrap();
                if seg.tx == 1 {
                    if let Some(t) = seg.sent {
                        self.sample_rtt(now.duration_since(t));
                    }
                }
            } else {
                break;
            }
        }
        for &(start, len) in sack {
            for seg in self.inflight.iter_mut() {
                if seg.seq >= start && seg.seq < start + len as u32 {
                    seg.sacked = true;
                }
            }
        }
        if ack == self.last_ack_seen && !self.inflight.is_empty() {
            self.dup_acks += 1;
            if self.dup_acks == 3 {
                if let Some(f) = self.inflight.front_mut() {
                    f.sent = None; // retransmission rapide
                }
            }
        } else {
            self.last_ack_seen = ack;
            self.dup_acks = 0;
        }
    }

    /// Traite un datagramme déjà filtré (même `conv`).
    pub fn input(&mut self, pkt: &PacketView<'_>, now: Instant) {
        if pkt.conv != self.conv {
            return;
        }
        self.last_recv = now;
        match pkt.kind {
            K_DATA | K_FIN => {
                if pkt.seq >= self.recv_next && pkt.seq < self.recv_next + (WINDOW as u32) * 2 {
                    self.ooo.entry(pkt.seq).or_insert((pkt.kind == K_FIN, pkt.payload.to_vec()));
                    while let Some((fin, data)) = self.ooo.remove(&self.recv_next) {
                        self.recv_next += 1;
                        if fin {
                            self.peer_closed = true;
                        } else {
                            self.in_buf.extend_from_slice(&data);
                        }
                    }
                }
                self.ack_pending = true;
                self.process_ack(pkt.ack, &[], now);
            }
            K_ACK => {
                let mut sack = Vec::new();
                let p = pkt.payload;
                if let Some(&n) = p.first() {
                    for i in 0..n as usize {
                        if let Some(r) = p.get(1 + i * 6..7 + i * 6) {
                            sack.push((u32::from_be_bytes([r[0], r[1], r[2], r[3]]), u16::from_be_bytes([r[4], r[5]])));
                        }
                    }
                }
                self.process_ack(pkt.ack, &sack, now);
            }
            K_KEEP => self.process_ack(pkt.ack, &[], now),
            _ => {}
        }
    }

    fn sack_ranges(&self) -> Vec<(u32, u16)> {
        let mut out: Vec<(u32, u16)> = Vec::new();
        for &seq in self.ooo.keys() {
            match out.last_mut() {
                Some((s, l)) if *s + *l as u32 == seq => *l += 1,
                _ => out.push((seq, 1)),
            }
            if out.len() > 16 {
                break;
            }
        }
        out.truncate(16);
        out
    }

    /// Datagrammes à émettre maintenant.
    pub fn poll(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while self.inflight.len() < WINDOW && !self.out_buf.is_empty() {
            let n = self.out_buf.len().min(MSS);
            let data: Vec<u8> = self.out_buf.drain(..n).collect();
            self.inflight.push_back(Seg { seq: self.next_seq, data, fin: false, sent: None, tx: 0, sacked: false });
            self.next_seq += 1;
        }
        if self.fin_queued && !self.fin_enqueued && self.out_buf.is_empty() && self.inflight.len() < WINDOW {
            self.inflight.push_back(Seg { seq: self.next_seq, data: Vec::new(), fin: true, sent: None, tx: 0, sacked: false });
            self.next_seq += 1;
            self.fin_enqueued = true;
        }
        let rto = self.rto;
        let ack = self.recv_next;
        let mut emitted = 0;
        let mut retrans = 0u64;
        for seg in self.inflight.iter_mut() {
            if seg.sacked {
                continue;
            }
            let due = match seg.sent {
                None => true,
                Some(t) => now.duration_since(t) >= (rto * 2u32.saturating_pow(seg.tx.saturating_sub(1).min(4))).min(Duration::from_secs(3)),
            };
            if due && emitted < 160 {
                if seg.tx > 0 {
                    retrans += 1;
                }
                seg.sent = Some(now);
                seg.tx += 1;
                out.push(encode_packet(if seg.fin { K_FIN } else { K_DATA }, self.conv, seg.seq, ack, &seg.data));
                emitted += 1;
            }
        }
        self.retransmits += retrans;
        if self.ack_pending {
            let ranges = self.sack_ranges();
            let mut payload = vec![ranges.len() as u8];
            for (s, l) in ranges {
                payload.extend_from_slice(&s.to_be_bytes());
                payload.extend_from_slice(&l.to_be_bytes());
            }
            out.push(encode_packet(K_ACK, self.conv, 0, ack, &payload));
            self.ack_pending = false;
        }
        if !out.is_empty() {
            self.last_send = now;
        } else if now.duration_since(self.last_send) >= Duration::from_secs(2) {
            out.push(encode_packet(K_KEEP, self.conv, 0, ack, &[]));
            self.last_send = now;
        }
        out
    }
}

// ───────────────────────────── pont TCP <-> ARQ ─────────────────────────────

struct TcpPump {
    tcp: TcpStream,
    pending: Vec<u8>,
    eof: bool,
}

impl TcpPump {
    fn new(tcp: TcpStream) -> TcpPump {
        let _ = tcp.set_nonblocking(true);
        let _ = tcp.set_nodelay(true);
        TcpPump { tcp, pending: Vec::new(), eof: false }
    }

    /// false quand la session est finie
    fn pump(&mut self, arq: &mut Arq) -> bool {
        if !self.eof && arq.writable() {
            let mut buf = [0u8; 16384];
            match self.tcp.read(&mut buf) {
                Ok(0) => {
                    self.eof = true;
                    arq.close();
                }
                Ok(n) => arq.write(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => {
                    self.eof = true;
                    arq.close();
                }
            }
        }
        let data = arq.read();
        if !data.is_empty() {
            self.pending.extend_from_slice(&data);
        }
        while !self.pending.is_empty() {
            match self.tcp.write(&self.pending) {
                Ok(0) => return false,
                Ok(n) => {
                    self.pending.drain(..n);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }
        if arq.peer_closed() && self.pending.is_empty() {
            let _ = self.tcp.shutdown(std::net::Shutdown::Both);
            return false;
        }
        true
    }
}

// ───────────────────────────── état partagé ─────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct HostStatus {
    pub phase: String,
    pub token: Option<String>,
    pub lan4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    pub stun: Option<SocketAddr>,
    pub symmetric: bool,
    pub upnp: Option<String>,
    pub tcp_open: Option<(Ipv4Addr, u16)>,
    pub sessions: usize,
    pub log: Vec<String>,
}

fn note(st: &Mutex<HostStatus>, line: impl Into<String>) {
    let line = line.into();
    log_line(&line);
    if let Ok(mut s) = st.lock() {
        s.log.push(line);
        let n = s.log.len();
        if n > 40 {
            s.log.drain(..n - 40);
        }
    }
}

fn log_line(line: &str) {
    if std::env::var_os("BLUEORB_NAT_VERBOSE").is_some() {
        eprintln!("[nat] {line}");
    }
}

#[derive(Debug, Clone)]
pub struct NatOptions {
    pub upnp: bool,
    pub stun: bool,
    pub signaling: bool,
}

impl Default for NatOptions {
    fn default() -> Self {
        let off = |k: &str| std::env::var_os(k).is_some();
        NatOptions { upnp: !off("BLUEORB_NAT_NO_UPNP"), stun: !off("BLUEORB_NAT_NO_STUN"), signaling: !off("BLUEORB_NAT_NO_SIGNAL") }
    }
}

// ───────────────────────────── signalisation (ntfy, HTTP) ─────────────────────────────

fn signal_server() -> (String, u16) {
    if let Ok(v) = std::env::var("BLUEORB_SIGNAL_HOST") {
        if let Some((h, p)) = v.rsplit_once(':') {
            if let Ok(p) = p.parse() {
                return (h.to_owned(), p);
            }
        }
        return (v, 80);
    }
    ("ntfy.sh".to_owned(), 80)
}

pub fn signal_publish(topic: &str, msg: &str) -> Result<(), String> {
    let (h, p) = signal_server();
    let (st, _) = http_request(&h, p, "POST", &format!("/{topic}"), &[("Content-Type", "text/plain")], msg.as_bytes(), Duration::from_secs(4))?;
    if (200..300).contains(&st) {
        Ok(())
    } else {
        Err(format!("signal: HTTP {st}"))
    }
}

/// Écoute le sujet (flux `/raw`), appelle `on_line` pour chaque ligne non vide, jusqu'à `stop`.
fn signal_listen(topic: &str, stop: &AtomicBool, mut on_line: impl FnMut(&str)) {
    let (h, p) = signal_server();
    while !stop.load(Ordering::Relaxed) {
        if let Ok(mut s) = http_connect(&h, p, Duration::from_secs(4)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let req = format!("GET /{topic}/raw?since=30s HTTP/1.1\r\nHost: {h}:{p}\r\nConnection: close\r\nUser-Agent: BlueOrb\r\n\r\n");
            if s.write_all(req.as_bytes()).is_ok() {
                let mut acc: Vec<u8> = Vec::new();
                let mut header_done = false;
                let mut buf = [0u8; 2048];
                let idle_limit = Instant::now() + Duration::from_secs(600);
                while !stop.load(Ordering::Relaxed) && Instant::now() < idle_limit {
                    match s.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => acc.extend_from_slice(&buf[..n]),
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                        Err(_) => break,
                    }
                    if !header_done {
                        if let Some(i) = acc.windows(4).position(|w| w == b"\r\n\r\n") {
                            acc.drain(..i + 4);
                            header_done = true;
                        } else {
                            continue;
                        }
                    }
                    while let Some(i) = acc.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = acc.drain(..=i).collect();
                        let text = String::from_utf8_lossy(&line).trim().to_owned();
                        if !text.is_empty() {
                            on_line(&text);
                        }
                    }
                }
            }
        }
        for _ in 0..30 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

// ───────────────────────────── côté hôte ─────────────────────────────

pub struct HostSession {
    pub shared: Arc<Mutex<HostStatus>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HostSession {
    pub fn status(&self) -> HostStatus {
        self.shared.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn token(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|s| s.token.clone())
    }

    /// Prépare l'accès au salon TCP `room_port` (déjà ouvert) : UPnP, STUN, IPv6, signalisation, tunnel UDP.
    pub fn start(room_port: u16, password: &str, opts: NatOptions) -> HostSession {
        let shared = Arc::new(Mutex::new(HostStatus { phase: "Préparation…".into(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp, pw) = (shared.clone(), stop.clone(), password.to_owned());
        let thread = std::thread::Builder::new().name("blueorb-nat-host".into()).spawn(move || host_main(room_port, pw, opts, st, sp)).ok();
        HostSession { shared, stop, thread }
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // attend la fin du thread : il retire les redirections UPnP avant de rendre la main (≤ ~2 s)
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_secs(4);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

struct Session {
    arq: Arq,
    pump: TcpPump,
}

fn send_to(sock: &UdpSocket, pkts: Vec<Vec<u8>>, to: SocketAddr) {
    for p in pkts {
        let _ = sock.send_to(&p, to);
    }
}

fn host_main(room_port: u16, password: String, opts: NatOptions, st: Arc<Mutex<HostStatus>>, stop: Arc<AtomicBool>) {
    let room_id = rand_u64().to_be_bytes();
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            note(&st, format!("UDP: {e}"));
            return;
        }
    };
    let udp_lan_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(2)));
    let lan4 = local_ipv4();
    let v6 = global_ipv6();
    let mut tok = InviteToken { room_id, tcp_port: room_port, udp_lan_port, lan4, v6, signaling: opts.signaling, password: password.chars().take(24).collect(), ..Default::default() };
    let mut igd: Option<Igd> = None;
    let mut mapped: Vec<(&'static str, u16)> = Vec::new();
    let mut upnp_ext_ip: Option<Ipv4Addr> = None;
    let mut udp_ext: Option<u16> = None;
    let mut tcp_ext: Option<u16> = None;
    if opts.upnp {
        note(&st, "UPnP : recherche du routeur…");
        match Igd::discover(Duration::from_millis(2500)) {
            Ok(g) => {
                let ext_ip = g.external_ip().ok();
                note(&st, format!("UPnP : routeur {} (IP externe {})", g.gateway, ext_ip.map(|i| i.to_string()).unwrap_or("?".into())));
                upnp_ext_ip = ext_ip;
                match g.map_first_free("TCP", room_port, room_port, "BlueOrb room") {
                    Ok(p) => {
                        mapped.push(("TCP", p));
                        tcp_ext = Some(p);
                        note(&st, format!("UPnP : TCP {p} ouvert"));
                    }
                    Err(e) => note(&st, format!("UPnP : TCP refusé ({e})")),
                }
                match g.map_first_free("UDP", udp_lan_port, udp_lan_port, "BlueOrb tunnel") {
                    Ok(p) => {
                        mapped.push(("UDP", p));
                        udp_ext = Some(p);
                        note(&st, format!("UPnP : UDP {p} ouvert"));
                    }
                    Err(e) => note(&st, format!("UPnP : UDP refusé ({e})")),
                }
                igd = Some(g);
            }
            Err(e) => note(&st, format!("UPnP indisponible : {e}")),
        }
    }
    let mut stun = StunResult::default();
    if opts.stun {
        stun = stun_discover(&sock);
        match stun.mapped {
            Some(a) => note(&st, format!("STUN : adresse publique UDP {a}{}", if stun.symmetric { " (NAT symétrique : perçage improbable)" } else { "" })),
            None => note(&st, "STUN : aucune réponse"),
        }
    }
    let public_ip = match (stun.mapped, upnp_ext_ip) {
        (Some(a), _) => match a.ip() {
            IpAddr::V4(ip) => Some(ip),
            _ => None,
        },
        (None, Some(ip)) if !is_private_v4(ip) => Some(ip),
        _ => None,
    };
    if let Some(ip) = public_ip {
        let udp_port = udp_ext.filter(|_| upnp_ext_ip == Some(ip)).or(stun.mapped.map(|a| a.port())).unwrap_or(udp_lan_port);
        tok.pub4 = Some((ip, udp_port));
        // le port TCP UPnP n'est utile que si l'IP externe du routeur est bien l'IP publique (pas de CGNAT)
        if let (Some(p), true) = (tcp_ext, upnp_ext_ip == Some(ip)) {
            tok.tcp_open = Some(p);
        }
    }
    {
        let mut s = st.lock().unwrap();
        s.lan4 = lan4;
        s.v6 = v6;
        s.stun = stun.mapped;
        s.symmetric = stun.symmetric;
        s.upnp = igd.as_ref().map(|g| format!("{} (TCP {:?}, UDP {:?})", g.gateway, tcp_ext, udp_ext));
        s.tcp_open = tok.tcp_open.and_then(|p| tok.pub4.map(|(ip, _)| (ip, p)));
        s.token = Some(tok.encode());
        s.phase = "Prêt".into();
    }
    note(&st, format!("jeton prêt ({} car.)", tok.encode().len()));
    // signalisation : les joiners publient leur adresse UDP, on perce vers eux
    let targets: Arc<Mutex<HashMap<SocketAddr, Instant>>> = Arc::new(Mutex::new(HashMap::new()));
    if opts.signaling {
        let (t2, s2, topic, st2) = (targets.clone(), stop.clone(), tok.topic(), st.clone());
        let _ = std::thread::Builder::new().name("blueorb-nat-signal".into()).spawn(move || {
            signal_listen(&topic, &s2, |line| {
                if let Some(rest) = line.strip_prefix("J ") {
                    for a in rest.split_whitespace() {
                        if let Ok(addr) = a.parse::<SocketAddr>() {
                            note(&st2, format!("signal : joiner {addr}"));
                            if let Ok(mut t) = t2.lock() {
                                t.insert(addr, Instant::now());
                            }
                        }
                    }
                }
            });
        });
    }
    // boucle tunnel
    let mut sessions: HashMap<SocketAddr, Session> = HashMap::new();
    let mut last_punch = Instant::now();
    let mut last_keep = Instant::now();
    let mut last_renew = Instant::now();
    let stun_target = STUN_SERVERS[0].to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4()));
    let mut buf = vec![0u8; 2048];
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            let data = &buf[..n];
            if let Some(p) = decode_packet(data) {
                if p.kind == K_PUNCH {
                    if p.payload.len() >= 9 && p.payload[..8] == room_id && p.payload[8] == 0 {
                        // un même joiner perce par plusieurs chemins (LAN, publique, hairpin) : une seule session par `conv`
                        if !sessions.contains_key(&from) && !sessions.values().any(|s| s.arq.conv() == p.conv) && sessions.len() < 15 {
                            match TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], room_port)), Duration::from_secs(2)) {
                                Ok(tcp) => {
                                    note(&st, format!("tunnel : joiner {from} accepté"));
                                    sessions.insert(from, Session { arq: Arq::new(p.conv, now), pump: TcpPump::new(tcp) });
                                }
                                Err(e) => note(&st, format!("tunnel : salon local injoignable ({e})")),
                            }
                        }
                        if let Some(s) = sessions.get(&from) {
                            if s.arq.conv() == p.conv {
                                let _ = sock.send_to(&encode_packet(K_PUNCH_ACK, p.conv, 0, 0, &room_id), from);
                            }
                        }
                    }
                } else if let Some(s) = sessions.get_mut(&from) {
                    s.arq.input(&p, now);
                }
            }
        }
        let mut done = Vec::new();
        for (addr, s) in sessions.iter_mut() {
            let alive = s.pump.pump(&mut s.arq);
            send_to(&sock, s.arq.poll(now), *addr);
            if !alive || s.arq.dead(now) {
                done.push(*addr);
            }
        }
        for a in done {
            sessions.remove(&a);
            note(&st, format!("tunnel : {a} terminé"));
        }
        if now.duration_since(last_punch) >= Duration::from_millis(150) {
            last_punch = now;
            if let Ok(mut t) = targets.lock() {
                t.retain(|_, at| now.duration_since(*at) < Duration::from_secs(20));
                for addr in t.keys() {
                    if !sessions.contains_key(addr) {
                        let _ = sock.send_to(&encode_packet(K_PUNCH, 0, 0, 0, &[&room_id[..], &[1u8]].concat()), addr);
                    }
                }
            }
            if let Ok(mut s) = st.lock() {
                s.sessions = sessions.len();
            }
        }
        if now.duration_since(last_keep) >= Duration::from_secs(15) {
            last_keep = now;
            if let Some(t) = stun_target {
                let mut txid = [0u8; 12];
                txid[..8].copy_from_slice(&rand_u64().to_be_bytes());
                let _ = sock.send_to(&stun_request(&txid), t); // garde le mapping NAT ouvert
            }
        }
        if now.duration_since(last_renew) >= Duration::from_secs(1500) {
            last_renew = now;
            if let Some(g) = &igd {
                for (proto, ext) in &mapped {
                    let internal = if *proto == "TCP" { room_port } else { udp_lan_port };
                    let _ = g.add_mapping(proto, *ext, internal, "BlueOrb", 3600);
                }
            }
        }
    }
    if let Some(g) = &igd {
        for (proto, ext) in &mapped {
            match g.delete_mapping(proto, *ext) {
                Ok(()) => note(&st, format!("UPnP : {proto} {ext} retiré")),
                Err(e) => note(&st, format!("UPnP : retrait {proto} {ext} : {e}")),
            }
        }
    }
}

// ───────────────────────────── côté joiner ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinState {
    Working(String),
    /// adresse à donner à `room::Connection::join`
    Ready { address: String, password: String, path: String },
    Failed(String),
}

pub struct JoinTask {
    state: Arc<Mutex<JoinState>>,
    stop: Arc<AtomicBool>,
}

impl JoinTask {
    pub fn state(&self) -> JoinState {
        self.state.lock().map(|s| s.clone()).unwrap_or(JoinState::Failed("état perdu".into()))
    }

    pub fn start(token: InviteToken, opts: NatOptions) -> JoinTask {
        let state = Arc::new(Mutex::new(JoinState::Working("Connexion directe…".into())));
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, p2) = (state.clone(), stop.clone());
        let _ = std::thread::Builder::new().name("blueorb-nat-join".into()).spawn(move || {
            let result = join_main(&token, &opts, &s2, &p2);
            if let Ok(mut s) = s2.lock() {
                *s = match result {
                    Ok((address, path)) => JoinState::Ready { address, password: token.password.clone(), path },
                    Err(e) => JoinState::Failed(e),
                };
            }
        });
        JoinTask { state, stop }
    }
}

impl Drop for JoinTask {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn set_working(state: &Mutex<JoinState>, msg: &str) {
    log_line(msg);
    if let Ok(mut s) = state.lock() {
        if matches!(*s, JoinState::Working(_)) {
            *s = JoinState::Working(msg.to_owned());
        }
    }
}

/// Essaie tous les candidats TCP en parallèle ; le premier qui répond gagne.
pub fn probe_tcp(cands: &[SocketAddr], wait: Duration) -> Option<SocketAddr> {
    let (tx, rx) = std::sync::mpsc::channel();
    for &c in cands {
        let tx = tx.clone();
        std::thread::spawn(move || {
            if TcpStream::connect_timeout(&c, wait).is_ok() {
                let _ = tx.send(c);
            }
        });
    }
    drop(tx);
    rx.recv_timeout(wait + Duration::from_millis(300)).ok()
}

fn join_main(tok: &InviteToken, opts: &NatOptions, state: &Mutex<JoinState>, stop: &AtomicBool) -> Result<(String, String), String> {
    let force_punch = std::env::var_os("BLUEORB_NAT_FORCE_PUNCH").is_some();
    if !force_punch {
        let cands = tok.tcp_candidates();
        if !cands.is_empty() {
            if let Some(win) = probe_tcp(&cands, Duration::from_millis(2500)) {
                return Ok((win.to_string(), format!("direct TCP {win}")));
            }
        }
    }
    let udp = tok.udp_candidates();
    if udp.is_empty() {
        return Err("l'hôte n'est joignable ni en direct ni par UDP (aucune adresse dans l'invitation)".into());
    }
    set_working(state, "Perçage du NAT…");
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(40)));
    let my_public = if opts.stun { stun_discover(&sock).mapped } else { None };
    let my_local = local_ipv4().map(|ip| SocketAddr::new(IpAddr::V4(ip), sock.local_addr().map(|a| a.port()).unwrap_or(0)));
    let conv = (rand_u64() as u32) | 1;
    let connected = Arc::new(AtomicBool::new(false));
    if opts.signaling && tok.signaling {
        let mut msg = String::from("J");
        for a in [my_public, my_local].into_iter().flatten() {
            msg.push(' ');
            msg.push_str(&a.to_string());
        }
        let (topic, c2) = (tok.topic(), connected.clone());
        let _ = std::thread::Builder::new().name("blueorb-nat-pub".into()).spawn(move || {
            for _ in 0..6 {
                if c2.load(Ordering::Relaxed) {
                    break;
                }
                let _ = signal_publish(&topic, &msg);
                for _ in 0..25 {
                    if c2.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }
    let mut targets: Vec<SocketAddr> = udp;
    let punch = encode_packet(K_PUNCH, conv, 0, 0, &[&tok.room_id[..], &[0u8]].concat());
    let start = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut buf = vec![0u8; 2048];
    let mut peer: Option<SocketAddr> = None;
    while start.elapsed() < Duration::from_secs(16) && !stop.load(Ordering::Relaxed) {
        if last.elapsed() >= Duration::from_millis(150) {
            last = Instant::now();
            for t in &targets {
                let _ = sock.send_to(&punch, t);
            }
        }
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            if let Some(p) = decode_packet(&buf[..n]) {
                if p.kind == K_PUNCH_ACK && p.conv == conv && p.payload.starts_with(&tok.room_id) {
                    peer = Some(from);
                    break;
                }
                if p.kind == K_PUNCH && p.payload.get(8) == Some(&1) && !targets.contains(&from) {
                    targets.push(from);
                }
            }
        }
    }
    connected.store(true, Ordering::Relaxed);
    let peer = peer.ok_or_else(|| {
        let why = if !tok.signaling { "l'hôte n'écoute pas la signalisation" } else { "pas de réponse : NAT symétrique / CGNAT / pare-feu probable" };
        format!("perçage de NAT échoué ({why}). Il faut un relais ou une redirection de port côté hôte.")
    })?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(2)));
    let _ = std::thread::Builder::new().name("blueorb-nat-tunnel".into()).spawn(move || {
        let mut arq = Arq::new(conv, Instant::now());
        let mut pump: Option<TcpPump> = None;
        let accept_until = Instant::now() + Duration::from_secs(60);
        let mut buf = vec![0u8; 2048];
        loop {
            let now = Instant::now();
            if pump.is_none() {
                match listener.accept() {
                    Ok((s, _)) => pump = Some(TcpPump::new(s)),
                    Err(_) if now > accept_until => return,
                    Err(_) => {}
                }
            }
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if from == peer {
                    if let Some(p) = decode_packet(&buf[..n]) {
                        arq.input(&p, now);
                    }
                }
            }
            let alive = match &mut pump {
                Some(p) => p.pump(&mut arq),
                None => true,
            };
            send_to(&sock, arq.poll(now), peer);
            if !alive || arq.dead(now) {
                return;
            }
        }
    });
    Ok((format!("127.0.0.1:{port}"), format!("tunnel UDP via {peer}")))
}

// ───────────────────────────── tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&data)).unwrap(), data);
        }
    }

    fn full_token() -> InviteToken {
        InviteToken {
            room_id: [1, 2, 3, 4, 5, 6, 7, 8],
            tcp_port: 24873,
            udp_lan_port: 55555,
            lan4: Some(Ipv4Addr::new(192, 168, 1, 146)),
            pub4: Some((Ipv4Addr::new(81, 2, 3, 4), 61000)),
            tcp_open: Some(24874),
            v6: Some("2001:861:8941:950:d479:1fea:1bff:3a28".parse().unwrap()),
            signaling: true,
            password: "abcdefghijklmnopqrstuvwx".into(),
        }
    }

    #[test]
    fn token_roundtrip_and_fits_discord_secret() {
        let t = full_token();
        let enc = t.encode();
        assert!(enc.len() <= DISCORD_SECRET_MAX, "{} car.", enc.len());
        assert_eq!(InviteToken::decode(&enc).unwrap(), t);
        assert_eq!(InviteToken::decode(&format!("  blueorb://join/{enc} merci")).unwrap(), t);
        let min = InviteToken { room_id: [9; 8], tcp_port: 1, udp_lan_port: 2, ..Default::default() };
        assert_eq!(InviteToken::decode(&min.encode()).unwrap(), min);
        assert_eq!(t.tcp_candidates().len(), 3);
        assert_eq!(t.udp_candidates().len(), 2);
        assert_eq!(t.topic(), "blueorb-0102030405060708");
    }

    #[test]
    fn token_rejects_garbage() {
        assert!(InviteToken::decode("hello").is_none());
        assert!(InviteToken::decode("BO1-").is_none());
        assert!(InviteToken::decode("BO1-AAAA").is_none());
        let mut bad = full_token().to_bytes();
        bad[0] = 9;
        assert!(InviteToken::decode(&format!("BO1-{}", b64_encode(&bad))).is_none());
        let trunc = &full_token().to_bytes()[..12];
        assert!(InviteToken::decode(&format!("BO1-{}", b64_encode(trunc))).is_none());
    }

    #[test]
    fn stun_parser_reads_xor_mapped_address() {
        let txid = [0x93, 0xac, 0x4d, 0x4f, 0x72, 0x2a, 0xdc, 0x61, 0x90, 0x75, 0x5d, 0xd6];
        let mut r = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        r.extend_from_slice(&txid);
        let port = 40000u16 ^ 0x2112;
        let ip = u32::from(Ipv4Addr::new(81, 2, 3, 4)) ^ STUN_COOKIE;
        r.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
        r.extend_from_slice(&port.to_be_bytes());
        r.extend_from_slice(&ip.to_be_bytes());
        assert_eq!(parse_stun_response(&r, &txid).unwrap(), "81.2.3.4:40000".parse().unwrap());
        assert!(parse_stun_response(&r, &[0; 12]).is_none());
        assert!(is_stun_packet(&r));
        assert!(!is_stun_packet(&encode_packet(K_PUNCH, 1, 0, 0, &[])));
    }

    #[test]
    fn upnp_description_and_ssdp_parsing() {
        let xml = "<root><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType><controlURL>/ctl/L3F</controlURL></service></serviceList><deviceList><device><deviceList><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/ctl/IPConn</controlURL></service></serviceList></device></deviceList></device></deviceList></device></root>";
        let (ty, ctl) = parse_igd_description(xml).unwrap();
        assert!(ty.ends_with("WANIPConnection:1"));
        assert_eq!(ctl, "/ctl/IPConn");
        let resp = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nLocation: http://192.168.1.254:35761/rootDesc.xml\r\n\r\n";
        assert_eq!(parse_ssdp_location(resp).unwrap(), "http://192.168.1.254:35761/rootDesc.xml");
        assert_eq!(split_http_url("http://192.168.1.254:35761/rootDesc.xml").unwrap(), ("192.168.1.254".into(), 35761, "/rootDesc.xml".into()));
        assert_eq!(decode_chunked(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), b"hello world");
    }

    /// Canal simulé : perte et réordonnancement déterministes.
    fn simulate(loss_pct: u64, reorder: bool, bytes_ab: usize, bytes_ba: usize) -> (Arq, Arq, bool) {
        let t0 = Instant::now();
        let mut a = Arq::new(7, t0);
        let mut b = Arq::new(7, t0);
        let da: Vec<u8> = (0..bytes_ab).map(|i| (i * 31 + i / 7) as u8).collect();
        let db: Vec<u8> = (0..bytes_ba).map(|i| (i * 17 + i / 5) as u8).collect();
        a.write(&da);
        b.write(&db);
        let (mut got_a, mut got_b) = (Vec::new(), Vec::new());
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rng = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut to_b: VecDeque<(Instant, Vec<u8>)> = VecDeque::new();
        let mut to_a: VecDeque<(Instant, Vec<u8>)> = VecDeque::new();
        let mut now = t0;
        let mut ok = false;
        for _step in 0..120_000 {
            now += Duration::from_millis(2);
            for p in a.poll(now) {
                if rng() % 100 >= loss_pct {
                    let delay = if reorder { Duration::from_millis(10 + rng() % 40) } else { Duration::from_millis(20) };
                    to_b.push_back((now + delay, p));
                }
            }
            for p in b.poll(now) {
                if rng() % 100 >= loss_pct {
                    let delay = if reorder { Duration::from_millis(10 + rng() % 40) } else { Duration::from_millis(20) };
                    to_a.push_back((now + delay, p));
                }
            }
            let mut i = 0;
            while i < to_b.len() {
                if to_b[i].0 <= now {
                    let (_, p) = to_b.remove(i).unwrap();
                    b.input(&decode_packet(&p).unwrap(), now);
                } else {
                    i += 1;
                }
            }
            let mut i = 0;
            while i < to_a.len() {
                if to_a[i].0 <= now {
                    let (_, p) = to_a.remove(i).unwrap();
                    a.input(&decode_packet(&p).unwrap(), now);
                } else {
                    i += 1;
                }
            }
            got_b.extend(b.read());
            got_a.extend(a.read());
            if got_b.len() == da.len() && got_a.len() == db.len() {
                ok = got_b == da && got_a == db;
                break;
            }
        }
        (a, b, ok)
    }

    #[test]
    fn arq_transfers_everything_on_a_clean_link() {
        let (_, _, ok) = simulate(0, false, 400_000, 100_000);
        assert!(ok);
    }

    #[test]
    fn arq_survives_30_percent_loss_and_reordering() {
        let (a, b, ok) = simulate(30, true, 300_000, 120_000);
        assert!(ok, "flux corrompu ou incomplet");
        assert!(a.retransmits + b.retransmits > 0);
    }

    #[test]
    fn arq_close_is_delivered() {
        let t0 = Instant::now();
        let mut a = Arq::new(1, t0);
        let mut b = Arq::new(1, t0);
        a.write(b"bye");
        a.close();
        let mut now = t0;
        for _ in 0..200 {
            now += Duration::from_millis(5);
            for p in a.poll(now) {
                b.input(&decode_packet(&p).unwrap(), now);
            }
            for p in b.poll(now) {
                a.input(&decode_packet(&p).unwrap(), now);
            }
        }
        assert_eq!(b.read(), b"bye");
        assert!(b.peer_closed());
    }

    #[test]
    fn arq_ignores_foreign_conversations() {
        let t0 = Instant::now();
        let mut a = Arq::new(1, t0);
        let pkt = encode_packet(K_DATA, 2, 0, 0, b"x");
        a.input(&decode_packet(&pkt).unwrap(), t0);
        assert!(a.read().is_empty());
    }

    /// Hôte réel (boucle tunnel) + joiner réel, sur la boucle locale, perçage forcé, signalisation désactivée :
    /// un « salon » TCP d'écho est joint via le tunnel UDP.
    #[test]
    fn punched_tunnel_carries_a_tcp_stream_end_to_end() {
        let echo = TcpListener::bind("127.0.0.1:0").unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in echo.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut s = s;
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = s.read(&mut buf) {
                        if n == 0 || s.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let host = HostSession::start(echo_port, "pw", NatOptions { upnp: false, stun: false, signaling: false });
        let t0 = Instant::now();
        let token = loop {
            if let Some(t) = host.token() {
                break InviteToken::decode(&t).unwrap();
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "jeton hôte jamais prêt");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(token.password, "pw");
        let mut local = token.clone();
        local.lan4 = Some(Ipv4Addr::LOCALHOST);
        local.pub4 = None;
        local.tcp_open = None;
        local.v6 = None;
        std::env::set_var("BLUEORB_NAT_FORCE_PUNCH", "1");
        let job = JoinTask::start(local, NatOptions { upnp: false, stun: false, signaling: false });
        let t0 = Instant::now();
        let addr = loop {
            match job.state() {
                JoinState::Ready { address, .. } => break address,
                JoinState::Failed(e) => panic!("join échoué : {e}"),
                JoinState::Working(_) => {}
            }
            assert!(t0.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        };
        std::env::remove_var("BLUEORB_NAT_FORCE_PUNCH");
        let mut c = TcpStream::connect(&addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut writer = c.try_clone().unwrap();
        let p2 = payload.clone();
        let w = std::thread::spawn(move || writer.write_all(&p2).unwrap());
        let mut back = vec![0u8; payload.len()];
        c.read_exact(&mut back).unwrap();
        w.join().unwrap();
        assert!(back == payload, "l'écho via le tunnel UDP est corrompu");
    }

    #[test]
    fn direct_tcp_candidate_wins_and_unreachable_ones_fail() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let ok = l.local_addr().unwrap();
        let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
        assert_eq!(probe_tcp(&[dead, ok], Duration::from_millis(800)), Some(ok));
        assert_eq!(probe_tcp(&[dead], Duration::from_millis(500)), None);
    }
}
