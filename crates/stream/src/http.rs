//! Where a client starts: what the server is, pairing, the list of apps, and starting one.
//!
//! Plain HTTP is for what a stranger may ask. All else needs HTTPS and the certificate of a
//! client that is paired.

use crate::session::Session;
use crate::{crypto, spawn, xml, Shared};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection, SignatureScheme,
};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The first number makes clients use the newest protocol. The negative last one tells them
/// that this is not Nvidia's own server, which has other limits.
const VERSION: &str = "7.1.431.-1";
const GFE_VERSION: &str = "3.23.0.74";
/// The video formats: H.264 with 8 bits
const VIDEO_FORMATS: &str = "1";

const TIMEOUT: Duration = Duration::from_secs(10);
const LONGEST_REQUEST: u64 = 16 * 1024;
const MOST_CONNECTIONS: usize = 32;

/// ring needs no C compiler, unlike the one that also resists quantum computers. The clients
/// of this protocol do not know about that.
#[allow(deprecated)]
fn provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn listen(shared: &Arc<Shared>, http: TcpListener, https: TcpListener) -> io::Result<()> {
    let key = PrivatePkcs8KeyDer::from(shared.identity.key.clone());
    let certificate = CertificateDer::from(shared.identity.certificate.clone());
    let config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_safe_default_protocol_versions()
        .and_then(|config| {
            config
                .with_client_cert_verifier(Arc::new(AnyClient))
                .with_single_cert(vec![certificate], key.into())
        })
        .map_err(io::Error::other)?;
    accept(shared, http, None);
    accept(shared, https, Some(Arc::new(config)));
    Ok(())
}

fn accept(shared: &Arc<Shared>, listener: TcpListener, tls: Option<Arc<ServerConfig>>) {
    let shared = shared.clone();
    spawn("http", move || {
        let open = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Such as too many open files: the next one comes at once
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if open.load(Ordering::Relaxed) >= MOST_CONNECTIONS {
                continue;
            }
            open.fetch_add(1, Ordering::Relaxed);
            let (shared, tls, open) = (shared.clone(), tls.clone(), open.clone());
            spawn("http client", move || {
                if let Err(error) = handle(&shared, stream, tls) {
                    log::debug!("HTTP: {error}");
                }
                open.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
}

fn handle(shared: &Shared, stream: TcpStream, tls: Option<Arc<ServerConfig>>) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let (client, server) = (stream.peer_addr()?.ip(), stream.local_addr()?.ip());
    let caller = |paired| Caller {
        client: client.to_canonical(),
        server: server.to_canonical(),
        secure: paired,
    };
    let Some(config) = tls else {
        return talk(shared, stream, &caller(None));
    };
    let mut connection = ServerConnection::new(config).map_err(io::Error::other)?;
    let mut tcp = stream;
    while connection.is_handshaking() {
        connection.complete_io(&mut tcp)?;
    }
    let paired = connection
        .peer_certificates()
        .and_then(|chain| chain.first())
        .is_some_and(|certificate| shared.pairings.is_paired(certificate));
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    talk(shared, &mut stream, &caller(Some(paired)))?;
    stream.conn.send_close_notify();
    stream.flush()
}

struct Caller {
    client: IpAddr,
    server: IpAddr,
    /// Over HTTPS: whether it is a client that is paired
    secure: Option<bool>,
}

struct Request {
    post: bool,
    path: String,
    values: Vec<(String, String)>,
    /// Has the header that a web page cannot send without being allowed to
    own: bool,
}

impl Request {
    fn read(stream: impl Read) -> io::Result<Self> {
        let mut lines = BufReader::new(stream.take(LONGEST_REQUEST));
        let mut first = String::new();
        lines.read_line(&mut first)?;
        let mut own = false;
        loop {
            let mut line = String::new();
            if lines.read_line(&mut line)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            own |= line.to_ascii_lowercase().starts_with("x-hemulator:");
            if line.trim_end().is_empty() {
                break;
            }
        }
        let mut words = first.split_whitespace();
        let post = words.next() == Some("POST");
        let target = words.next().unwrap_or("/");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Ok(Self {
            post,
            path: path.to_string(),
            values: parse_query(query),
            own,
        })
    }

    fn get(&self, name: &str) -> Option<&str> {
        let value = self.values.iter().find(|(key, _)| key == name);
        value.map(|(_, value)| value.as_str())
    }

    fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        crypto::from_hex(self.get(name)?)
    }

    fn number(&self, name: &str) -> Option<u32> {
        self.get(name)?.parse().ok()
    }
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    let decode = |text: &str| {
        let mut out = Vec::new();
        let mut bytes = text.bytes();
        while let Some(byte) = bytes.next() {
            let escaped = || Some((bytes.clone().next()?, bytes.clone().nth(1)?));
            let code = (byte == b'%').then(escaped).flatten().and_then(|(a, b)| {
                crypto::from_hex(&format!("{}{}", char::from(a), char::from(b)))
            });
            match code {
                Some(code) => {
                    out.extend(code);
                    bytes.nth(1);
                }
                None => out.push(if byte == b'+' { b' ' } else { byte }),
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (decode(key), decode(value)))
        .collect()
}

enum Answer {
    Xml(String),
    Png(Vec<u8>),
    Nothing(u16),
}

fn talk(shared: &Shared, mut stream: impl Read + Write, caller: &Caller) -> io::Result<()> {
    let request = Request::read(&mut stream)?;
    log::debug!("{} asks for {}", caller.client, request.path);
    let (status, kind, body) = match answer(shared, &request, caller) {
        Answer::Xml(text) => (200, "application/xml", text.into_bytes()),
        Answer::Png(data) => (200, "image/png", data),
        Answer::Nothing(status) => (status, "text/plain", Vec::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status} \r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)?;
    stream.flush()
}

fn answer(shared: &Shared, request: &Request, caller: &Caller) -> Answer {
    match (request.path.as_str(), caller.secure) {
        ("/serverinfo", _) => Answer::Xml(server_info(shared, caller)),
        ("/pair", _) => Answer::Xml(pair(shared, request, caller)),
        ("/hemulator/pin", None) if caller.client.is_loopback() && request.post && request.own => {
            let entered = request
                .get("pin")
                .is_some_and(|pin| shared.pairings.enter_pin(pin));
            Answer::Nothing(if entered { 204 } else { 409 })
        }
        ("/applist" | "/appasset" | "/launch" | "/resume" | "/cancel", Some(true)) => {
            app(shared, request, caller)
        }
        ("/applist" | "/appasset" | "/launch" | "/resume" | "/cancel", _) => {
            Answer::Xml(xml::error(401, "Pair with this server first"))
        }
        _ => Answer::Nothing(404),
    }
}

fn server_info(shared: &Shared, caller: &Caller) -> String {
    let running = shared.host.running().unwrap_or(0);
    xml::ok(&[
        ("hostname", &shared.name),
        ("appversion", VERSION),
        ("GfeVersion", GFE_VERSION),
        ("uniqueid", &shared.identity.id()),
        ("HttpsPort", &shared.ports.https.to_string()),
        ("ExternalPort", &shared.ports.http.to_string()),
        // Only needed to wake the computer up
        ("mac", "00:00:00:00:00:00"),
        ("LocalIP", &caller.server.to_string()),
        ("MaxLumaPixelsHEVC", "0"),
        ("ServerCodecModeSupport", VIDEO_FORMATS),
        (
            "PairStatus",
            if caller.secure == Some(true) {
                "1"
            } else {
                "0"
            },
        ),
        ("currentgame", &running.to_string()),
        (
            "state",
            if running == 0 {
                "SUNSHINE_SERVER_FREE"
            } else {
                "SUNSHINE_SERVER_BUSY"
            },
        ),
    ])
}

fn pair(shared: &Shared, request: &Request, caller: &Caller) -> String {
    let (pairings, identity, client) = (&shared.pairings, &shared.identity, caller.client);
    let refused = || xml::ok(&[("paired", "0")]);
    let hex = |name, value: Option<Vec<u8>>| match value {
        Some(value) => xml::ok(&[("paired", "1"), (name, &crypto::hex(&value))]),
        None => refused(),
    };
    if request.get("phrase") == Some("getservercert") {
        let (Some(certificate), Some(salt)) = (request.bytes("clientcert"), request.bytes("salt"))
        else {
            return refused();
        };
        log::info!("{client} wants to pair. Enter the PIN that it shows.");
        if !pairings.begin(client, &certificate, salt) {
            return refused();
        }
        hex("plaincert", Some(identity.pem().into_bytes()))
    } else if request.get("phrase") == Some("pairchallenge") {
        let paired = if caller.secure == Some(true) {
            "1"
        } else {
            "0"
        };
        xml::ok(&[("paired", paired)])
    } else if let Some(challenge) = request.bytes("clientchallenge") {
        hex(
            "challengeresponse",
            pairings.answer(identity, client, &challenge),
        )
    } else if let Some(hash) = request.bytes("serverchallengeresp") {
        hex("pairingsecret", pairings.reveal(identity, client, &hash))
    } else if let Some(secret) = request.bytes("clientpairingsecret") {
        let paired = pairings.finish(client, &secret);
        log::info!(
            "{client} {}",
            if paired {
                "is paired"
            } else {
                "had the wrong PIN"
            }
        );
        xml::ok(&[("paired", if paired { "1" } else { "0" })])
    } else {
        refused()
    }
}

/// What only a client that is paired may do
fn app(shared: &Shared, request: &Request, caller: &Caller) -> Answer {
    let host = &shared.host;
    Answer::Xml(match request.path.as_str() {
        "/applist" => {
            let mut apps = String::new();
            for app in host.apps() {
                let title = xml::escape(&app.title);
                let id = app.id;
                apps += &format!(
                    "<App><AppTitle>{title}</AppTitle><ID>{id}</ID><IsHdrSupported>0</IsHdrSupported></App>"
                );
            }
            xml::root(200, "OK", &apps)
        }
        "/appasset" => {
            let cover = request.number("appid").and_then(|app| host.cover(app));
            return cover.map_or(Answer::Nothing(404), Answer::Png);
        }
        "/cancel" => {
            shared.set_session(None);
            host.quit();
            xml::ok(&[("cancel", "1")])
        }
        path => {
            let Some(session) = Session::new(
                caller.client,
                request.bytes("rikey"),
                request.get("rikeyid"),
            ) else {
                return Answer::Xml(xml::error(400, "The client sent no key"));
            };
            let url = match caller.server {
                IpAddr::V4(ip) => format!("rtsp://{ip}:{}", shared.ports.rtsp),
                IpAddr::V6(ip) => format!("rtsp://[{ip}]:{}", shared.ports.rtsp),
            };
            let started = if path == "/launch" {
                let app = request.number("appid").unwrap_or(0);
                if let Err(reason) = host.launch(app) {
                    return Answer::Xml(xml::error(503, &reason));
                }
                "gamesession"
            } else if host.running().is_none() {
                return Answer::Xml(xml::error(503, "Nothing runs"));
            } else {
                "resume"
            };
            shared.set_session(Some(Arc::new(session)));
            xml::ok(&[("sessionUrl0", &url), (started, "1")])
        }
    })
}

/// Lets anyone connect who has the key of their certificate. Which certificates are paired
/// is looked up later, so that the others get an answer.
#[derive(Debug)]
struct AnyClient;

impl ClientCertVerifier for AnyClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = provider().signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signed, &algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = provider().signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signed, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_has_its_path_and_values() {
        let text = "GET /launch?appid=5&title=Q%2Abert+2%zz&x HTTP/1.1\r\nHost: a\r\n\r\n";
        let request = Request::read(text.as_bytes()).unwrap();
        assert_eq!(request.path, "/launch");
        assert_eq!(request.number("appid"), Some(5));
        assert_eq!(request.get("title"), Some("Q*bert 2%zz"));
        assert!(!request.post && !request.own);

        let request =
            Request::read(&b"POST /cancel HTTP/1.1\r\nX-Hemulator: 1\r\n\r\n"[..]).unwrap();
        assert!(request.path == "/cancel" && request.post && request.own);
        assert!(Request::read(&b"GET / HTTP/1.1\r\nHost"[..]).is_err());
    }
}
