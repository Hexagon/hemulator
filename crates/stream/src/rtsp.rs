//! The client and the server agree about picture and sound.
//!
//! Each request comes in a connection of its own. Only the client that started an app last
//! gets an answer.

use crate::session::{Agreed, Colors, Config, Session};
use crate::{lock, spawn, Ports, Shared};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const LONGEST_REQUEST: usize = 64 * 1024;

/// What can be encrypted, as in `encryptionSupported`
const ENCRYPT_CONTROL: u32 = 1;
const ENCRYPT_AUDIO: u32 = 4;

pub fn listen(shared: &Arc<Shared>, listener: TcpListener) {
    let shared = shared.clone();
    // One at a time is enough: there is one client
    spawn("rtsp", move || loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Err(error) = handle(&shared, stream) {
                    log::debug!("RTSP: {error}");
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    });
}

fn handle(shared: &Shared, mut stream: TcpStream) -> io::Result<()> {
    let client = stream.peer_addr()?.ip().to_canonical();
    let Some(session) = shared.session().filter(|session| session.client == client) else {
        return Ok(());
    };
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let request = Request::read(&mut stream)?;
    log::debug!("RTSP {} {}", request.method, request.target);
    stream.write_all(answer(&session, &shared.ports, &request).as_bytes())
}

struct Request {
    method: String,
    target: String,
    /// The number of the request, which the answer repeats
    number: String,
    body: String,
}

impl Request {
    fn read(stream: &mut impl Read) -> io::Result<Self> {
        let mut data = Vec::new();
        loop {
            if let Some(request) = Self::parse(&data) {
                return Ok(request);
            }
            let mut part = [0; 2048];
            let length = stream.read(&mut part)?;
            if length == 0 || data.len() > LONGEST_REQUEST {
                return Err(io::ErrorKind::InvalidData.into());
            }
            data.extend(&part[..length]);
        }
    }

    /// `None` if it is not all there yet
    fn parse(data: &[u8]) -> Option<Self> {
        let end = data.windows(4).position(|end| end == b"\r\n\r\n")?;
        let (head, body) = (String::from_utf8_lossy(&data[..end]), &data[end + 4..]);
        let header = |name: &str| {
            head.lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        let length = header("Content-Length").and_then(|length| length.parse().ok());
        let body = body.get(..length.unwrap_or(0))?;
        let mut first = head.lines().next()?.split_whitespace().map(str::to_string);
        Some(Self {
            method: first.next()?,
            target: first.next()?,
            number: header("CSeq").unwrap_or("0").to_string(),
            body: String::from_utf8_lossy(body).into_owned(),
        })
    }
}

fn answer(session: &Session, ports: &Ports, request: &Request) -> String {
    let reply = |status: &str, headers: &str, body: &str| {
        let number = &request.number;
        let length = match body.len() {
            0 => String::new(),
            length => format!("Content-Length: {length}\r\n"),
        };
        format!("RTSP/1.0 {status}\r\nCSeq: {number}\r\n{headers}{length}\r\n{body}")
    };
    match request.method.as_str() {
        "OPTIONS" => reply(
            "200 OK",
            "Public: OPTIONS DESCRIBE SETUP ANNOUNCE PLAY\r\n",
            "",
        ),
        "DESCRIBE" => reply("200 OK", "", &describe()),
        "SETUP" => {
            let (port, password) = if request.target.contains("streamid=video") {
                (
                    ports.video,
                    format!("X-SS-Ping-Payload: {}", session.video.password),
                )
            } else if request.target.contains("streamid=audio") {
                (
                    ports.audio,
                    format!("X-SS-Ping-Payload: {}", session.audio.password),
                )
            } else if request.target.contains("streamid=control") {
                (
                    ports.control,
                    format!("X-SS-Connect-Data: {}", session.password),
                )
            } else {
                return reply("404 Not Found", "", "");
            };
            let headers = format!(
                "Session: Hemulator;timeout = 90\r\nTransport: server_port={port}\r\n{password}\r\n"
            );
            reply("200 OK", &headers, "")
        }
        "ANNOUNCE" => match agree(&request.body) {
            Some(agreed) => {
                log::info!("{} gets {:?}", session.client, agreed.config);
                *lock(&session.agreed) = Some(agreed);
                reply("200 OK", "", "")
            }
            None => reply("400 Bad Request", "", ""),
        },
        "PLAY" => reply("200 OK", "", ""),
        _ => reply("501 Not Implemented", "", ""),
    }
}

/// What the server can do. H.264 needs no line of its own.
fn describe() -> String {
    let encryption = ENCRYPT_CONTROL | ENCRYPT_AUDIO;
    // Sound with two channels in one Opus stream: channels, streams, pairs, then the order
    format!(
        "a=x-ss-general.featureFlags:0\n\
         a=x-ss-general.encryptionSupported:{encryption}\n\
         a=fmtp:97 surround-params=21101\n"
    )
}

/// Read what the client wants, and keep it within what works
fn agree(body: &str) -> Option<Agreed> {
    let text = |name: &str| {
        body.lines()
            .filter_map(|line| line.strip_prefix("a=")?.split_once(':'))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.trim())
    };
    let number = |name: &str| text(name)?.parse::<u32>().ok();
    if number("x-nv-vqos[0].bitStreamFormat").unwrap_or(0) != 0 {
        log::warn!("The client wants another video format than H.264");
        return None;
    }
    let size = |name| number(name).filter(|size| (64..=4096).contains(size));
    let asked = number("x-ml-video.configuredBitrateKbps")
        .or_else(|| number("x-nv-vqos[0].bw.maximumBitrateKbps"));
    let color_mode = number("x-nv-video[0].encoderCscMode").unwrap_or(2);
    Some(Agreed {
        config: Config {
            // The picture is stored with half the colors in both directions
            width: size("x-nv-video[0].clientViewportWd")? & !1,
            height: size("x-nv-video[0].clientViewportHt")? & !1,
            fps: number("x-nv-video[0].maxFPS")?.clamp(10, 240),
            kilobits: asked.unwrap_or(10_000).clamp(500, 150_000),
            colors: Colors {
                hd: color_mode >> 1 != 0,
                full: color_mode & 1 != 0,
            },
        },
        packet_size: number("x-nv-video[0].packetSize")?.clamp(256, 1392) as usize,
        least_parity: number("x-nv-vqos[0].fec.minRequiredFecPackets")
            .unwrap_or(0)
            .min(8) as usize,
        encrypt_audio: number("x-ss-general.encryptionEnabled").unwrap_or(0) & ENCRYPT_AUDIO != 0,
        audio_packet: match number("x-nv-aqos.packetDuration") {
            Some(10) => 10,
            _ => 5,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let client = std::net::Ipv4Addr::LOCALHOST.into();
        Session::new(client, Some(vec![1; 16]), Some("-5")).unwrap()
    }

    fn ask(session: &Session, text: &str) -> String {
        let request = Request::read(&mut text.as_bytes()).unwrap();
        answer(session, &Ports::default(), &request)
    }

    #[test]
    fn each_stream_has_its_port_and_password() {
        let session = session();
        let reply = ask(
            &session,
            "SETUP streamid=video/0/0 RTSP/1.0\r\nCSeq: 3\r\n\r\n",
        );
        assert!(reply.starts_with("RTSP/1.0 200 OK\r\nCSeq: 3\r\n"));
        assert!(reply.contains("server_port=47998\r\n"));
        assert!(reply.contains(&format!(
            "X-SS-Ping-Payload: {}\r\n",
            session.video.password
        )));
        assert_eq!(session.video.password.len(), 16);
        let reply = ask(
            &session,
            "SETUP streamid=control/13/0 RTSP/1.0\r\nCSeq: 4\r\n\r\n",
        );
        assert!(reply.contains(&format!("X-SS-Connect-Data: {}\r\n", session.password)));
        let reply = ask(&session, "SETUP streamid=mic RTSP/1.0\r\nCSeq: 5\r\n\r\n");
        assert!(reply.starts_with("RTSP/1.0 404"));
    }

    #[test]
    fn the_wishes_of_the_client_are_kept_within_limits() {
        let session = session();
        let announce = |body: &str| {
            let length = body.len();
            let text = format!("ANNOUNCE streamid=control/13/0 RTSP/1.0\r\nCSeq: 6\r\nContent-length: {length}\r\n\r\n{body}");
            ask(&session, &text)
        };
        let wishes = "v=0\r\na=x-nv-video[0].clientViewportWd:1280 \r\n\
                      a=x-nv-video[0].clientViewportHt:721 \r\na=x-nv-video[0].maxFPS:60 \r\n\
                      a=x-nv-video[0].packetSize:9000 \r\na=x-nv-aqos.packetDuration:5 \r\n\
                      a=x-ml-video.configuredBitrateKbps:20000 \r\n\
                      a=x-ss-general.encryptionEnabled:5 \r\n";
        assert!(announce(wishes).starts_with("RTSP/1.0 200"));
        let agreed = lock(&session.agreed).unwrap();
        let config = Config {
            width: 1280,
            height: 720,
            fps: 60,
            kilobits: 20_000,
            colors: Colors {
                hd: true,
                full: false,
            },
        };
        assert_eq!(agreed.config, config);
        assert_eq!((agreed.packet_size, agreed.encrypt_audio), (1392, true));

        let hevc = format!("{wishes}a=x-nv-vqos[0].bitStreamFormat:1\r\n");
        assert!(announce(&hevc).starts_with("RTSP/1.0 400"));
        assert!(announce("v=0\r\n").starts_with("RTSP/1.0 400"));
    }

    #[test]
    fn a_request_can_come_in_parts() {
        let text = b"ANNOUNCE x RTSP/1.0\r\nCSeq: 1\r\nContent-Length: 3\r\n\r\nabc";
        for end in 0..text.len() {
            assert!(Request::parse(&text[..end]).is_none());
        }
        assert_eq!(Request::parse(text).unwrap().body, "abc");
    }
}
