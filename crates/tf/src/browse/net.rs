//! Fetching pages for `tf browse`, through the user's `curl` in its own process.
//!
//! Page content and addresses are untrusted. Rules enforced here:
//! - only `http` and `https`;
//! - the host is resolved by us and every address must be public (loopback, private, link-local, CGNAT and other
//!   special ranges are refused unless `--allow-local` is given), then curl is pinned to that address with `--resolve`,
//!   so a second DNS answer cannot move the request inside the network (DNS rebinding);
//! - redirects are followed by us, one by one, and each target goes through the same checks;
//! - no cookies, no proxy, no `.curlrc`, no credentials in the address, size and time limits.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use url::{Host, Url};

/// Most body bytes kept from one response.
pub const MAX_BODY: usize = 8 * 1024 * 1024;
/// Longest one request may take.
const TIMEOUT: Duration = Duration::from_secs(20);
/// Most redirects followed for one address.
const MAX_REDIRECTS: usize = 8;
/// What the server sees.
const AGENT: &str = concat!(
    "MahzenTerm-tf/",
    env!("CARGO_PKG_VERSION"),
    " (text browser)"
);

/// A finished response.
#[derive(Debug)]
pub struct Response {
    /// Address of the answer, after redirects.
    pub url: Url,
    pub status: u16,
    /// Media type and parameters as sent, lower-cased (`text/html; charset=utf-8`).
    pub content_type: String,
    pub body: Vec<u8>,
    /// The body was cut at [`MAX_BODY`].
    pub truncated: bool,
}

/// Turn what the user typed into an address: `example.com` becomes `https://example.com/`.
/// Returns `None` when it is not an address (the caller may treat it as a search).
pub fn parse_input(input: &str) -> Option<Url> {
    let t = input.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    if let Ok(u) = Url::parse(t) {
        if matches!(u.scheme(), "http" | "https") && u.host().is_some() {
            return Some(u);
        }
        // `localhost:8080` parses as scheme `localhost`: fall through and retry with a scheme.
        if t.contains("://") || u.scheme() == "mailto" {
            return None;
        }
    }
    let host_part = t.split(['/', '?', '#']).next().unwrap_or(t);
    let host_only = host_part.rsplit_once(':').map_or(host_part, |(h, _)| h);
    let local = host_only.eq_ignore_ascii_case("localhost")
        || host_only.parse::<std::net::Ipv4Addr>().is_ok()
        || host_only.starts_with('[');
    let looks_like_host = host_only.contains('.') || local;
    if !looks_like_host {
        return None;
    }
    // Local servers and bare IP addresses rarely speak TLS: the web browsers try plain http for them too.
    let scheme = if local { "http" } else { "https" };
    Url::parse(&format!("{scheme}://{t}"))
        .ok()
        .filter(|u| u.host().is_some())
}

/// A search address for words that are not an address.
pub fn search_url(words: &str) -> Url {
    let mut u = Url::parse("https://html.duckduckgo.com/html/").expect("constant address is valid");
    u.query_pairs_mut().append_pair("q", words.trim());
    u
}

/// Whether an address is on the public internet.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped().or_else(|| ip.to_ipv4()) {
        // `::ffff:127.0.0.1` and `::127.0.0.1` are the IPv4 address in disguise. (`::1` also converts: check below.)
        if !ip.is_loopback() {
            return public_v4(v4);
        }
    }
    let seg = ip.segments();
    // 64:ff9b::/96 (NAT64) carries an IPv4 address in its last 32 bits.
    if seg[0] == 0x64 && seg[1] == 0xff9b && seg[2..6].iter().all(|s| *s == 0) {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return public_v4(v4);
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (seg[0] & 0xffc0) == 0xfe80 // link local fe80::/10
        || (seg[0] == 0x2001 && seg[1] == 0x0db8)) // documentation
}

/// Check the address and find where to connect. `Ok(None)` for an IP literal (curl needs no pinning).
pub(crate) fn vet(url: &Url, allow_local: bool) -> Result<Option<(String, u16, IpAddr)>, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "{}: only http and https addresses are opened",
            url.scheme()
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("addresses with a user name or password are not opened".into());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    match url.host() {
        None => Err("the address has no host".into()),
        Some(Host::Ipv4(ip)) => check_ip(IpAddr::V4(ip), allow_local).map(|()| None),
        Some(Host::Ipv6(ip)) => check_ip(IpAddr::V6(ip), allow_local).map(|()| None),
        Some(Host::Domain(name)) => {
            let addrs: Vec<SocketAddr> = (name, port)
                .to_socket_addrs()
                .map_err(|e| format!("cannot find {name}: {e}"))?
                .collect();
            if addrs.is_empty() {
                return Err(format!("cannot find {name}: no address"));
            }
            // One private answer among public ones is already a sign of trouble: refuse them all.
            for a in &addrs {
                check_ip(a.ip(), allow_local)?;
            }
            Ok(Some((name.to_owned(), port, addrs[0].ip())))
        }
    }
}

fn check_ip(ip: IpAddr, allow_local: bool) -> Result<(), String> {
    if allow_local || is_public(ip) {
        Ok(())
    } else {
        Err(format!(
            "{ip} is not a public address; local and private networks are blocked (use --allow-local to open them)"
        ))
    }
}

/// Save `url` to `dest` (a file that does not exist yet), at most `max` bytes. `https` only, every host and every
/// redirect target must be public, and `cookie` (a `Cookie:` header value) is sent only to the first host. The file
/// is written next to `dest` under a temporary name and moved into place when complete. Returns the size.
pub fn download(
    url: &Url,
    dest: &std::path::Path,
    cookie: Option<&str>,
    max: u64,
) -> Result<u64, String> {
    let mut current = url.clone();
    let first_host = url.host_str().map(str::to_owned);
    let tmp = dest.with_extension("part");
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        for _ in 0..=MAX_REDIRECTS {
            if current.scheme() != "https" {
                return Err("downloads need an https address".to_owned());
            }
            let pin = vet(&current, false)?;
            let hdr = dest.with_extension("hdr");
            let mut cmd = Command::new("curl");
            cmd.args([
                "-q",
                "-sS",
                "--max-redirs",
                "0",
                "--proto",
                "=https",
                "--noproxy",
                "*",
            ])
            .args([
                "--max-time",
                "3600",
                "--connect-timeout",
                "15",
                "--tlsv1.2",
                "-A",
                AGENT,
            ])
            .args(["--max-filesize", &max.to_string(), "-D"])
            .arg(&hdr)
            .arg("-o")
            .arg(&tmp);
            if let (Some(c), true) = (cookie, current.host_str().map(str::to_owned) == first_host) {
                cmd.args(["-H", &format!("Cookie: {c}")]);
            }
            if let Some((host, port, ip)) = pin {
                let addr = match ip {
                    IpAddr::V4(v4) => v4.to_string(),
                    IpAddr::V6(v6) => format!("[{v6}]"),
                };
                cmd.args(["--resolve", &format!("{host}:{port}:{addr}")]);
            }
            let out = cmd
                .args(["--url", current.as_str()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("cannot start curl: {e}"))?;
            let head = std::fs::read(&hdr).unwrap_or_default();
            let _ = std::fs::remove_file(&hdr);
            if !out.status.success() {
                let msg = String::from_utf8_lossy(&out.stderr);
                let first = msg
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("the download failed");
                return Err(first
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect());
            }
            let parsed = parse_response(&head)?;
            if matches!(parsed.status, 301 | 302 | 303 | 307 | 308) {
                let _ = std::fs::remove_file(&tmp);
                let target = parsed
                    .location
                    .ok_or("the server redirected without saying where")?;
                current = current.join(&target).map_err(|_| {
                    "the server redirected to an address that cannot be read".to_owned()
                })?;
                continue;
            }
            if parsed.status >= 400 {
                return Err(format!("the server answered HTTP {}", parsed.status));
            }
            let size = std::fs::metadata(&tmp).map_err(|e| e.to_string())?.len();
            std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
            return Ok(size);
        }
        Err(format!("more than {MAX_REDIRECTS} redirects"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Fetch `url`, following redirects, with all the checks above.
pub fn fetch(url: &Url, allow_local: bool) -> Result<Response, String> {
    let mut current = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let pin = vet(&current, allow_local)?;
        let raw = run_curl(&current, pin)?;
        let parsed = parse_response(&raw.bytes)?;
        if matches!(parsed.status, 301 | 302 | 303 | 307 | 308) {
            let target = parsed
                .location
                .ok_or("the server redirected without saying where")?;
            current = current.join(&target).map_err(|_| {
                "the server redirected to an address that cannot be read".to_owned()
            })?;
            continue;
        }
        return Ok(Response {
            url: current,
            status: parsed.status,
            content_type: parsed.content_type,
            body: parsed.body,
            truncated: raw.truncated,
        });
    }
    Err(format!("more than {MAX_REDIRECTS} redirects"))
}

struct Raw {
    bytes: Vec<u8>,
    truncated: bool,
}

fn run_curl(url: &Url, pin: Option<(String, u16, IpAddr)>) -> Result<Raw, String> {
    let mut cmd = Command::new("curl");
    // `-q` must be the first argument: it keeps a `.curlrc` (proxies, cookies, headers) out of this request.
    cmd.args(["-q", "-sS", "-i", "--compressed", "--max-redirs", "0"])
        .args(["--proto", "=http,https", "--noproxy", "*"])
        .args(["--max-time", &TIMEOUT.as_secs().to_string()])
        .args(["--connect-timeout", "10", "--tlsv1.2", "-A", AGENT])
        .args([
            "-H",
            "Accept: text/html,text/plain;q=0.9,image/*;q=0.5,*/*;q=0.1",
        ]);
    if let Some((host, port, ip)) = pin {
        let addr = match ip {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        };
        cmd.args(["--resolve", &format!("{host}:{port}:{addr}")]);
    }
    cmd.args(["--url", url.as_str()]);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "curl was not found; the text browser needs it (Debian/Ubuntu `sudo apt install curl`, macOS and Windows ship it)"
                    .to_owned()
            } else {
                format!("cannot start curl: {e}")
            }
        })?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    // Read at most the body limit plus room for headers, then let curl go (dropping the pipe ends it).
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut truncated = false;
        if let Some(o) = out.as_mut() {
            let limit = (MAX_BODY + 64 * 1024) as u64;
            let _ = o.take(limit + 1).read_to_end(&mut buf);
            if buf.len() as u64 > limit {
                buf.truncate(limit as usize);
                truncated = true;
            }
        }
        (buf, truncated)
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.take(8 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let end = Instant::now() + TIMEOUT + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the server took too long".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("curl: {e}")),
        }
    };
    let (bytes, truncated) = reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    if status.success() || truncated {
        return Ok(Raw { bytes, truncated });
    }
    let msg = String::from_utf8_lossy(&stderr);
    let first = msg
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("the request failed");
    Err(first
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect())
}

struct Parsed {
    status: u16,
    location: Option<String>,
    content_type: String,
    body: Vec<u8>,
}

/// Split curl's `-i` output into the last header block and the body (interim `1xx` and proxy blocks are skipped).
fn parse_response(data: &[u8]) -> Result<Parsed, String> {
    let mut rest = data;
    loop {
        if !rest.starts_with(b"HTTP/") {
            return Err("the server did not answer with HTTP".into());
        }
        let (head_len, sep) = find_blank_line(rest).ok_or("the answer has no end of headers")?;
        let head = String::from_utf8_lossy(&rest[..head_len]).into_owned();
        let body = &rest[head_len + sep..];
        let mut lines = head.lines();
        let status: u16 = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or("the answer has no status")?;
        if (100..200).contains(&status) {
            rest = body;
            continue;
        }
        let mut location = None;
        let mut content_type = String::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "location" => location = Some(v.trim().to_owned()),
                    "content-type" => content_type = v.trim().to_ascii_lowercase(),
                    _ => {}
                }
            }
        }
        return Ok(Parsed {
            status,
            location,
            content_type,
            body: body.to_vec(),
        });
    }
}

/// Position of the first empty line, and its length.
fn find_blank_line(data: &[u8]) -> Option<(usize, usize)> {
    (0..data.len()).find_map(|i| {
        if data[i..].starts_with(b"\r\n\r\n") {
            Some((i, 4))
        } else if data[i..].starts_with(b"\n\n") {
            Some((i, 2))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().expect("test address")
    }

    #[test]
    fn special_ranges_are_not_public() {
        for bad in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "192.0.2.5",
            "198.18.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2001:db8::1",
        ] {
            assert!(!is_public(ip(bad)), "{bad} must be blocked");
        }
        for good in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
        ] {
            assert!(is_public(ip(good)), "{good} must be allowed");
        }
    }

    #[test]
    fn input_becomes_an_address_or_nothing() {
        assert_eq!(
            parse_input("example.com").map(|u| u.to_string()),
            Some("https://example.com/".into())
        );
        assert_eq!(
            parse_input("http://a.b/c?d=1").map(|u| u.to_string()),
            Some("http://a.b/c?d=1".into())
        );
        assert_eq!(
            parse_input("localhost:8080/x").map(|u| u.to_string()),
            Some("http://localhost:8080/x".into())
        );
        assert_eq!(
            parse_input("127.0.0.1:8766").map(|u| u.to_string()),
            Some("http://127.0.0.1:8766/".into())
        );
        assert!(parse_input("rust lifetimes").is_none());
        assert!(parse_input("rust").is_none());
        assert!(parse_input("file:///etc/passwd").is_none());
        assert!(parse_input("javascript:alert(1)").is_none());
        assert!(parse_input("").is_none());
    }

    #[test]
    fn search_words_are_encoded() {
        let u = search_url("rust & go");
        assert_eq!(u.host_str(), Some("html.duckduckgo.com"));
        assert!(u.query().is_some_and(|q| q == "q=rust+%26+go"));
    }

    #[test]
    fn unsafe_addresses_are_refused_before_any_request() {
        let bad = |s: &str| fetch(&Url::parse(s).expect("url"), false).unwrap_err();
        assert!(bad("http://127.0.0.1:1/").contains("not a public address"));
        assert!(bad("http://[::1]/").contains("not a public address"));
        assert!(bad("http://169.254.169.254/latest/meta-data/").contains("not a public address"));
        assert!(bad("ftp://example.com/").contains("only http"));
        assert!(bad("file:///etc/passwd").contains("only http"));
        assert!(bad("http://user:pw@8.8.8.8/").contains("user name"));
    }

    #[test]
    fn response_headers_and_interim_blocks_are_split() {
        let raw = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 301 \r\nLocation: /next\r\nContent-Type: Text/HTML\r\n\r\nbody";
        let p = parse_response(raw).expect("parsed");
        assert_eq!(p.status, 301);
        assert_eq!(p.location.as_deref(), Some("/next"));
        assert_eq!(p.content_type, "text/html");
        assert_eq!(p.body, b"body");
        assert!(parse_response(b"garbage").is_err());
    }

    #[test]
    fn local_server_is_reachable_only_with_the_flag() {
        use std::io::{Read, Write};
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            // First request: redirect; second: the page.
            for body in [None, Some("<p>hello</p>")] {
                let Ok((mut s, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let reply = match body {
                    None => "HTTP/1.1 302 Found\r\nLocation: /page\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                    Some(b) => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                        b.len()
                    ),
                };
                let _ = s.write_all(reply.as_bytes());
            }
        });
        let url = Url::parse(&format!("http://127.0.0.1:{port}/start")).expect("url");
        assert!(fetch(&url, false).is_err());
        if Command::new("curl").arg("--version").output().is_err() {
            return; // curl is not installed here
        }
        let r = fetch(&url, true).expect("fetched");
        assert_eq!(r.status, 200);
        assert_eq!(r.url.path(), "/page");
        assert_eq!(r.body, b"<p>hello</p>");
    }
}
