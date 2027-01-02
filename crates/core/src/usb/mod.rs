//! USB devices as a host controller sees them
//!
//! A controller, such as the [`uhci`], sends transactions to the [`UsbDevice`] behind
//! one of its ports. A device can answer "not yet" ([`Answer::Nak`]), and the controller
//! asks again later, so nothing here makes the machine wait.
//!
//! [`Peripheral`] is a device that is emulated. It has the pipe that every device is set
//! up through, and gives the rest to a [`Class`]: the [`mouse`], the [`keyboard`] and the
//! [`tablet`], which tells where the pointer is instead of how it moves, and the
//! [`cdrom`].
//!
//! References: Universal Serial Bus Specification, revision 1.1, chapters 8 and 9.

pub mod cdrom;
mod hid;
pub mod keyboard;
pub mod mouse;
pub mod tablet;
pub mod uhci;
pub mod xhci;

use serde::{Deserialize, Serialize};

/// What a device answers to a transaction
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It took the data, or here is the data that was asked for.
    Data(Vec<u8>),
    /// Not yet: ask again.
    Nak,
    /// It cannot do that, or the endpoint is halted.
    Stall,
}

/// A device on the bus
pub trait UsbDevice: Send {
    /// 1.5 Mbit/s instead of 12
    fn is_low_speed(&self) -> bool;

    /// The bus has been reset: the device has address 0 and no configuration.
    fn reset(&mut self);

    /// The address that it answers to now
    fn address(&self) -> u8;

    /// The eight bytes that start a control transfer. A device always takes them.
    fn setup(&mut self, endpoint: u8, request: [u8; 8]);

    /// The host asks for data. Returns the answer and which of the two kinds of data
    /// packet it is (DATA1 if true).
    fn input(&mut self, endpoint: u8, length: usize) -> (Answer, bool);

    /// The host has got the data of the last [`input`](Self::input).
    fn input_done(&mut self, endpoint: u8);

    /// The host sends data, in the packet of the given kind. A device takes one of the
    /// wrong kind too, but does not use it: it has it already.
    fn output(&mut self, endpoint: u8, data: &[u8], is_data1: bool) -> Answer;
}

/// Where a control transfer is
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Control {
    #[default]
    Idle,
    /// The host reads what is left of this. An empty packet ends it if the data is
    /// shorter than what was asked for and fills the last packet.
    Reading { data: Vec<u8>, sent: usize },
    /// The host has sent a request, maybe with data, and asks if it is done.
    Confirming,
    /// The request is not one that the device knows.
    Refused,
}

/// A request of the host on the control pipe
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub kind: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl From<[u8; 8]> for Request {
    fn from(bytes: [u8; 8]) -> Self {
        let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        Self {
            kind: bytes[0],
            request: bytes[1],
            value: word(2),
            index: word(4),
            length: word(6),
        }
    }
}

/// What a kind of device is and does
pub trait Class: Send {
    const LOW_SPEED: bool;
    /// The device descriptor. Its byte 7 is the size of the packets on the control pipe.
    fn device(&self) -> [u8; 18];
    /// The configuration descriptor with all that belongs to it. There is one only.
    fn configuration(&self) -> Vec<u8>;
    /// The texts that the descriptors refer to, from number 1, in English
    fn texts(&self) -> &[&str];
    /// The bus has been reset, or the host has chosen the configuration.
    fn reset(&mut self);
    /// Data for a request that is not one of those that all devices have. `None` if
    /// the device does not know it. Empty for a request without data.
    fn request(&mut self, request: Request) -> Option<Vec<u8>>;
    /// Data that the host sends with a request that [`request`](Self::request) took.
    /// A packet can come twice, if the host did not hear that it was received.
    fn received(&mut self, _data: &[u8]) {}
    /// Data for the host at endpoint 1, `None` if there is nothing new. It fits in one
    /// packet.
    fn interrupt(&mut self) -> Option<Vec<u8>>;
    /// Whether there is an endpoint 2 for data from the host
    const HAS_OUTPUT: bool = false;
    /// A packet from the host at endpoint 2
    fn output(&mut self, _data: &[u8]) {}
}

/// An emulated device with a control pipe, an endpoint for data to the host, and maybe one
/// for data from it
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Peripheral<T> {
    pub class: T,
    address: u8,
    /// It counts once the host knows that the request has been carried out.
    next_address: Option<u8>,
    configured: bool,
    control: Control,
    /// The kind of the next packet from the control pipe and from endpoint 1
    control_data1: bool,
    data1: bool,
    halted: bool,
    /// Sent but maybe not received
    pending: Option<Vec<u8>>,
    /// The kind of the next packet to endpoint 2
    #[serde(default)]
    output_data1: bool,
}

mod kind {
    pub const DEVICE_IN: u8 = 0x80;
    pub const INTERFACE_IN: u8 = 0x81;
    pub const ENDPOINT_IN: u8 = 0x82;
    pub const DEVICE: u8 = 0x00;
    pub const INTERFACE: u8 = 0x01;
    pub const ENDPOINT: u8 = 0x02;
}

const GET_STATUS: u8 = 0;
const CLEAR_FEATURE: u8 = 1;
const SET_FEATURE: u8 = 3;
const SET_ADDRESS: u8 = 5;
const GET_DESCRIPTOR: u8 = 6;
const GET_CONFIGURATION: u8 = 8;
const SET_CONFIGURATION: u8 = 9;
const GET_INTERFACE: u8 = 10;
const SET_INTERFACE: u8 = 11;

const ENDPOINT_HALT: u16 = 0;

/// The endpoint for data to the host, as requests name it
const DATA_ENDPOINT: u16 = 0x81;
/// The one for data from the host. It never stops, as nothing sets that.
const OUTPUT_ENDPOINT: u16 = 0x02;

impl<T: Class> Peripheral<T> {
    pub fn new(class: T) -> Self
    where
        T: Default,
    {
        Self {
            class,
            ..Self::default()
        }
    }

    fn text(&self, number: u8) -> Option<Vec<u8>> {
        // Number 0 is the list of languages: English (United States).
        let units: Vec<u16> = match number.checked_sub(1) {
            None => vec![0x0409],
            Some(index) => self
                .class
                .texts()
                .get(index as usize)?
                .encode_utf16()
                .collect(),
        };
        let bytes = units.iter().flat_map(|unit| unit.to_le_bytes());
        let mut text = vec![units.len() as u8 * 2 + 2, 3];
        text.extend(bytes);
        Some(text)
    }

    fn restart_data(&mut self) {
        self.data1 = false;
        self.halted = false;
        self.pending = None;
    }

    fn answer(&mut self, request: Request) -> Option<Vec<u8>> {
        let Request { value, index, .. } = request;
        let number = value as u8;
        Some(match (request.kind, request.request) {
            // Powered by the bus
            (kind::DEVICE_IN, GET_STATUS) => vec![0, 0],
            (kind::INTERFACE_IN, GET_STATUS) if self.configured => vec![0, 0],
            (kind::ENDPOINT_IN, GET_STATUS) => match index {
                0 | 0x80 => vec![0, 0],
                DATA_ENDPOINT if self.configured => vec![self.halted as u8, 0],
                OUTPUT_ENDPOINT if self.configured && T::HAS_OUTPUT => vec![0, 0],
                _ => return None,
            },
            (kind::DEVICE_IN, GET_DESCRIPTOR) => match value >> 8 {
                1 => self.class.device().to_vec(),
                2 if number == 0 => self.class.configuration(),
                3 => self.text(number)?,
                _ => return None,
            },
            (kind::DEVICE_IN, GET_CONFIGURATION) => vec![self.configured as u8],
            (kind::INTERFACE_IN, GET_INTERFACE) if self.configured && index == 0 => vec![0],
            (kind::DEVICE, SET_ADDRESS) if value < 128 => {
                self.next_address = Some(number);
                vec![]
            }
            (kind::DEVICE, SET_CONFIGURATION) if number < 2 => {
                self.configured = number == 1;
                self.restart_data();
                self.output_data1 = false;
                self.class.reset();
                vec![]
            }
            (kind::INTERFACE, SET_INTERFACE) if self.configured && (value, index) == (0, 0) => {
                self.restart_data();
                self.output_data1 = false;
                vec![]
            }
            (kind::ENDPOINT, CLEAR_FEATURE)
                if (value, index) == (ENDPOINT_HALT, OUTPUT_ENDPOINT)
                    && T::HAS_OUTPUT
                    && self.configured =>
            {
                self.output_data1 = false;
                vec![]
            }
            (kind::ENDPOINT, SET_FEATURE | CLEAR_FEATURE)
                if (value, index) == (ENDPOINT_HALT, DATA_ENDPOINT) && self.configured =>
            {
                // Also the kind of the packets starts again.
                self.restart_data();
                self.halted = request.request == SET_FEATURE;
                vec![]
            }
            _ => return self.class.request(request),
        })
    }

    fn control_input(&mut self, length: usize) -> Answer {
        match &mut self.control {
            Control::Reading { data, sent } => {
                let end = data.len().min(*sent + length);
                Answer::Data(data.get(*sent..end).unwrap_or_default().to_vec())
            }
            Control::Confirming => Answer::Data(vec![]),
            Control::Refused => Answer::Stall,
            Control::Idle => Answer::Nak,
        }
    }
}

impl<T: Class> UsbDevice for Peripheral<T> {
    fn is_low_speed(&self) -> bool {
        T::LOW_SPEED
    }

    fn reset(&mut self) {
        self.address = 0;
        self.next_address = None;
        self.configured = false;
        self.control = Control::Idle;
        self.restart_data();
        self.output_data1 = false;
        self.class.reset();
    }

    fn address(&self) -> u8 {
        self.address
    }

    fn setup(&mut self, endpoint: u8, bytes: [u8; 8]) {
        if endpoint != 0 {
            return;
        }
        let request = Request::from(bytes);
        self.next_address = None;
        // What follows starts with DATA1.
        self.control_data1 = true;
        self.control = match self.answer(request) {
            None => Control::Refused,
            Some(mut data) if request.kind & 0x80 != 0 => {
                data.truncate(request.length as usize);
                Control::Reading { data, sent: 0 }
            }
            Some(_) => Control::Confirming,
        };
    }

    fn input(&mut self, endpoint: u8, length: usize) -> (Answer, bool) {
        match endpoint {
            0 => {
                let size = self.class.device()[7] as usize;
                (self.control_input(length.min(size)), self.control_data1)
            }
            1 if self.halted => (Answer::Stall, self.data1),
            1 if self.configured => {
                if self.pending.is_none() {
                    self.pending = self.class.interrupt();
                }
                let answer = self.pending.clone().map_or(Answer::Nak, Answer::Data);
                (answer, self.data1)
            }
            _ => (Answer::Stall, false),
        }
    }

    fn input_done(&mut self, endpoint: u8) {
        if endpoint != 0 {
            self.pending = None;
            self.data1 = !self.data1;
            return;
        }
        self.control_data1 = !self.control_data1;
        match &mut self.control {
            Control::Reading { data, sent } => {
                let size = self.class.device()[7] as usize;
                *sent = data.len().min(*sent + size);
            }
            Control::Confirming => {
                self.control = Control::Idle;
                if let Some(address) = self.next_address.take() {
                    self.address = address;
                    self.configured = false;
                }
            }
            _ => {}
        }
    }

    fn output(&mut self, endpoint: u8, data: &[u8], is_data1: bool) -> Answer {
        if endpoint == 2 && T::HAS_OUTPUT && self.configured {
            if is_data1 == self.output_data1 {
                self.output_data1 = !is_data1;
                self.class.output(data);
            }
            return Answer::Data(vec![]);
        }
        match (&self.control, endpoint) {
            // An empty packet of the host ends a transfer to it.
            (Control::Reading { .. }, 0) => {
                self.control = Control::Idle;
                Answer::Data(vec![])
            }
            // Data for a request. Only the class has requests with data.
            (Control::Confirming, 0) if !data.is_empty() => {
                self.class.received(data);
                Answer::Data(vec![])
            }
            (Control::Idle, 0) => Answer::Data(vec![]),
            _ => Answer::Stall,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Read or write through the control pipe, as a host does.
    pub fn control(device: &mut dyn UsbDevice, request: [u8; 8]) -> Option<Vec<u8>> {
        device.setup(0, request);
        let mut data = Vec::new();
        let mut data1 = true;
        if request[0] & 0x80 == 0 {
            let (answer, kind) = device.input(0, 8);
            device.input_done(0);
            return (answer == Answer::Data(vec![]))
                .then(|| assert!(kind))
                .map(|()| data);
        }
        let length = u16::from_le_bytes([request[6], request[7]]) as usize;
        while data.len() < length {
            let (answer, kind) = device.input(0, 8);
            let Answer::Data(part) = answer else {
                return None;
            };
            assert_eq!(kind, data1);
            data1 = !data1;
            device.input_done(0);
            data.extend(&part);
            if part.len() < 8 {
                break;
            }
        }
        assert_eq!(device.output(0, &[], true), Answer::Data(vec![]));
        Some(data)
    }

    /// What endpoint 1 has for the host, which gets it
    pub fn next(device: &mut dyn UsbDevice) -> Option<Vec<u8>> {
        match device.input(1, 8).0 {
            Answer::Data(data) => {
                device.input_done(1);
                Some(data)
            }
            Answer::Nak => None,
            Answer::Stall => panic!(),
        }
    }

    #[test]
    fn a_device_is_set_up_through_its_control_pipe() {
        let mut device = Peripheral::new(mouse::Mouse::default());
        device.reset();
        let get = |kind, number| [0x80, 6, number, kind, 0, 0, 0xFF, 0];
        // Only the first eight bytes at first: the size of the packets is in them.
        let short = control(&mut device, [0x80, 6, 0, 1, 0, 0, 8, 0]).unwrap();
        assert_eq!(short, device.class.device()[..8]);
        assert_eq!(control(&mut device, [0, 5, 9, 0, 0, 0, 0, 0]), Some(vec![]));
        assert_eq!(device.address(), 9);

        let whole = control(&mut device, get(1, 0)).unwrap();
        assert_eq!(whole, device.class.device());
        let configuration = control(&mut device, get(2, 0)).unwrap();
        assert_eq!(configuration, device.class.configuration());
        let size = u16::from_le_bytes([configuration[2], configuration[3]]);
        assert_eq!(size as usize, configuration.len());
        assert_eq!(control(&mut device, get(3, 0)), Some(vec![4, 3, 9, 4]));
        let name = control(&mut device, get(3, whole[15])).unwrap();
        assert_eq!(name[0] as usize, name.len());
        assert_eq!(control(&mut device, get(3, 99)), None);
        assert_eq!(control(&mut device, get(6, 0)), None);
        // It goes on after a request that it refuses.
        assert_eq!(
            control(&mut device, [0x80, 8, 0, 0, 0, 0, 1, 0]),
            Some(vec![0])
        );
        assert_eq!(device.input(1, 8).0, Answer::Stall);
        assert_eq!(control(&mut device, [0, 9, 1, 0, 0, 0, 0, 0]), Some(vec![]));
        assert_eq!(
            control(&mut device, [0x80, 8, 0, 0, 0, 0, 1, 0]),
            Some(vec![1])
        );
        assert_eq!(device.input(1, 8).0, Answer::Nak);

        // A halted endpoint
        let halt = |request| [2, request, 0, 0, 0x81, 0, 0, 0];
        assert_eq!(control(&mut device, halt(3)), Some(vec![]));
        assert_eq!(device.input(1, 8).0, Answer::Stall);
        assert_eq!(
            control(&mut device, [0x82, 0, 0, 0, 0x81, 0, 2, 0]),
            Some(vec![1, 0])
        );
        assert_eq!(control(&mut device, halt(1)), Some(vec![]));
        assert_eq!(device.input(1, 8), (Answer::Nak, false));

        device.reset();
        assert_eq!((device.address(), device.input(1, 8).0), (0, Answer::Stall));
    }
}
