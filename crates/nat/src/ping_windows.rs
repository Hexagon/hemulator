//! Ping of other computers, through the function of Windows that needs no
//! special rights
//!
//! It waits for the answer, so each ping has a thread of its own.
//!
//! # References
//! - <https://learn.microsoft.com/windows/win32/api/icmpapi/nf-icmpapi-icmpsendecho>

use std::net::Ipv4Addr;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY, IP_SUCCESS,
};

/// Pings on their way at once
const LIMIT: usize = 16;
/// How long an answer is waited for
const TIMEOUT_MS: u32 = 10_000;

struct Ping {
    to: Ipv4Addr,
    number: u64,
    closed: bool,
}

pub struct Pings {
    pings: Vec<Ping>,
    last_number: u64,
    sender: Sender<(u64, Option<Vec<u8>>)>,
    receiver: Receiver<(u64, Option<Vec<u8>>)>,
}

impl Default for Pings {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            pings: Vec::new(),
            last_number: 0,
            sender,
            receiver,
        }
    }
}

/// Send `data` and wait until it is back. Returns what the other computer sent.
fn echo(to: Ipv4Addr, data: &[u8]) -> Option<Vec<u8>> {
    let length = u16::try_from(data.len()).ok()?;
    // Room for the data and an ICMP error, in units that are aligned for the
    // structure at the start
    let size = size_of::<ICMP_ECHO_REPLY>() + data.len() + 64;
    let mut buffer = vec![0u64; size.div_ceil(8)];
    // SAFETY: the pointers are to memory of the given lengths, which Windows only
    // uses until the call returns. The handle is closed once
    let replies = unsafe {
        let handle = IcmpCreateFile();
        if handle.is_null() || handle as isize == -1 {
            return None;
        }
        let replies = IcmpSendEcho(
            handle,
            u32::from_ne_bytes(to.octets()),
            data.as_ptr().cast(),
            length,
            std::ptr::null(),
            buffer.as_mut_ptr().cast(),
            size as u32,
            TIMEOUT_MS,
        );
        IcmpCloseHandle(handle);
        replies
    };
    if replies == 0 {
        return None;
    }
    // SAFETY: there is a reply, and the buffer is large enough and aligned
    let reply = unsafe { buffer.as_ptr().cast::<ICMP_ECHO_REPLY>().read() };
    if reply.Status != IP_SUCCESS {
        return None;
    }
    // The data is in the buffer too
    let start = (reply.Data as usize).checked_sub(buffer.as_ptr() as usize)?;
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let data = bytes.get(start..start + usize::from(reply.DataSize))?;
    Some(data.to_vec())
}

impl Pings {
    /// Pass on an echo request of the guest
    pub fn send(&mut self, to: Ipv4Addr, request: &[u8]) {
        // A ping may get lost
        if self.pings.len() >= LIMIT {
            return;
        }
        self.last_number += 1;
        let number = self.last_number;
        let sender = self.sender.clone();
        let request = request.to_vec();
        let thread = std::thread::Builder::new().name("ping".to_string());
        let started = thread.spawn(move || {
            let reply = echo(to, &request[8..]).map(|data| {
                // The identifier and number of the guest, which Windows replaces
                let mut reply = [&[0; 4], &request[4..8], &data[..]].concat();
                let sum = crate::checksum(&[&reply]);
                reply[2..4].copy_from_slice(&sum.to_be_bytes());
                reply
            });
            // The network may be gone by now
            let _ = sender.send((number, reply));
        });
        if started.is_ok() {
            self.pings.push(Ping {
                to,
                number,
                closed: false,
            });
        }
    }

    /// The echo replies that have come, and who sent them
    pub fn poll(&mut self, _ns: u64) -> Vec<(Ipv4Addr, Vec<u8>)> {
        let mut replies = Vec::new();
        while let Ok((number, reply)) = self.receiver.try_recv() {
            let Some(index) = self.pings.iter().position(|ping| ping.number == number) else {
                continue;
            };
            let ping = self.pings.swap_remove(index);
            if let Some(reply) = reply.filter(|_| !ping.closed) {
                replies.push((ping.to, reply));
            }
        }
        replies
    }

    /// Forget the pings to these computers. Their threads still count until they
    /// end.
    pub fn close(&mut self, closed: impl Fn(Ipv4Addr) -> bool) {
        for ping in &mut self.pings {
            ping.closed |= closed(ping.to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// This computer answers itself also without a network
    #[test]
    fn a_ping_comes_back_with_the_numbers_of_the_guest() {
        let mut pings = Pings::default();
        let request = [8, 0, 0, 0, 0x12, 0x34, 0, 7, b'h', b'e', b'm', b'u', b'!'];
        pings.send(Ipv4Addr::LOCALHOST, &request);
        let start = Instant::now();
        let replies = loop {
            let replies = pings.poll(0);
            if !replies.is_empty() || start.elapsed() > Duration::from_secs(20) {
                break replies;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let [(from, reply)] = &replies[..] else {
            panic!("no answer");
        };
        assert_eq!(*from, Ipv4Addr::LOCALHOST);
        assert_eq!(reply[..2], [0, 0]);
        assert_eq!(reply[4..], request[4..]);
        assert_eq!(crate::checksum(&[reply]), 0);
        assert!(pings.pings.is_empty());
    }

    #[test]
    fn a_closed_ping_gets_no_answer() {
        let mut pings = Pings::default();
        pings.send(Ipv4Addr::LOCALHOST, &[8, 0, 0, 0, 0, 1, 0, 1]);
        pings.close(|to| to == Ipv4Addr::LOCALHOST);
        let start = Instant::now();
        while !pings.pings.is_empty() && start.elapsed() < Duration::from_secs(20) {
            assert!(pings.poll(0).is_empty());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(pings.pings.is_empty());
    }
}
