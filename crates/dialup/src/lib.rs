//! An internet provider for the modem of an emulated computer
//!
//! [`Provider`] is what answers the telephone at the other end of the line
//! (`emu_core::modem`). It asks for a name and a password, either in a text
//! dialog or with PPP, gives the caller an address, and passes its traffic on to
//! the internet of this computer. No driver, special right or other program is
//! needed for that.
//!
//! # Security
//! Nothing can connect to the caller, and the caller reaches the public internet
//! only, unless [`Settings::local_network`] is on. In [`Settings::safe_mode`],
//! which is on from the start, it reaches nothing but the web proxy, which lets
//! pages without active content and pictures through.
//!
//! # Not implemented
//! - SLIP, compressed headers (Van Jacobson) and compressed data (CCP)
//! - Ping of other computers than the provider
//! - IP fragments from the caller, and connections to the caller, such as those
//!   of active FTP

mod access;
mod gateway;
mod names;
mod page;
mod picture;
mod ppp;
mod settings;
mod web;

pub use settings::{Settings, SharedSettings};

use emu_core::modem::{Answer, PhoneLine};
use gateway::Gateway;
use ppp::{Account, Ppp};
use std::collections::VecDeque;
use std::net::Ipv4Addr;

/// Name and password that the provider asks for
pub const USER: &str = "hemulator";
pub const PASSWORD: &str = "hemulator";
/// The number in the documentation. Any other one reaches the provider too.
pub const NUMBER: &str = "555-0156";

const ACCOUNT: Account = Account {
    user: USER,
    password: PASSWORD,
    provider: Ipv4Addr::new(10, 56, 0, 1),
    caller: Ipv4Addr::new(10, 56, 0, 2),
};

const SECOND: u64 = 1_000_000_000;
/// The first byte of a PPP frame
const PPP_FLAG: u8 = 0x7E;

/// What the provider talks with the caller
enum Session {
    /// Nobody is calling
    Idle,
    /// The text dialog
    Login(Login),
    Ppp(Box<Connection>),
}

struct Connection {
    ppp: Ppp,
    gateway: Gateway,
}

/// The text dialog, for programs that log in with a script
#[derive(Default)]
struct Login {
    out: VecDeque<u8>,
    /// Time since the call began
    time_ns: u64,
    greeted: bool,
    user: Option<Vec<u8>>,
    line: Vec<u8>,
    tries: u32,
    /// Name and password were right: commands come next
    logged_in: bool,
    /// Hang up when everything is sent
    ending: bool,
}

impl Login {
    fn say(&mut self, text: &str) {
        self.out.extend(text.bytes());
    }

    fn advance(&mut self, ns: u64) {
        self.time_ns += ns;
        if !self.greeted && self.time_ns > SECOND {
            self.greeted = true;
            self.say("\r\n\r\nWelcome to Hemulator Internet\r\n\r\nUsername: ");
        }
        if self.time_ns > 300 * SECOND {
            self.ending = true;
        }
    }

    /// Take a character. True when the caller has logged in and asks for PPP.
    fn receive(&mut self, byte: u8) -> bool {
        match byte {
            b'\r' if self.greeted => {
                let line = std::mem::take(&mut self.line);
                self.say("\r\n");
                if self.logged_in {
                    return self.command(&line);
                }
                let Some(user) = self.user.take() else {
                    if line.is_empty() {
                        self.say("Username: ");
                    } else {
                        self.user = Some(line);
                        self.say("Password: ");
                    }
                    return false;
                };
                if ACCOUNT.is_right(&user, &line) {
                    self.logged_in = true;
                    self.say(PROMPT);
                    return false;
                }
                self.tries += 1;
                if self.tries == 3 {
                    self.say("Goodbye\r\n");
                    self.ending = true;
                } else {
                    self.say("Login incorrect\r\n\r\nUsername: ");
                }
            }
            8 | 127 => {
                if self.line.pop().is_some() && self.user.is_none() {
                    self.say("\x08 \x08");
                }
            }
            b' '..=b'~' if self.line.len() < 64 => {
                self.line.push(byte);
                if self.user.is_none() {
                    self.out.push_back(byte);
                }
            }
            _ => {}
        }
        false
    }

    /// Execute a command. True when it was `ppp`.
    fn command(&mut self, line: &[u8]) -> bool {
        match line.to_ascii_lowercase().trim_ascii() {
            b"ppp" => {
                self.say("Your address is ");
                self.say(&ACCOUNT.caller.to_string());
                self.say("\r\nStarting PPP\r\n");
                return true;
            }
            b"exit" | b"logout" | b"quit" => {
                self.say("Goodbye\r\n");
                self.ending = true;
            }
            b"" => self.say(PROMPT),
            _ => {
                self.say("Commands: ppp, exit\r\n");
                self.say(PROMPT);
            }
        }
        false
    }
}

/// What the text dialog says when it waits for a command
const PROMPT: &str = "hemulator> ";

/// The internet provider
pub struct Provider {
    settings: SharedSettings,
    session: Session,
    /// Different for each call
    calls: u64,
}

impl Provider {
    pub fn new(settings: SharedSettings) -> Self {
        Self {
            settings,
            session: Session::Idle,
            calls: 0,
        }
    }

    /// Whether a caller has logged in and has an address
    pub fn is_online(&self) -> bool {
        matches!(&self.session, Session::Ppp(connection) if connection.ppp.is_open())
    }

    fn start_ppp(&mut self, logged_in: bool, out: VecDeque<u8>) {
        use std::hash::{BuildHasher, RandomState};
        let seed = RandomState::new().hash_one(self.calls);
        let mut ppp = Ppp::new(ACCOUNT, logged_in, seed);
        // What was still to be said
        ppp.out = out;
        let gateway = Gateway::new(self.settings.clone(), ACCOUNT.provider, ACCOUNT.caller);
        self.session = Session::Ppp(Box::new(Connection { ppp, gateway }));
    }
}

impl PhoneLine for Provider {
    fn dial(&mut self, _number: &str) -> Answer {
        Answer::Modem
    }

    fn connect(&mut self) {
        self.calls += 1;
        self.session = Session::Login(Login::default());
    }

    fn advance(&mut self, ns: u64) {
        match &mut self.session {
            Session::Idle => {}
            Session::Login(login) => login.advance(ns),
            Session::Ppp(connection) => {
                connection.ppp.advance(ns);
                connection.gateway.advance(ns);
            }
        }
    }

    fn receive(&mut self, byte: u8) {
        match &mut self.session {
            Session::Idle => {}
            Session::Login(login) => {
                let asked = login.receive(byte);
                // Windows does not wait for the dialog
                if asked || byte == PPP_FLAG {
                    let out = std::mem::take(&mut login.out);
                    let logged_in = login.logged_in;
                    self.start_ppp(logged_in, out);
                    if !asked {
                        self.receive(byte);
                    }
                }
            }
            Session::Ppp(connection) => {
                if let Some(packet) = connection.ppp.receive(byte) {
                    connection.gateway.receive(&packet);
                }
            }
        }
    }

    fn poll(&mut self) -> Option<u8> {
        match &mut self.session {
            Session::Idle => None,
            Session::Login(login) => login.out.pop_front(),
            Session::Ppp(connection) => {
                if connection.ppp.out.is_empty() && connection.ppp.is_open() {
                    if let Some(packet) = connection.gateway.poll() {
                        connection.ppp.send_ip(&packet);
                    }
                }
                connection.ppp.out.pop_front()
            }
        }
    }

    fn connected(&self) -> bool {
        match &self.session {
            Session::Idle => false,
            Session::Login(login) => !login.ending || !login.out.is_empty(),
            Session::Ppp(connection) => !connection.ppp.is_closed(),
        }
    }

    fn hang_up(&mut self) {
        self.session = Session::Idle;
    }
}

#[cfg(test)]
mod tests;
