//! Runs a mapped arm64 image on the Unicorn CPU emulator.
//!
//! Imports are stubs. When the image branches to one, the emulator stops and reports
//! the symbol, unless a host function is registered for it. A host function reads its
//! arguments from the emulated registers, returns a value in x0, and execution resumes
//! at the caller. Nothing else reaches the host.

use butterfly_macho::loader::{ImportStub, LoadedImage};
use std::collections::HashMap;
use std::ffi::{c_int, c_void, CStr};
use std::fmt;

pub mod host;

#[allow(non_camel_case_types)]
mod sys {
    use std::ffi::{c_char, c_int, c_void};

    #[repr(C)]
    pub struct uc_engine {
        _private: [u8; 0],
    }

    pub type uc_err = c_int;
    pub const UC_ERR_OK: uc_err = 0;
    pub const UC_ARCH_ARM64: c_int = 2;
    pub const UC_MODE_ARM: c_int = 0;
    pub const UC_PROT_ALL: u32 = 7;
    pub const UC_HOOK_CODE: c_int = 4;

    // Register ids from <unicorn/arm64.h> (Unicorn 2.1.x), checked with a C probe.
    pub const REG_X0: c_int = 199;
    pub const REG_X29: c_int = 1;
    pub const REG_X30: c_int = 2;
    pub const REG_SP: c_int = 4;
    pub const REG_PC: c_int = 260;

    #[link(name = "unicorn")]
    extern "C" {
        pub fn uc_open(arch: c_int, mode: c_int, uc: *mut *mut uc_engine) -> uc_err;
        pub fn uc_close(uc: *mut uc_engine) -> uc_err;
        pub fn uc_mem_map(uc: *mut uc_engine, address: u64, size: usize, perms: u32) -> uc_err;
        pub fn uc_mem_write(
            uc: *mut uc_engine,
            address: u64,
            bytes: *const c_void,
            size: usize,
        ) -> uc_err;
        pub fn uc_mem_read(uc: *mut uc_engine, address: u64, bytes: *mut c_void, size: usize) -> uc_err;
        pub fn uc_reg_write(uc: *mut uc_engine, regid: c_int, value: *const c_void) -> uc_err;
        pub fn uc_reg_read(uc: *mut uc_engine, regid: c_int, value: *mut c_void) -> uc_err;
        pub fn uc_hook_add(
            uc: *mut uc_engine,
            hh: *mut usize,
            hook_type: c_int,
            callback: *mut c_void,
            user_data: *mut c_void,
            begin: u64,
            end: u64,
            ...
        ) -> uc_err;
        pub fn uc_emu_start(
            uc: *mut uc_engine,
            begin: u64,
            until: u64,
            timeout: u64,
            count: usize,
        ) -> uc_err;
        pub fn uc_emu_stop(uc: *mut uc_engine) -> uc_err;
        pub fn uc_strerror(code: uc_err) -> *const c_char;
    }
}

const PAGE: u64 = 0x1000;
const STACK_BASE: u64 = 0x0000_7fff_0000_0000;
const STACK_SIZE: u64 = 0x0010_0000;
/// Execution stops when the image returns here, so `main` returning ends the run.
const EXIT_ADDRESS: u64 = 0x0000_6000_0000_0000;
/// Zeroed objects for data imports (class objects, runtime variables) live here.
const DATA_BASE: u64 = 0x0000_5000_0000_0000;
const DATA_SIZE: u64 = 0x0001_0000;
const DATA_OBJECT_SIZE: u64 = 64;
/// `brk #0`: traps if a stub is ever executed without the host intercepting it.
const BRK_0: u32 = 0xd420_0000;

/// A host implementation of one imported symbol. It returns the value for x0.
pub type HostFn = fn(&mut Machine) -> Result<u64, EmuError>;

/// Limits on one run, so a loop cannot hang the tool.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub timeout_us: u64,
    pub max_instructions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout_us: 5_000_000,
            max_instructions: 10_000_000,
        }
    }
}

/// Why execution ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The image returned to the exit address.
    Returned,
    /// Execution reached an import with no host implementation.
    UnimplementedImport {
        symbol: String,
        stub: u64,
        caller: u64,
    },
    /// The CPU or a host function failed.
    Fault { pc: u64, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub stop: Stop,
    /// Symbols whose host implementations ran, in call order.
    pub host_calls: Vec<String>,
    pub final_pc: u64,
    /// The value in x0 when execution stopped.
    pub return_value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmuError {
    Unicorn { operation: &'static str, message: String },
    Image(String),
    /// The app reached behavior this emulator does not implement yet.
    Unsupported(String),
}

impl fmt::Display for EmuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmuError::Unicorn { operation, message } => {
                write!(f, "emulator {operation} failed: {message}")
            }
            EmuError::Image(what) => write!(f, "cannot run image: {what}"),
            EmuError::Unsupported(what) => write!(f, "unsupported: {what}"),
        }
    }
}

impl std::error::Error for EmuError {}

/// Emulator state. Host functions receive it to read arguments and memory.
pub struct Machine {
    uc: *mut sys::uc_engine,
    stubs: HashMap<u64, String>,
    host: HashMap<&'static str, HostFn>,
    host_calls: Vec<String>,
    stop: Option<Stop>,
}

impl Machine {
    fn open() -> Result<Box<Self>, EmuError> {
        let mut uc = std::ptr::null_mut();
        // SAFETY: `uc` is a valid out-pointer for uc_open.
        let err = unsafe { sys::uc_open(sys::UC_ARCH_ARM64, sys::UC_MODE_ARM, &mut uc) };
        check("uc_open", err)?;
        Ok(Box::new(Self {
            uc,
            stubs: HashMap::new(),
            host: HashMap::new(),
            host_calls: Vec::new(),
            stop: None,
        }))
    }

    /// Reads an emulated 64-bit register.
    pub fn reg(&self, regid: c_int) -> Result<u64, EmuError> {
        let mut value = 0u64;
        // SAFETY: `value` is 8 bytes, the size of every general and special register read here.
        let err = unsafe { sys::uc_reg_read(self.uc, regid, &mut value as *mut u64 as *mut c_void) };
        check("uc_reg_read", err)?;
        Ok(value)
    }

    /// Argument register `index` (0 for x0 through 7 for x7).
    pub fn arg(&self, index: u8) -> Result<u64, EmuError> {
        self.reg(sys::REG_X0 + c_int::from(index))
    }

    /// Reads a little-endian 64-bit value from emulated memory.
    pub fn read_u64(&self, address: u64) -> Result<u64, EmuError> {
        let bytes = self.read_mem(address, 8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(&bytes);
        Ok(u64::from_le_bytes(array))
    }

    /// Reads the text of a CoreFoundation string object (`__CFString`). The character
    /// pointer is at offset 16 and the length at offset 24.
    pub fn read_cfstring(&self, object: u64) -> Result<String, EmuError> {
        let data = self.read_u64(object + 16)?;
        let len = self.read_u64(object + 24)?;
        if len > 4096 {
            return Err(EmuError::Unsupported("string object is implausibly long".into()));
        }
        let bytes = self.read_mem(data, len as usize)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Sets an emulated 64-bit register.
    pub fn set_reg(&mut self, regid: c_int, value: u64) -> Result<(), EmuError> {
        // SAFETY: `value` is a valid 8-byte source for the register write.
        let err = unsafe { sys::uc_reg_write(self.uc, regid, &value as *const u64 as *const c_void) };
        check("uc_reg_write", err)
    }

    fn write_mem(&mut self, address: u64, bytes: &[u8]) -> Result<(), EmuError> {
        // SAFETY: the pointer and length describe a live slice; the range was mapped earlier.
        let err = unsafe {
            sys::uc_mem_write(self.uc, address, bytes.as_ptr() as *const c_void, bytes.len())
        };
        check("uc_mem_write", err)
    }

    fn map(&mut self, address: u64, size: u64) -> Result<(), EmuError> {
        let size = usize::try_from(size).map_err(|_| EmuError::Image("region too large".into()))?;
        // SAFETY: plain FFI call with a valid engine handle.
        let err = unsafe { sys::uc_mem_map(self.uc, address, size, sys::UC_PROT_ALL) };
        check("uc_mem_map", err)
    }

    /// Reads `len` bytes of emulated memory.
    pub fn read_mem(&self, address: u64, len: usize) -> Result<Vec<u8>, EmuError> {
        let mut out = vec![0u8; len];
        // SAFETY: `out` has exactly `len` writable bytes.
        let err = unsafe {
            sys::uc_mem_read(self.uc, address, out.as_mut_ptr() as *mut c_void, len)
        };
        check("uc_mem_read", err)?;
        Ok(out)
    }

    fn stop_emulation(&mut self) {
        // SAFETY: the engine is live while `Machine` exists.
        unsafe { sys::uc_emu_stop(self.uc) };
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // SAFETY: `uc` came from uc_open and is closed exactly once here.
        unsafe { sys::uc_close(self.uc) };
    }
}

fn check(operation: &'static str, err: sys::uc_err) -> Result<(), EmuError> {
    if err == sys::UC_ERR_OK {
        return Ok(());
    }
    // SAFETY: uc_strerror returns a static, NUL-terminated string.
    let message = unsafe { CStr::from_ptr(sys::uc_strerror(err)) }
        .to_string_lossy()
        .into_owned();
    Err(EmuError::Unicorn { operation, message })
}

fn round_up(value: u64) -> u64 {
    value.div_ceil(PAGE) * PAGE
}

/// Called before each instruction in the stub range. Intercepts calls to imports.
extern "C" fn on_stub_instruction(
    _uc: *mut sys::uc_engine,
    address: u64,
    _size: u32,
    user: *mut c_void,
) {
    // SAFETY: `user` is the Box<Machine> that registered this hook and outlives the run.
    let machine = unsafe { &mut *(user as *mut Machine) };
    let Some(symbol) = machine.stubs.get(&address).cloned() else {
        return;
    };
    let caller = machine.reg(sys::REG_X30).unwrap_or(0);

    let Some(host_fn) = machine.host.get(symbol.as_str()).copied() else {
        machine.stop = Some(Stop::UnimplementedImport {
            symbol,
            stub: address,
            caller,
        });
        machine.stop_emulation();
        return;
    };

    match host_fn(machine) {
        Ok(value) => {
            machine.host_calls.push(symbol);
            let _ = machine.set_reg(sys::REG_X0, value);
            // Return to the caller: the link register holds the return address.
            let _ = machine.set_reg(sys::REG_PC, caller);
        }
        Err(error) => {
            machine.stop = Some(Stop::Fault {
                pc: address,
                message: error.to_string(),
            });
            machine.stop_emulation();
        }
    }
}

/// Maps `image`, routes its import stubs through `host` or stops, and runs from the entry point.
pub fn run(
    image: &LoadedImage,
    stubs: &[ImportStub],
    host: HashMap<&'static str, HostFn>,
    limits: Limits,
) -> Result<RunReport, EmuError> {
    let entry = image
        .entry_address
        .ok_or_else(|| EmuError::Image("the image has no entry point".into()))?;

    let mut machine = Machine::open()?;
    machine.host = host;

    // The image, with its rebases and binds already applied to `memory`.
    let image_size = round_up(image.memory.len() as u64);
    machine.map(image.load_base, image_size)?;
    machine.write_mem(image.load_base, &image.memory)?;

    // Data imports are variables, not code. Their slots point at zeroed objects in
    // emulated memory; the same symbol shares one object.
    let data_slots: Vec<_> = image
        .bind_slots
        .iter()
        .filter(|slot| is_data_symbol(&slot.symbol))
        .collect();
    if !data_slots.is_empty() {
        machine.map(DATA_BASE, DATA_SIZE)?;
        let mut objects: HashMap<&str, u64> = HashMap::new();
        let mut next = DATA_BASE;
        for slot in data_slots {
            let object = match objects.get(slot.symbol.as_str()) {
                Some(address) => *address,
                None => {
                    if next + DATA_OBJECT_SIZE > DATA_BASE + DATA_SIZE {
                        return Err(EmuError::Image("too many data imports".into()));
                    }
                    let address = next;
                    next += DATA_OBJECT_SIZE;
                    objects.insert(slot.symbol.as_str(), address);
                    address
                }
            };
            machine.write_mem(slot.address, &object.to_le_bytes())?;
        }
    }

    // Import stubs: one trap instruction per slot, under a code hook.
    let mut stub_range = None;
    if !stubs.is_empty() {
        let low = stubs.iter().map(|s| s.address).min().unwrap_or(0);
        let high = stubs.iter().map(|s| s.address).max().unwrap_or(0) + 4;
        let base = low & !(PAGE - 1);
        machine.map(base, round_up(high) - base)?;
        for stub in stubs {
            machine.write_mem(stub.address, &BRK_0.to_le_bytes())?;
            machine.stubs.insert(stub.address, stub.symbol.clone());
        }
        stub_range = Some((low, high));
    }

    machine.map(STACK_BASE, STACK_SIZE)?;
    machine.map(EXIT_ADDRESS, PAGE)?;
    machine.write_mem(EXIT_ADDRESS, &BRK_0.to_le_bytes())?;

    if let Some((low, high)) = stub_range {
        let mut hook = 0usize;
        let user = &mut *machine as *mut Machine as *mut c_void;
        // SAFETY: the callback has the uc_cb_hookcode_t signature; `user` points at the
        // boxed Machine, which does not move while the hook is registered.
        let err = unsafe {
            sys::uc_hook_add(
                machine.uc,
                &mut hook,
                sys::UC_HOOK_CODE,
                on_stub_instruction as *const () as usize as *mut c_void,
                user,
                low,
                high,
            )
        };
        check("uc_hook_add", err)?;
    }

    machine.set_reg(sys::REG_X30, EXIT_ADDRESS)?;
    machine.set_reg(sys::REG_X29, 0)?;
    machine.set_reg(sys::REG_SP, STACK_BASE + STACK_SIZE - 16)?;

    // SAFETY: `machine.uc` is a live engine with memory and hooks configured above.
    let err = unsafe {
        sys::uc_emu_start(
            machine.uc,
            entry,
            EXIT_ADDRESS,
            limits.timeout_us,
            limits.max_instructions,
        )
    };
    let final_pc = machine.reg(sys::REG_PC).unwrap_or(0);

    let stop = match machine.stop.take() {
        Some(stop) => stop,
        None if err == sys::UC_ERR_OK && final_pc == EXIT_ADDRESS => Stop::Returned,
        None => {
            let message = check("uc_emu_start", err)
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "stopped early".into());
            Stop::Fault {
                pc: final_pc,
                message,
            }
        }
    };

    let return_value = machine.reg(sys::REG_X0).unwrap_or(0);
    Ok(RunReport {
        stop,
        host_calls: std::mem::take(&mut machine.host_calls),
        final_pc,
        return_value,
    })
}

/// Imports that name data rather than code: Objective-C class and metaclass objects,
/// runtime structures, and C variables the app reads.
fn is_data_symbol(name: &str) -> bool {
    name.starts_with("_OBJC_CLASS_$_")
        || name.starts_with("_OBJC_METACLASS_$_")
        || name.starts_with("__objc_")
        || name.starts_with("___CFConstantStringClassReference")
        || name.starts_with("_kCF")
        || name == "__DefaultRuneLocale"
        || name == "___stack_chk_guard"
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterfly_macho::loader::{BindSlot, ImportStub, LoadedImage};

    const CODE_BASE: u64 = 0x1000;
    const STUB: u64 = 0x7000_0000_0000;

    /// Calls the import through a stub and returns. Assembled by hand:
    ///   mov x9, x30          ; keep the exit address
    ///   ldr x16, #0x14       ; load the stub address from the literal below
    ///   blr x16              ; call the import (x30 becomes 0x100c)
    ///   mov x30, x9          ; restore the exit address
    ///   ret                  ; return to the exit address
    ///   .quad STUB
    fn program() -> Vec<u8> {
        let words: [u32; 5] = [0xaa1e_03e9, 0x5800_0090, 0xd63f_0200, 0xaa09_03fe, 0xd65f_03c0];
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend_from_slice(&STUB.to_le_bytes());
        bytes
    }

    fn image() -> LoadedImage {
        let mut memory = vec![0u8; 0x1000];
        let code = program();
        memory[..code.len()].copy_from_slice(&code);
        LoadedImage {
            preferred_base: CODE_BASE,
            load_base: CODE_BASE,
            slide: 0,
            entry_address: Some(CODE_BASE),
            memory,
            segments: Vec::new(),
            rebases_applied: 0,
            binds_applied: 0,
            stubs: vec![ImportStub {
                symbol: "_test_import".into(),
                library: "/test".into(),
                address: STUB,
                weak: false,
            }],
            unresolved_symbols: vec!["_test_import".into()],
            bind_slots: Vec::new(),
        }
    }

    #[test]
    fn host_import_returns_to_caller_and_program_returns() {
        let image = image();
        let mut host: HashMap<&'static str, HostFn> = HashMap::new();
        host.insert("_test_import", |_: &mut Machine| Ok(5));

        let report = run(&image, &image.stubs, host, Limits::default()).unwrap();
        assert_eq!(report.stop, Stop::Returned);
        assert_eq!(report.host_calls, vec!["_test_import".to_string()]);
    }

    #[test]
    fn unimplemented_import_stops_and_names_the_symbol() {
        let image = image();
        let report = run(&image, &image.stubs, HashMap::new(), Limits::default()).unwrap();
        match report.stop {
            Stop::UnimplementedImport { symbol, stub, .. } => {
                assert_eq!(symbol, "_test_import");
                assert_eq!(stub, STUB);
            }
            other => panic!("expected an unimplemented import, got {other:?}"),
        }
        assert!(report.host_calls.is_empty());
    }

    /// Loads a data import through its slot: `ldr x16, slot; ldr x0, [x16]; ret`.
    fn data_program(slot: u64) -> Vec<u8> {
        let words: [u32; 3] = [0x5800_0070, 0xf940_0200, 0xd65f_03c0];
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend_from_slice(&slot.to_le_bytes());
        bytes
    }

    #[test]
    fn data_import_slot_points_at_an_object_in_emulated_memory() {
        let slot = CODE_BASE + 0x100;
        let code = data_program(slot);
        let mut memory = vec![0u8; 0x1000];
        memory[..code.len()].copy_from_slice(&code);
        let image = LoadedImage {
            preferred_base: CODE_BASE,
            load_base: CODE_BASE,
            slide: 0,
            entry_address: Some(CODE_BASE),
            memory,
            segments: Vec::new(),
            rebases_applied: 0,
            binds_applied: 1,
            stubs: Vec::new(),
            unresolved_symbols: Vec::new(),
            bind_slots: vec![BindSlot {
                address: slot,
                symbol: "_OBJC_CLASS_$_Foo".into(),
                library: "/test".into(),
                value: STUB,
            }],
        };

        let report = run(&image, &[], HashMap::new(), Limits::default()).unwrap();
        assert_eq!(report.stop, Stop::Returned);
        assert_eq!(report.return_value, DATA_BASE);
    }
}
