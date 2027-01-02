//! The web page of the client, and what it asks for:
//!
//! | Request | Answer |
//! |---|---|
//! | `GET /` and its files | The client |
//! | `GET /api/server` | `{"name", "id"}`, where the id stays the same, see [`crate::identity`] |
//! | `POST /api/pair` with `{"code"}` | `{"token"}`, or 403 |
//! | `GET /api/apps` | `{"apps": [{"id", "title", "cover", "group"}], "running": id or null, "playing": whether a client plays}` |
//! | `GET /api/cover/ID` | The picture of an app that has a `cover`, which changes with it |
//! | `POST /api/start` with `{"app"}` | Starts an app, or goes on with it if it runs |
//! | `GET /api/controls` | What to show on a touch screen, see [`crate::Controls`] |
//! | `GET /api/menu` | `{"choices": [...]}` of the app that runs, see [`crate::Choice`] |
//! | `POST /api/choose` with `{"id"}` | `{"text"}` for the player |
//! | `POST /api/quit` | Ends the app that runs |
//! | `/play`, `/sound` | A WebSocket each, see [`crate::session`] |
//!
//! All but the first three are for clients that come straight in, see [`crate::neighbor`], and
//! for those with a token as `Authorization: Bearer`. An error is text for the
//! player.

use crate::neighbor::is_neighbor;
use crate::{session, web_socket, Shared};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(10);
const LONGEST_HEAD: u64 = 16 * 1024;
const LONGEST_BODY: usize = 4096;

/// The client, which is part of the program
const FILES: [(&str, &str, &[u8]); 13] = [
    ("/", "text/html", include_bytes!("../web/index.html")),
    ("/app.css", "text/css", include_bytes!("../web/app.css")),
    ("/app.js", SCRIPT, include_bytes!("../web/app.js")),
    ("/controls.js", SCRIPT, include_bytes!("../web/controls.js")),
    ("/delivery.js", SCRIPT, include_bytes!("../web/delivery.js")),
    ("/finder.js", SCRIPT, include_bytes!("../web/finder.js")),
    ("/keyboard.js", SCRIPT, include_bytes!("../web/keyboard.js")),
    ("/library.js", SCRIPT, include_bytes!("../web/library.js")),
    ("/picture.js", SCRIPT, include_bytes!("../web/picture.js")),
    ("/pointer.js", SCRIPT, include_bytes!("../web/pointer.js")),
    ("/sound.js", SCRIPT, include_bytes!("../web/sound.js")),
    ("/touch.js", SCRIPT, include_bytes!("../web/touch.js")),
    ("/icon.png", "image/png", include_bytes!("../web/icon.png")),
];
const SCRIPT: &str = "text/javascript";

#[derive(Default)]
struct Request {
    method: String,
    path: String,
    host: String,
    origin: Option<String>,
    token: String,
    web_socket_key: Option<String>,
    body: Vec<u8>,
}

struct Answer {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

impl Answer {
    fn json(value: &serde_json::Value) -> Self {
        Self {
            status: "200 OK",
            kind: "application/json",
            body: value.to_string().into(),
        }
    }

    fn error(status: &'static str, text: impl Into<String>) -> Self {
        Self {
            status,
            kind: "text/plain",
            body: text.into().into(),
        }
    }
}

/// Answer the one request of a connection
pub fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let client = stream.peer_addr()?.ip();
    let Some(request) = read(&stream)? else {
        return write(&mut stream, &Answer::error("400 Bad Request", "No request"));
    };
    let comes_in = !shared.options.code
        && is_neighbor(
            client,
            &request.host,
            request.origin.as_deref(),
            shared.options.app.as_deref(),
        );
    if let Some(key) = &request.web_socket_key {
        let play = match &*request.path {
            "/play" => session::play,
            "/sound" => session::listen,
            _ => return write(&mut stream, &not_found()),
        };
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            web_socket::accept(key)
        )?;
        return play(&stream, client, comes_in, shared);
    }
    write(&mut stream, &answer(&request, client, comes_in, shared))
}

fn not_found() -> Answer {
    Answer::error("404 Not Found", "There is nothing here")
}

fn answer(request: &Request, client: IpAddr, comes_in: bool, shared: &Shared) -> Answer {
    let route = (&*request.method, &*request.path);
    if let ("GET", path) = route {
        if let Some(&(_, kind, data)) = FILES.iter().find(|(name, ..)| *name == path) {
            return Answer {
                status: "200 OK",
                kind,
                body: data.into(),
            };
        }
    }
    match route {
        // A page from somewhere else, such as the app of a TV, asks whether it may ask
        ("OPTIONS", _) => return Answer::error("204 No Content", ""),
        ("GET", "/api/server") => {
            let mut about = json!({ "name": shared.options.name });
            if let Some(id) = &shared.id {
                about["id"] = json!(id);
            }
            return Answer::json(&about);
        }
        ("POST", "/api/pair") => return pair(request, client, shared),
        _ => {}
    }
    if !comes_in && !shared.pairings.is_known(&request.token) {
        return Answer::error("401 Unauthorized", "The server does not know this client");
    }
    let host = &shared.host;
    match route {
        ("GET", "/api/apps") => {
            let playing = shared.session().is_some_and(|session| session.is_open());
            let apps = host.apps().into_iter();
            let apps: Vec<_> = apps
                .map(|app| {
                    let mut about = json!({ "id": app.id, "title": app.title });
                    if let Some(cover) = app.cover {
                        about["cover"] = cover.into();
                    }
                    if let Some(group) = app.group {
                        about["group"] = group.into();
                    }
                    about
                })
                .collect();
            Answer::json(&json!({ "apps": apps, "running": host.running(), "playing": playing }))
        }
        ("POST", "/api/start") => {
            #[derive(Deserialize)]
            struct Start {
                app: u32,
            }
            let Ok(Start { app }) = serde_json::from_slice(&request.body) else {
                return Answer::error("400 Bad Request", "Which app?");
            };
            if host.running() != Some(app) {
                shared.set_session(None);
                if let Err(error) = host.launch(app) {
                    return Answer::error("500 Internal Server Error", error);
                }
            }
            Answer::json(&json!({}))
        }
        ("GET", "/api/controls") => Answer::json(&json!(host.controls())),
        ("GET", path) if path.starts_with("/api/cover/") => {
            let app = path["/api/cover/".len()..].parse().ok();
            let body = app.and_then(|app| host.cover(app));
            match body.and_then(|body| Some((image_kind(&body)?, body))) {
                Some((kind, body)) => Answer {
                    status: "200 OK",
                    kind,
                    body,
                },
                None => not_found(),
            }
        }
        ("GET", "/api/menu") => Answer::json(&json!({ "choices": host.menu() })),
        ("POST", "/api/choose") => {
            #[derive(Deserialize)]
            struct Choose {
                id: String,
            }
            let Ok(Choose { id }) = serde_json::from_slice(&request.body) else {
                return Answer::error("400 Bad Request", "Which one?");
            };
            match host.choose(&id) {
                Ok(text) => Answer::json(&json!({ "text": text })),
                Err(error) => Answer::error("409 Conflict", error),
            }
        }
        ("POST", "/api/quit") => {
            shared.set_session(None);
            host.quit();
            Answer::json(&json!({}))
        }
        _ => not_found(),
    }
}

/// Nothing else is given out as a cover
fn image_kind(file: &[u8]) -> Option<&'static str> {
    match file {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

fn pair(request: &Request, client: IpAddr, shared: &Shared) -> Answer {
    #[derive(Deserialize)]
    struct Pair {
        code: String,
    }
    let Ok(Pair { code }) = serde_json::from_slice(&request.body) else {
        return Answer::error("400 Bad Request", "Which code?");
    };
    match shared.pairings.pair(code.trim()) {
        Ok(Some(token)) => {
            log::info!("A new client at {client}");
            Answer::json(&json!({ "token": token }))
        }
        Ok(None) => Answer::error("403 Forbidden", "That is not the code of the server"),
        Err(error) => {
            log::error!("The client was not saved: {error}");
            Answer::error("500 Internal Server Error", "The server could not save it")
        }
    }
}

/// `None` if it is no request
fn read(stream: &TcpStream) -> io::Result<Option<Request>> {
    let mut reader = BufReader::new(stream);
    let mut request = Request::default();
    let mut length = 0;
    let mut head = (&mut reader).take(LONGEST_HEAD);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    request.method = method.to_string();
    request.path = target.split('?').next().unwrap_or_default().to_string();
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Ok(None);
        };
        let value = value.trim();
        match &*name.to_ascii_lowercase() {
            "content-length" => length = value.parse().unwrap_or(usize::MAX),
            "sec-websocket-key" => request.web_socket_key = Some(value.to_string()),
            "host" => request.host = value.to_string(),
            "origin" => request.origin = Some(value.to_string()),
            "authorization" => {
                request.token = value.strip_prefix("Bearer ").unwrap_or_default().into();
            }
            _ => {}
        }
    }
    if length > LONGEST_BODY {
        return Ok(None);
    }
    request.body.resize(length, 0);
    reader.read_exact(&mut request.body)?;
    Ok(Some(request))
}

fn write(stream: &mut TcpStream, answer: &Answer) -> io::Result<()> {
    let Answer { status, kind, body } = answer;
    // Any page may ask, since it needs the token. The page must not be in a frame, where
    // another one could lead a player to click.
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-cache\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: frame-ancestors 'none'\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: Authorization, Content-Type\r\n\r\n",
        body.len()
    );
    stream.write_all(&[head.as_bytes(), body].concat())
}
