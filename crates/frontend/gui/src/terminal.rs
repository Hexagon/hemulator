//! Text in the terminal on Windows. The program has no console of its own there, so that
//! no second window opens. Started from a terminal, it writes to that one.

type Handle = isize;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(process: u32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn SetStdHandle(which: u32, handle: Handle) -> i32;
    fn GetFileType(handle: Handle) -> u32;
}

const PARENT: u32 = u32::MAX;
const INVALID: Handle = -1;
const UNKNOWN_TYPE: u32 = 0;
/// Input, output and errors: -10, -11 and -12
const STREAMS: [u32; 3] = [-10_i32 as u32, -11_i32 as u32, -12_i32 as u32];

/// Use the terminal that the program was started from, if there is one. Files and pipes
/// that the output goes to stay as they are.
pub fn attach() {
    // SAFETY: these functions take only numbers. Nothing else runs yet that could use or
    // close the handles.
    unsafe {
        let before = STREAMS.map(|stream| GetStdHandle(stream));
        if AttachConsole(PARENT) == 0 {
            return;
        }
        // It connects all three with the terminal, also those that went to a file.
        for (stream, handle) in STREAMS.into_iter().zip(before) {
            let is_open = handle != 0 && handle != INVALID;
            if is_open && GetFileType(handle) != UNKNOWN_TYPE {
                SetStdHandle(stream, handle);
            }
        }
    }
}
