//! A client that comes in, plays and leaves, over a real network connection

use emu_stream::{App, Choice, Host, Input, Options, Rumble, Server, Stream};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

const SIZE: (usize, usize) = (64, 48);

/// Has two apps, of which the second does not start
struct Arcade {
    running: Mutex<Option<u32>>,
    streams: Sender<Stream>,
}

impl Host for Arcade {
    fn apps(&self) -> Vec<App> {
        let app = |id, title: &str| App {
            id,
            title: title.into(),
            cover: (id == 1).then(|| "7".into()),
            group: (id == 1).then(|| "Pinball".into()),
        };
        vec![app(1, "Good"), app(2, "Broken")]
    }

    fn cover(&self, app: u32) -> Option<Vec<u8>> {
        (app < 3).then(|| [&b"\x89PNG"[..], b"<html>"][app as usize - 1].to_vec())
    }

    fn running(&self) -> Option<u32> {
        *self.running.lock().unwrap()
    }

    fn launch(&self, app: u32) -> Result<(), String> {
        *self.running.lock().unwrap() = (app == 1).then_some(1);
        (app == 1).then_some(()).ok_or("It is broken".to_string())
    }

    fn connect(&self, stream: Stream) {
        self.streams.send(stream).unwrap();
    }

    fn menu(&self) -> Vec<Choice> {
        vec![Choice {
            id: "1".into(),
            title: "Jump".into(),
            note: String::new(),
            choices: Vec::new(),
        }]
    }

    fn choose(&self, id: &str) -> Result<String, String> {
        (id == "1").then(|| "Done".into()).ok_or("No".into())
    }

    fn quit(&self) {
        *self.running.lock().unwrap() = None;
    }
}

/// The status and the body
fn ask(server: SocketAddr, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(server).unwrap();
    let length = body.len();
    write!(
        stream,
        "{method} /api/{path} HTTP/1.1\r\nHost: x\r\nauthorization: Bearer {token}\r\n\
         Content-Length: {length}\r\n\r\n{body}"
    )
    .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_string())
}

/// A WebSocket that has said its token
struct Socket(TcpStream);

impl Socket {
    fn open(server: SocketAddr, path: &str, token: &str) -> Self {
        let mut stream = TcpStream::connect(server).unwrap();
        let wait = Some(Duration::from_secs(20));
        stream.set_read_timeout(wait).unwrap();
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nSec-WebSocket-Key: x\r\n\r\n"
        )
        .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        assert!(head.starts_with(b"HTTP/1.1 101"));
        let mut socket = Self(stream);
        socket.say(&format!(r#"{{"token":"{token}"}}"#));
        socket
    }

    /// At most 125 bytes, with a mask of zeros
    fn say(&mut self, text: &str) {
        let head = [0x81, 0x80 | text.len() as u8, 0, 0, 0, 0];
        self.0
            .write_all(&[&head, text.as_bytes()].concat())
            .unwrap();
    }

    /// `None` when it was closed
    fn hear(&mut self) -> Option<Vec<u8>> {
        let mut head = [0; 2];
        self.0.read_exact(&mut head).ok()?;
        let length = match head[1] {
            126 => {
                let mut length = [0; 2];
                self.0.read_exact(&mut length).ok()?;
                u16::from_be_bytes(length).into()
            }
            length => usize::from(length),
        };
        let mut data = vec![0; length];
        self.0.read_exact(&mut data).ok()?;
        Some(data)
    }

    fn hear_text(&mut self) -> String {
        String::from_utf8(self.hear().expect("The server closed it")).unwrap()
    }
}

#[test]
fn a_client_comes_plays_and_leaves() {
    let folder = tempfile::tempdir().unwrap();
    let (sender, streams) = channel();
    let arcade = Arcade {
        running: Mutex::default(),
        streams: sender,
    };
    let mut options = Options::new("Attic", folder.path(), 44_100);
    options.address = Ipv4Addr::LOCALHOST.into();
    options.port = 0;
    options.code = true;
    let server = Server::start(options, arcade).unwrap();
    let address = server.address();

    // Only the name and the id are for everyone
    let (status, about) = ask(address, "GET", "server", "", "");
    let about: serde_json::Value = serde_json::from_str(&about).unwrap();
    assert_eq!((status, &about["name"]), (200, &"Attic".into()));
    assert_eq!(about["id"].as_str().unwrap().len(), 32);
    assert_eq!(about.as_object().unwrap().len(), 2);
    assert_eq!(ask(address, "GET", "apps", "", "").0, 401);
    assert_eq!(ask(address, "POST", "start", "", r#"{"app":1}"#).0, 401);
    let mut stranger = Socket::open(address, "play", "");
    assert!(stranger.hear_text().contains("does not know"));
    assert_eq!(stranger.hear(), None);
    assert_eq!(ask(address, "POST", "pair", "", r#"{"code":"x"}"#).0, 403);
    let code = format!(r#"{{"code":"{}"}}"#, server.code());
    let (status, token) = ask(address, "POST", "pair", "", &code);
    assert_eq!(status, 200);
    let token: serde_json::Value = serde_json::from_str(&token).unwrap();
    let token = token["token"].as_str().unwrap();

    let (status, apps) = ask(address, "GET", "apps", token, "");
    assert!(status == 200 && apps.contains("Broken") && apps.contains(r#""running":null"#));
    assert!(apps.contains(r#"{"cover":"7","group":"Pinball","id":1,"title":"Good"}"#));
    // Only an image is given out, and only to those who may play
    assert!(ask(address, "GET", "cover/1", token, "").1.contains("PNG"));
    for (app, token) in [("1", ""), ("2", token), ("3", token), ("../1", token)] {
        let (status, _) = ask(address, "GET", &format!("cover/{app}"), token, "");
        assert_eq!(status, if token.is_empty() { 401 } else { 404 });
    }
    let broken = ask(address, "POST", "start", token, r#"{"app":2}"#);
    assert_eq!(broken, (500, "It is broken".into()));
    assert_eq!(ask(address, "POST", "start", token, r#"{"app":1}"#).0, 200);

    let wait = Duration::from_secs(20);
    let mut client = Socket::open(address, "play", token);
    let mut stream = streams.recv_timeout(wait).unwrap();
    assert!(stream.screen.is_ready());
    stream.screen.show(&[0x12_3456; SIZE.0 * SIZE.1], SIZE, 1.0);
    let picture = client.hear().unwrap();
    assert_eq!(picture[2..6], [64, 0, 48, 0]);
    let number = u32::from_le_bytes(picture[10..14].try_into().unwrap());
    client.say(&format!(r#"{{"shown":{number},"unpacked":2.5}}"#));
    client.say("{}");
    client.say(r#"{"problem":"It hurts"}"#);
    client.say(r#"{"kind":"key","code":65,"down":true}"#);
    let key = Input::Key {
        code: 65,
        down: true,
    };
    assert_eq!(stream.input.recv_timeout(wait), Ok(key));
    let strength = [1, 2];
    client.say(r#"{"kind":"aim","at":[0.5,0.25],"down":true}"#);
    let at = Some([0.5, 0.25]);
    let aim = Input::Aim { at, down: true };
    assert_eq!(stream.input.recv_timeout(wait), Ok(aim));
    client.say(r#"{"kind":"aim","at":null,"down":false}"#);
    let (at, down) = (None, false);
    let aim = Input::Aim { at, down };
    assert_eq!(stream.input.recv_timeout(wait), Ok(aim));
    stream.connection.rumble(Rumble { pad: 3, strength });
    let rumble = r#"{"fast":2,"kind":"rumble","pad":3,"slow":1}"#;
    assert_eq!(client.hear_text(), rumble);

    let mut listener = Socket::open(address, "sound", token);
    assert_eq!(listener.hear_text(), r#"{"rate":44100}"#);
    // It is ready a little later than it says
    let sound = std::thread::spawn(move || listener.hear());
    while !sound.is_finished() {
        stream.speaker.play(&[1, -1]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sound.join().unwrap(), Some(vec![1, 0, 255, 255]));

    let menu = r#"{"choices":[{"choices":[],"id":"1","note":"","title":"Jump"}]}"#;
    assert_eq!(ask(address, "GET", "menu", token, ""), (200, menu.into()));
    let done = ask(address, "POST", "choose", token, r#"{"id":"1"}"#);
    assert_eq!(done, (200, r#"{"text":"Done"}"#.into()));
    assert_eq!(
        ask(address, "POST", "choose", token, r#"{"id":"2"}"#).0,
        409
    );

    assert!(ask(address, "GET", "apps", token, "")
        .1
        .contains(r#""playing":true"#));
    // The same player comes from another device
    let mut other = Socket::open(address, "play", token);
    let next = streams.recv_timeout(wait).unwrap();
    assert!(!stream.connection.is_open() && next.connection.is_open());
    assert!(client.hear_text().contains("Another device"));
    assert_eq!(client.hear(), None);
    assert!(stream.input.recv_timeout(wait).is_err());

    let ends = std::thread::spawn(move || next.connection.end("Over"));
    assert_eq!(other.hear_text(), r#"{"kind":"end","reason":"Over"}"#);
    drop(other);
    ends.join().unwrap();
    assert_eq!(ask(address, "POST", "quit", token, "").0, 200);
    assert!(ask(address, "GET", "apps", token, "")
        .1
        .contains(r#""running":null"#));
}

#[test]
fn a_neighbor_needs_no_code() {
    let folder = tempfile::tempdir().unwrap();
    let (sender, streams) = channel();
    let arcade = Arcade {
        running: Mutex::default(),
        streams: sender,
    };
    let mut options = Options::new("Attic", folder.path(), 44_100);
    options.address = Ipv4Addr::LOCALHOST.into();
    options.port = 0;
    let server = Server::start(options, arcade).unwrap();
    let address = server.address();

    let start = r#"{"app":1}"#;
    assert_eq!(ask(address, "POST", "start", "", start).0, 200);
    Socket::open(address, "play", "");
    streams.recv_timeout(Duration::from_secs(20)).unwrap();

    // The app on a TV
    let path = "play HTTP/1.1\r\nOrigin: file://\r\nX:";
    let _tv = Socket::open(address, path, "");
    streams.recv_timeout(Duration::from_secs(20)).unwrap();

    // A page from somewhere else, in the same browser
    let path = "start HTTP/1.1\r\nOrigin: http://example.com\r\nX:";
    assert_eq!(ask(address, "POST", path, "", start).0, 401);
    let path = "play HTTP/1.1\r\nOrigin: http://example.com\r\nX:";
    assert!(Socket::open(address, path, "")
        .hear_text()
        .contains("does not know"));
    assert!(streams.recv_timeout(Duration::from_millis(100)).is_err());
}
