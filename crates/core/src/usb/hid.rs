//! What the devices of the human interface class (HID) have in common: low speed, one
//! interface with one endpoint for reports to the host, and the requests of the class
//!
//! References: Device Class Definition for Human Interface Devices, version 1.11,
//! chapters 4 to 7 and appendix B.

use super::Request;

const PACKET: u8 = 8;
/// Time between two questions of the host, in milliseconds
const INTERVAL: u8 = 10;
/// Where the HID descriptor is in the configuration, after those of the configuration
/// and the interface, and its size
const HID_AT: usize = 9 + 9;
const HID_SIZE: u8 = 9;

const GET_REPORT: u8 = 1;
const GET_IDLE: u8 = 2;
const GET_PROTOCOL: u8 = 3;
const SET_REPORT: u8 = 9;
const SET_IDLE: u8 = 10;
const SET_PROTOCOL: u8 = 11;

/// A device that also works with a simple protocol for a BIOS
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    Keyboard = 1,
    Mouse = 2,
}

/// The device descriptor. The vendor is one that the USB-IF has set aside for
/// prototypes, so no driver takes the device for a real product.
pub fn device(product: u8) -> [u8; 18] {
    [
        18, 1, 0x10, 0x01, 0, 0, 0, PACKET, 0xFF, 0xFF, product, 0, 0, 1, 1, 2, 0, 1,
    ]
}

/// The configuration descriptor with all that belongs to it
pub fn configuration(boot: Option<Boot>, report: &[u8]) -> Vec<u8> {
    let size = HID_AT as u8 + HID_SIZE + 7;
    let [low, high] = (report.len() as u16).to_le_bytes();
    let (has_boot, protocol) = (boot.is_some() as u8, boot.map_or(0, |boot| boot as u8));
    vec![
        // One interface, powered by the bus, 100 mA
        9, 2, size, 0, 1, 1, 0, 0x80, 50, //
        // One endpoint, HID
        9, 4, 0, 0, 1, 3, has_boot, protocol, 0, //
        // HID 1.10 with one report descriptor
        HID_SIZE, 0x21, 0x10, 0x01, 0, 1, 0x22, low, high, //
        // Endpoint 1 to the host, interrupt
        7, 5, 0x81, 3, PACKET, 0, INTERVAL,
    ]
}

/// Whether the host asks for the report to it, which only the device itself can answer
pub fn asks_for_report(request: Request) -> bool {
    (request.kind, request.request) == (0xA1, GET_REPORT)
        && (request.value, request.index) == (0x100, 0)
}

/// Whether the host sends a report with the request
pub fn sends_report(request: Request) -> bool {
    (request.kind, request.request) == (0x21, SET_REPORT)
        && (request.value, request.index) == (0x200, 0)
}

/// The answer to the other requests of the class. `idle` is how often the host wants to
/// hear that nothing has changed: it is kept, but reports only come with changes.
/// `is_boot` is there if the device has the simple protocol.
pub fn request(
    request: Request,
    configuration: &[u8],
    report: &[u8],
    idle: &mut u8,
    is_boot: Option<&mut bool>,
) -> Option<Vec<u8>> {
    if request.index != 0 {
        return None;
    }
    Some(match (request.kind, request.request) {
        // Get descriptor of the interface
        (0x81, 6) => match request.value >> 8 {
            0x21 => configuration[HID_AT..HID_AT + HID_SIZE as usize].to_vec(),
            0x22 => report.to_vec(),
            _ => return None,
        },
        (0xA1, GET_IDLE) => vec![*idle],
        (0xA1, GET_PROTOCOL) => vec![(!*is_boot?) as u8],
        (0x21, SET_IDLE) => {
            *idle = (request.value >> 8) as u8;
            vec![]
        }
        (0x21, SET_PROTOCOL) => {
            *is_boot? = request.value == 0;
            vec![]
        }
        _ => return None,
    })
}
