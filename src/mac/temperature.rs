//! The GPU's temperature. Apple documents no way to read it, so this asks the chip that watches over
//! the hardware (the SMC), as other monitors do. If a new Mac answers differently, the Metric is
//! Unavailable.

use super::registry::{self, Handle};
use std::ffi::c_void;

unsafe extern "C" {
    fn IOServiceOpen(service: Handle, task: u32, kind: u32, connection: *mut Handle) -> i32;
    fn IOServiceClose(connection: Handle) -> i32;
    fn IOConnectCallStructMethod(
        connection: Handle,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
    static mach_task_self_: u32;
}

/// What the SMC takes and returns. Its layout is fixed by the driver.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Message {
    key: u32,
    version: [u8; 6],
    limits: [u32; 4],
    size: u32,
    kind: u32,
    attributes: u8,
    _unused: [u8; 3],
    result: u8,
    status: u8,
    command: u8,
    index: u32,
    bytes: [u8; 32],
}
const _: () = assert!(size_of::<Message>() == 80);

const READ: u8 = 5;
const KEY_AT: u8 = 8;
const DESCRIBE: u8 = 9;

struct Smc(Handle);

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.0) };
    }
}

impl Smc {
    fn open() -> Option<Self> {
        let service = registry::entries(c"AppleSMC").into_iter().next()?;
        let mut connection = 0;
        let opened = unsafe { IOServiceOpen(service.0, mach_task_self_, 0, &mut connection) } == 0;
        opened.then_some(Self(connection))
    }

    fn ask(&self, message: Message) -> Option<Message> {
        const HANDLE_EVENT: u32 = 2;
        let mut answer = Message::default();
        let mut size = size_of::<Message>();
        let result = unsafe {
            IOConnectCallStructMethod(
                self.0,
                HANDLE_EVENT,
                &raw const message as *const c_void,
                size_of::<Message>(),
                &raw mut answer as *mut c_void,
                &mut size,
            )
        };
        (result == 0 && answer.result == 0).then_some(answer)
    }

    fn describe(&self, key: u32) -> Option<Message> {
        self.ask(Message { key, command: DESCRIBE, ..Default::default() })
    }

    fn read(&self, key: u32, size: u32) -> Option<[u8; 32]> {
        Some(self.ask(Message { key, size, command: READ, ..Default::default() })?.bytes)
    }

    /// The keys of the GPU's sensors, whose names start with "Tg" on every Apple chip so far.
    fn gpu_sensors(&self) -> Vec<u32> {
        let Some(count) = self.read(u32::from_be_bytes(*b"#KEY"), 4) else { return vec![] };
        let count = u32::from_be_bytes([count[0], count[1], count[2], count[3]]);
        (0..count)
            .filter_map(|index| Some(self.ask(Message { index, command: KEY_AT, ..Default::default() })?.key))
            .filter(|key| key.to_be_bytes().starts_with(b"Tg"))
            .filter(|key| {
                self.describe(*key).is_some_and(|d| d.size == 4 && d.kind == u32::from_be_bytes(*b"flt "))
            })
            .collect()
    }

    fn celsius(&self, key: u32) -> Option<f64> {
        let b = self.read(key, 4)?;
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64;
        // Sensors of parts that are asleep or absent read as nonsense.
        (10.0..130.0).contains(&v).then_some(v)
    }
}

/// The GPU's hottest spot. Finding its sensors takes a moment, so this is a check for a thread.
pub fn gpu_temperature() -> impl FnMut() -> Option<f64> {
    let smc = Smc::open();
    let sensors = smc.as_ref().map(Smc::gpu_sensors).unwrap_or_default();
    move || {
        let smc = smc.as_ref()?;
        sensors.iter().filter_map(|key| smc.celsius(*key)).reduce(f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with: cargo test live -- --ignored --nocapture
    #[test]
    #[ignore = "reads this Mac's real sensors"]
    fn live_temperature() {
        let smc = Smc::open().unwrap();
        for key in smc.gpu_sensors() {
            println!("{} {:?}", String::from_utf8_lossy(&key.to_be_bytes()), smc.celsius(key));
        }
        println!("hottest: {:?}", gpu_temperature()());
    }
}
