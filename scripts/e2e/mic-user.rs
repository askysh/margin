//! A stand-in for a call program, for the Windows pass and for hand tests of the call
//! suggestion. It records from the default microphone into a few small buffers and reuses
//! them at once, so the sound is thrown away. It writes nothing. It stops with an error when
//! the microphone goes away.
//!
//!   rustc -o margin-e2e-call.exe scripts/e2e/mic-user.rs
//!   margin-e2e-call.exe [seconds]

use std::time::{Duration, Instant};

/// `WAVEFORMATEX`: 16 kHz, one channel, 16 bits.
#[repr(C, packed)]
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes_per_sec: u32,
    block: u16,
    bits: u16,
    extra: u16,
}

/// `WAVEHDR`: one buffer that Windows fills.
#[repr(C)]
struct Buffer {
    data: *mut u8,
    len: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: usize,
    reserved: usize,
}

/// `WAVE_MAPPER`, the default microphone.
const DEFAULT: u32 = u32::MAX;
/// `WHDR_DONE`: Windows filled the buffer.
const DONE: u32 = 1;

#[link(name = "winmm")]
extern "system" {
    fn waveInOpen(input: *mut isize, device: u32, format: *const Format, callback: usize, instance: usize, flags: u32) -> u32;
    fn waveInPrepareHeader(input: isize, buffer: *mut Buffer, size: u32) -> u32;
    fn waveInAddBuffer(input: isize, buffer: *mut Buffer, size: u32) -> u32;
    fn waveInStart(input: isize) -> u32;
    fn waveInReset(input: isize) -> u32;
    fn waveInClose(input: isize) -> u32;
}

fn check(error: u32, what: &str) {
    if error != 0 {
        eprintln!("{what} (winmm error {error})");
        std::process::exit(1);
    }
}

fn main() {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(60);
    let format = Format { tag: 1, channels: 1, rate: 16_000, bytes_per_sec: 32_000, block: 2, bits: 16, extra: 0 };
    let mut input = 0;
    // SAFETY: the format lives for the call, and there is no callback.
    check(unsafe { waveInOpen(&mut input, DEFAULT, &format, 0, 0, 0) }, "no microphone");
    // 100 ms each. They live until the process ends.
    let mut buffers: Vec<Box<Buffer>> = (0..4)
        .map(|_| {
            let data = Box::leak(Box::new([0u8; 3200]));
            Box::new(Buffer { data: data.as_mut_ptr(), len: 3200, recorded: 0, user: 0, flags: 0, loops: 0, next: 0, reserved: 0 })
        })
        .collect();
    let size = std::mem::size_of::<Buffer>() as u32;
    for buffer in &mut buffers {
        // SAFETY: the buffer and its data stay where they are while the input is open.
        check(unsafe { waveInPrepareHeader(input, &mut **buffer, size) }, "no buffer");
        check(unsafe { waveInAddBuffer(input, &mut **buffer, size) }, "no buffer");
    }
    // SAFETY: the handle is open.
    check(unsafe { waveInStart(input) }, "the microphone did not start");
    println!("open");
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut filled = Instant::now();
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        for buffer in &mut buffers {
            // SAFETY: Windows sets the flag from its own thread, so it is read this way. A
            // buffer that is done is ours until it is added again.
            if unsafe { std::ptr::read_volatile(&buffer.flags) } & DONE != 0 {
                filled = Instant::now();
                check(unsafe { waveInAddBuffer(input, &mut **buffer, size) }, "no buffer");
            }
        }
        // A muted microphone still fills the buffers, with silence. One that is gone does not.
        check(u32::from(filled.elapsed() > Duration::from_secs(3)), "the microphone went away");
    }
    // SAFETY: the handle is open. The reset gives the buffers back before the close.
    unsafe {
        waveInReset(input);
        waveInClose(input);
    }
}
