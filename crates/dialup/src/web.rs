//! The web proxy of the provider, which browsers of the 1990s need today
//!
//! Most sites only answer through encrypted connections that no old browser
//! knows. This takes plain HTTP from the browser and asks the site with HTTP or
//! HTTPS, whichever it wants. In what comes back, links to `https:` become
//! `http:`, and text gets the character set of Windows. The browser needs no
//! settings: connections to port 80 end here.
//!
//! # References
//! - RFC 1945 (HTTP/1.0), RFC 9112 (HTTP/1.1)

use crate::access::Access;
use rustls::crypto::CryptoProvider;
use std::collections::HashSet;
use std::io::{self, ErrorKind, Read};
use std::net::ToSocketAddrs;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ureq::config::Config;
use ureq::http::{Request, Uri};
use ureq::tls::TlsConfig;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Agent, Body, Error};

/// Longest request head, and longest request with its body
const HEAD_LIMIT: usize = 32 * 1024;
const REQUEST_LIMIT: usize = 16 * 1024 * 1024;
/// Longest page that is changed on its way
const PAGE_LIMIT: u64 = 8 * 1024 * 1024;

/// Looks names up, and leaves out the addresses that may not be reached
#[derive(Debug)]
struct Lookup(Access);

impl Resolver for Lookup {
    fn resolve(
        &self,
        uri: &Uri,
        _config: &Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        let host = uri.host().ok_or(Error::HostNotFound)?;
        let secure = uri.scheme_str() == Some("https");
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let mut allowed = self.empty();
        let found = (host, port).to_socket_addrs()?;
        for address in found.filter(|found| self.0.allows(found.ip())).take(8) {
            allowed.push(address);
        }
        if allowed.is_empty() {
            return Err(Error::HostNotFound);
        }
        Ok(allowed)
    }
}

/// What all connections share
struct Shared {
    agent: Agent,
    /// Sites that sent the browser to their encrypted address
    secure: Mutex<HashSet<String>>,
}

pub struct WebServer(Arc<Shared>);

/// The cryptography of ring. rustls would rather have aws-lc, for key exchanges
/// that quantum computers cannot break, but that needs a C compiler and NASM on
/// Windows.
#[allow(deprecated)]
fn cryptography() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl WebServer {
    pub fn new(access: Access) -> Self {
        let config = Config::builder()
            .http_status_as_error(false)
            // The browser follows them
            .max_redirects(0)
            // It would look names up itself, past the check of the addresses
            .proxy(None)
            .tls_config(
                TlsConfig::builder()
                    .unversioned_rustls_crypto_provider(cryptography())
                    .build(),
            )
            .user_agent("")
            .accept("")
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build();
        let connector = DefaultConnector::default();
        Self(Arc::new(Shared {
            agent: Agent::with_parts(config, connector, Lookup(access)),
            secure: Mutex::default(),
        }))
    }

    /// Take a connection to `site`, the name for browsers that do not say it
    /// themselves. Without one it is for the provider.
    pub fn open(&self, site: Option<String>) -> Web {
        let (to_worker, requests) = channel();
        // A slow line must not make the whole download wait here
        let (answers, from_worker) = sync_channel(8);
        let shared = self.0.clone();
        std::thread::spawn(move || {
            // The other end is gone when it fails
            let _ = serve(&shared, site.as_deref(), &requests, &answers);
        });
        Web {
            to_worker: Some(to_worker),
            from_worker,
            waiting: Vec::new(),
            at: 0,
        }
    }
}

/// The end of a web connection that the TCP connection uses
pub struct Web {
    to_worker: Option<Sender<Vec<u8>>>,
    from_worker: Receiver<Vec<u8>>,
    waiting: Vec<u8>,
    at: usize,
}

impl Web {
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at == self.waiting.len() {
            match self.from_worker.try_recv() {
                Ok(data) => (self.waiting, self.at) = (data, 0),
                Err(TryRecvError::Empty) => return Err(ErrorKind::WouldBlock.into()),
                Err(TryRecvError::Disconnected) => return Ok(0),
            }
        }
        let rest = &self.waiting[self.at..];
        let length = rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&rest[..length]);
        self.at += length;
        Ok(length)
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // What comes after the request is not needed
        if let Some(worker) = &self.to_worker {
            let _ = worker.send(data.to_vec());
        }
        Ok(data.len())
    }

    pub fn finish(&mut self) {
        self.to_worker = None;
    }
}

/// The browser has closed the connection
struct Gone;

type Answers = SyncSender<Vec<u8>>;

fn send(answers: &Answers, data: Vec<u8>) -> Result<(), Gone> {
    // An empty part would be taken for the end
    if data.is_empty() {
        return Ok(());
    }
    answers.send(data).map_err(|_| Gone)
}

fn send_page(answers: &Answers, status: &str, page: &str) -> Result<(), Gone> {
    let length = page.len();
    let head = format!(
        "HTTP/1.0 {status}\r\nContent-Type: text/html\r\nContent-Length: {length}\r\n\
         Connection: close\r\n\r\n"
    );
    send(answers, [head.as_bytes(), page.as_bytes()].concat())
}

fn send_error(answers: &Answers, status: &str, why: &str) -> Result<(), Gone> {
    let why = why.replace('&', "&amp;").replace('<', "&lt;");
    let page = format!(
        "<html><head><title>{status}</title></head><body bgcolor=\"#ffffff\">\
         <h1>{status}</h1><p>{why}</p><hr><i>Hemulator Internet</i></body></html>"
    );
    send_page(answers, status, &page)
}

/// A request of the browser
struct Asked {
    method: String,
    target: String,
    headers: Vec<(String, Vec<u8>)>,
    body: Vec<u8>,
}

fn receive_request(requests: &Receiver<Vec<u8>>) -> Result<Option<Asked>, Gone> {
    let mut data = Vec::new();
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > HEAD_LIMIT {
            return Ok(None);
        }
        data.extend(requests.recv().map_err(|_| Gone)?);
    };
    let head = data[..end].to_vec();
    let mut lines = head.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    let first = lines.next().unwrap_or_default();
    let first = String::from_utf8_lossy(first).into_owned();
    let mut words = first.split_whitespace();
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    let headers: Vec<_> = lines
        .filter_map(|line| {
            let colon = line.iter().position(|&b| b == b':')?;
            let name = std::str::from_utf8(&line[..colon]).ok()?;
            let value = line[colon + 1..].trim_ascii().to_vec();
            Some((name.to_ascii_lowercase(), value))
        })
        .collect();
    let mut body = data.split_off(end + 4);
    let length = headers.iter().find(|(name, _)| name == "content-length");
    let length = length.and_then(|(_, value)| std::str::from_utf8(value).ok()?.parse().ok());
    let length = length.unwrap_or(0);
    if length > REQUEST_LIMIT {
        return Ok(None);
    }
    while body.len() < length {
        body.extend(requests.recv().map_err(|_| Gone)?);
    }
    // Some old browsers send a line end that they do not count
    body.truncate(length);
    Ok(Some(Asked {
        method: method.to_ascii_uppercase(),
        target: target.into(),
        headers,
        body,
    }))
}

fn serve(
    shared: &Shared,
    site: Option<&str>,
    requests: &Receiver<Vec<u8>>,
    answers: &Answers,
) -> Result<(), Gone> {
    let Some(asked) = receive_request(requests)? else {
        return send_error(answers, "400 Bad Request", "This is not a web request.");
    };
    // A browser with this as its proxy sends whole addresses
    let address = if let Some(rest) = asked.target.strip_prefix("http://") {
        rest.to_string()
    } else if asked.target.starts_with('/') {
        let host = asked.headers.iter().find(|(name, _)| name == "host");
        let host = host.and_then(|(_, value)| std::str::from_utf8(value).ok());
        let Some(site) = site else {
            return send_page(answers, "200 OK", START_PAGE);
        };
        let host = host.filter(|host| !host.is_empty()).unwrap_or(site);
        format!("{host}{}", asked.target)
    } else {
        let why = "Only web pages can be fetched here.";
        return send_error(answers, "501 Not Implemented", why);
    };
    let (host, path) = address.split_at(address.find('/').unwrap_or(address.len()));
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix(":80").unwrap_or(&host);
    if host == "hemulator" || host == "www.hemulator" {
        return send_page(answers, "200 OK", START_PAGE);
    }
    let path = if path.is_empty() { "/" } else { path };
    match fetch(shared, &asked, host, path) {
        Ok(response) => send_response(answers, response, asked.method == "HEAD"),
        Err(error) => {
            let why = match error {
                Error::HostNotFound | Error::Io(_) | Error::ConnectionFailed => {
                    format!("{host} cannot be found or does not answer.")
                }
                Error::Timeout(_) => format!("{host} does not answer in time."),
                error => format!("{host}: {error}"),
            };
            send_error(answers, "502 Bad Gateway", &why)
        }
    }
}

type Response = ureq::http::Response<Body>;

/// Whether `location` is the same address with encryption
fn is_secure_twin(location: &str, host: &str, path: &str) -> bool {
    let Some(rest) = location.strip_prefix("https://") else {
        return false;
    };
    let at = rest.find('/').unwrap_or(rest.len());
    let (to_host, to_path) = rest.split_at(at);
    let to_host = to_host.strip_suffix(":443").unwrap_or(to_host);
    let to_path = if to_path.is_empty() { "/" } else { to_path };
    to_host.eq_ignore_ascii_case(host) && to_path == path
}

/// Ask the site, encrypted when it wants that
fn fetch(shared: &Shared, asked: &Asked, host: &str, path: &str) -> Result<Response, Error> {
    let known = |hosts: &Mutex<HashSet<String>>| {
        let hosts = hosts.lock().unwrap_or_else(|e| e.into_inner());
        hosts.contains(host)
    };
    if known(&shared.secure) {
        return ask(shared, asked, "https", host, path);
    }
    let response = ask(shared, asked, "http", host, path);
    let wants_secure = match &response {
        Ok(response) => {
            let location = response.headers().get("location");
            let location = location.and_then(|location| location.to_str().ok());
            response.status().is_redirection()
                && location.is_some_and(|location| is_secure_twin(location, host, path))
        }
        // Nobody at port 80, which is common for new sites
        Err(Error::Io(_) | Error::ConnectionFailed | Error::Timeout(_)) => !host.contains(':'),
        Err(_) => false,
    };
    if !wants_secure {
        return response;
    }
    let secure = ask(shared, asked, "https", host, path);
    if secure.is_ok() {
        let mut hosts = shared.secure.lock().unwrap_or_else(|e| e.into_inner());
        hosts.insert(host.into());
        return secure;
    }
    response.or(secure)
}

fn ask(
    shared: &Shared,
    asked: &Asked,
    scheme: &str,
    host: &str,
    path: &str,
) -> Result<Response, Error> {
    let mut request = Request::builder()
        .method(asked.method.as_str())
        .uri(format!("{scheme}://{host}{path}"));
    for (name, value) in &asked.headers {
        // Those that are about this connection, and not about the page
        let own = matches!(
            name.as_str(),
            "host"
                | "connection"
                | "proxy-connection"
                | "keep-alive"
                | "accept-encoding"
                | "content-length"
                | "transfer-encoding"
                | "upgrade"
                | "te"
                | "expect"
        );
        if own {
            continue;
        }
        let mut value = value.clone();
        if scheme == "https" && matches!(name.as_str(), "referer" | "origin") {
            value = replace(&value, b"http://", b"https://");
        }
        request = request.header(name, value);
    }
    if matches!(asked.method.as_str(), "POST" | "PUT") {
        shared.agent.run(request.body(asked.body.clone())?)
    } else {
        shared.agent.run(request.body(())?)
    }
}

fn send_response(answers: &Answers, response: Response, head_only: bool) -> Result<(), Gone> {
    let (parts, mut body) = response.into_parts();
    let status = parts.status;
    let reason = status.canonical_reason().unwrap_or("Unknown");
    let mut head = format!("HTTP/1.0 {} {reason}\r\n", status.as_u16()).into_bytes();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let kind = header("content-type").unwrap_or_default();
    let (media, parameters) = kind.split_once(';').unwrap_or((kind, ""));
    let media = media.trim().to_ascii_lowercase();
    let is_text = matches!(media.as_str(), "text/html" | "text/css" | "text/plain");
    let is_text = is_text && !head_only && status.as_u16() != 206;
    let is_encoded = parts.headers.contains_key("content-encoding");
    for (name, value) in &parts.headers {
        let mut value = value.as_bytes().to_vec();
        match name.as_str() {
            "connection"
            | "keep-alive"
            | "transfer-encoding"
            | "content-encoding"
            | "strict-transport-security"
            | "content-security-policy"
            | "alt-svc"
            | "upgrade" => continue,
            "content-length" if is_text || is_encoded => continue,
            // Some browsers take the parameters for a part of the type
            "content-type" if is_text => value = media.clone().into_bytes(),
            "location" | "content-location" | "refresh" => {
                value = replace(&value, b"https://", b"http://");
            }
            // The browser would never send it back
            "set-cookie" => value = plain_cookie(&value),
            _ => {}
        }
        head.extend(name.as_str().bytes());
        head.extend(b": ");
        head.extend(value);
        head.extend(b"\r\n");
    }
    head.extend(b"Connection: close\r\n");
    if is_text {
        let limited = body.with_config().limit(PAGE_LIMIT);
        let Ok(page) = limited.read_to_vec() else {
            return send_error(answers, "502 Bad Gateway", "The page ended too early.");
        };
        let page = simplify(&page, parameters, media == "text/html");
        head.extend(format!("Content-Length: {}\r\n\r\n", page.len()).bytes());
        head.extend(page);
        return send(answers, head);
    }
    head.extend(b"\r\n");
    send(answers, head)?;
    if head_only {
        return Ok(());
    }
    let mut reader = body.as_reader();
    let mut buffer = [0; 4096];
    while let Ok(length @ 1..) = reader.read(&mut buffer) {
        send(answers, buffer[..length].to_vec())?;
    }
    Ok(())
}

fn plain_cookie(value: &[u8]) -> Vec<u8> {
    let parts = value.split(|&b| b == b';').filter(|part| {
        let part = part.trim_ascii().to_ascii_lowercase();
        part != b"secure" && part != b"partitioned" && !part.starts_with(b"samesite")
    });
    parts.collect::<Vec<_>>().join(&b';')
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() >= from.len() && rest[..from.len()].eq_ignore_ascii_case(from) {
            result.extend(to);
            rest = &rest[from.len()..];
        } else {
            result.push(rest[0]);
            rest = &rest[1..];
        }
    }
    result
}

/// Leave out the scripts that an old browser would take for its own: data in
/// JSON, and modules
fn without_new_scripts(page: &str) -> String {
    let lower = page.to_ascii_lowercase();
    let mut result = String::with_capacity(page.len());
    let mut at = 0;
    while let Some(start) = lower[at..].find("<script").map(|n| at + n) {
        let Some(tag_end) = lower[start..].find('>').map(|n| start + n) else {
            break;
        };
        let end = lower[tag_end..]
            .find("</script>")
            .map_or(page.len(), |n| tag_end + n + "</script>".len());
        let tag = &lower[start..tag_end];
        let is_new = ["json", "module", "importmap", "speculationrules"]
            .iter()
            .any(|kind| tag.contains("type=") && tag.contains(kind));
        result += &page[at..if is_new { start } else { end }];
        at = end;
    }
    result + &page[at..]
}

/// Make a page fit for an old browser: links without encryption, and the
/// characters of Windows instead of UTF-8
fn simplify(page: &[u8], parameters: &str, is_html: bool) -> Vec<u8> {
    let page = replace(page, b"https://", b"http://");
    let parameters = parameters.to_ascii_lowercase();
    let is_unicode = !parameters.contains("charset") || parameters.contains("utf-8");
    let Some(text) = std::str::from_utf8(&page).ok().filter(|_| is_unicode) else {
        return page;
    };
    let text = if is_html {
        &without_new_scripts(text)
    } else {
        text
    };
    let mut result = Vec::with_capacity(text.len());
    for character in text.chars() {
        push_windows_1252(&mut result, character);
    }
    if is_html {
        replace(&result, b"charset=utf-8", b"charset=windows-1252")
    } else {
        result
    }
}

/// Add `character` in code page 1252, or something like it
fn push_windows_1252(text: &mut Vec<u8>, character: char) {
    const UPPER: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8D}Ž\u{8F}\u{90}‘’“”•–—˜™š›œ\u{9D}žŸ";
    let code = u32::from(character);
    if code < 0x80 || (0xA0..0x100).contains(&code) {
        text.push(code as u8);
    } else if let Some(at) = UPPER.chars().position(|upper| upper == character) {
        text.push(0x80 + at as u8);
    } else {
        let similar: &[u8] = match character {
            '\u{2000}'..='\u{200A}' | '\u{202F}' => b" ",
            '\u{200B}'..='\u{200F}' | '\u{FEFF}' | '\u{FE00}'..='\u{FE0F}' => b"",
            '\u{2010}' | '\u{2011}' | '\u{2212}' => b"-",
            '←' => b"<-",
            '→' => b"->",
            _ => b"?",
        };
        text.extend(similar);
    }
}

const START_PAGE: &str = r##"<html>
<head><title>Welcome to Hemulator Internet</title></head>
<body bgcolor="#ffffff" text="#000000" link="#0000ff" vlink="#800080">
<center>
<h1>Hemulator Internet</h1>
<b>You are connected.</b>
<p>
This page comes from the emulator itself.
Type an address without <tt>https://</tt> above, or try one of these:
</p>
<table border="1" cellpadding="6">
<tr><td><a href="http://info.cern.ch/">info.cern.ch</a></td>
<td>The first web site</td></tr>
<tr><td><a href="http://theoldnet.com/">theoldnet.com</a></td>
<td>The web as it was, for old browsers</td></tr>
<tr><td><a href="http://frogfind.com/">frogfind.com</a></td>
<td>Searches the web, and shows pages as plain text</td></tr>
<tr><td><a href="http://wiby.me/">wiby.me</a></td>
<td>Finds simple pages made by people</td></tr>
</table>
<p>
Sites that need encryption work too: the emulator takes care of it.
Those made with a lot of script do not.
</p>
<hr>
<a href="http://hemulator.56k.guru/">hemulator.56k.guru</a>
</center>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// A site that answers one request, and what it was asked
    fn site(answer: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2000];
            let length = stream.read(&mut request).unwrap();
            stream.write_all(answer).unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });
        (address, asked)
    }

    fn browse(access: Access, site: Option<&str>, request: &str) -> String {
        let mut web = WebServer::new(access).open(site.map(Into::into));
        web.write(request.as_bytes()).unwrap();
        let mut page: Vec<u8> = Vec::new();
        let mut buffer = [0; 500];
        loop {
            match web.read(&mut buffer) {
                Ok(0) => break,
                Ok(length) => page.extend(&buffer[..length]),
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        page.iter().map(|&b| char::from(b)).collect()
    }

    #[test]
    fn a_page_is_made_fit_for_an_old_browser() {
        let (address, asked) = site(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\n\
             Transfer-Encoding: chunked\r\nSet-Cookie: a=b; Secure; Path=/; SameSite=Lax\r\n\r\n\
             36\r\n<meta charset=utf-8><a href=\"HTTPS://a.b\">å–✓</a>\r\n0\r\n\r\n"
                .as_bytes(),
        );
        let request = "GET /x?y=1 HTTP/1.0\r\nUser-Agent: Mozilla/2.0\r\n\
                       Accept-Encoding: x\r\n\r\n";
        let page = browse(Access::LocalNetwork, Some(&address), request);
        let (head, body) = page.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            body,
            "<meta charset=windows-1252><a href=\"http://a.b\">\u{E5}\u{96}?</a>"
        );
        assert!(head.starts_with("HTTP/1.0 200 OK\r\n"), "{head}");
        assert!(head.contains("content-type: text/html\r\n"), "{head}");
        assert!(head.contains("set-cookie: a=b; Path=/\r\n"), "{head}");
        assert!(!head.contains("chunked"), "{head}");
        let asked = asked.join().unwrap().to_lowercase();
        assert!(asked.starts_with("get /x?y=1 http/1.1\r\n"), "{asked}");
        assert!(asked.contains("user-agent: mozilla/2.0\r\n"), "{asked}");
        assert!(!asked.contains("accept-encoding: x"), "{asked}");
    }

    #[test]
    fn files_and_forms_go_through_unchanged() {
        let (address, asked) = site(
            b"HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: 9\r\n\r\nhttps://\xFF",
        );
        let request = format!(
            "POST / HTTP/1.0\r\nHost: {address}\r\nContent-Type: a/b\r\n\
             Content-Length: 3\r\n\r\nq=1\r\n"
        );
        let page = browse(Access::LocalNetwork, Some("other"), &request);
        assert!(page.contains("content-length: 9\r\n"), "{page}");
        assert!(page.ends_with("\r\n\r\nhttps://\u{FF}"), "{page}");
        let asked = asked.join().unwrap();
        assert!(asked.to_lowercase().contains("content-length: 3\r\n"));
    }

    #[test]
    fn the_local_network_is_out_of_reach() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let request = format!("GET http://{address}/ HTTP/1.0\r\n\r\n");
        let page = browse(Access::Internet, None, &request);
        assert!(page.starts_with("HTTP/1.0 502 "), "{page}");
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err());
    }

    #[test]
    fn the_provider_has_a_page() {
        for request in ["GET / HTTP/1.0", "GET http://hemulator/ HTTP/1.0"] {
            let page = browse(Access::Internet, None, &format!("{request}\r\n\r\n"));
            assert!(page.contains("You are connected"));
        }
        let page = browse(Access::Internet, None, "CONNECT a:443 HTTP/1.0\r\n\r\n");
        assert!(page.starts_with("HTTP/1.0 501 "));
    }

    #[test]
    fn encrypted_twins() {
        let twin = |location| is_secure_twin(location, "a.b", "/");
        assert!(twin("https://a.b") && twin("https://A.b:443/"));
        assert!(!twin("https://www.a.b/") && !twin("http://a.b/") && !twin("https://a.b/x"));
    }

    #[test]
    fn scripts_that_are_too_new() {
        let page = "a<script>1</script>b<SCRIPT type=\"application/ld+json\">{}</SCRIPT>c\
                    <script src=x type=module></script>d<script type=text/javascript>2</script>";
        assert_eq!(
            without_new_scripts(page),
            "a<script>1</script>bcd<script type=text/javascript>2</script>"
        );
        assert_eq!(without_new_scripts("a<script type=module>x"), "a");
        assert_eq!(without_new_scripts("a<script"), "a<script");
    }
}
