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

mod objc;
mod swift;
pub mod swift_types;
use objc::Runtime;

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
    /// D0 to D3 hold the four doubles of a CGRect argument.
    pub const REG_D0: c_int = 40;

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
        pub fn uc_mem_read(
            uc: *mut uc_engine,
            address: u64,
            bytes: *mut c_void,
            size: usize,
        ) -> uc_err;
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
/// Swift objects are allocated here, separate from the Objective-C arena.
pub(crate) const HEAP_BASE: u64 = 0x0000_5800_0000_0000;
pub(crate) const HEAP_SIZE: u64 = 0x0100_0000;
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

#[derive(Debug, Clone, PartialEq)]
pub struct RunReport {
    pub stop: Stop,
    /// Symbols whose host implementations ran, in call order.
    pub host_calls: Vec<String>,
    pub final_pc: u64,
    /// The value in x0 when execution stopped.
    pub return_value: u64,
    /// Every Objective-C message the app sent, in order. Class messages read `Class selector`;
    /// instance messages read `Class -selector`.
    pub messages: Vec<String>,
    /// The view tree the app built, rooted at the first window's controller view.
    pub screen: Option<ScreenNode>,
}

/// One view in the app's screen: its UIKit class, its text if it has any, and its children.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenNode {
    /// The emulated object's address, used to send taps back to the app.
    pub address: u64,
    /// The frame the app gave the view (x, y, width, height), relative to its superview.
    pub frame: Option<[f32; 4]>,
    pub class: String,
    pub text: Option<String>,
    pub children: Vec<ScreenNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmuError {
    Unicorn {
        operation: &'static str,
        message: String,
    },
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
    messages: Vec<String>,
    stop: Option<Stop>,
    runtime: Runtime,
    data_next: u64,
    singletons: HashMap<u64, u64>,
    window_roots: HashMap<u64, u64>,
    view_texts: HashMap<u64, String>,
    button_actions: HashMap<u64, (u64, u64)>,
    presented: Vec<u64>,
    view_frames: HashMap<u64, [f64; 4]>,
    heap_next: u64,
    swift_metadata: HashMap<u64, u64>,
    witness_tables: HashMap<u64, u64>,
    controller_views: HashMap<u64, u64>,
    view_children: HashMap<u64, Vec<u64>>,
    arrays: HashMap<u64, Vec<u64>>,
    dictionaries: HashMap<u64, HashMap<u64, u64>>,
    pc_override: Option<u64>,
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
            messages: Vec::new(),
            stop: None,
            runtime: Runtime::default(),
            data_next: DATA_BASE,
            singletons: HashMap::new(),
            window_roots: HashMap::new(),
            view_texts: HashMap::new(),
            button_actions: HashMap::new(),
            presented: Vec::new(),
            view_frames: HashMap::new(),
            heap_next: HEAP_BASE,
            swift_metadata: HashMap::new(),
            witness_tables: HashMap::new(),
            controller_views: HashMap::new(),
            view_children: HashMap::new(),
            arrays: HashMap::new(),
            dictionaries: HashMap::new(),
            pc_override: None,
        }))
    }

    /// Reads an emulated 64-bit register.
    pub fn reg(&self, regid: c_int) -> Result<u64, EmuError> {
        let mut value = 0u64;
        // SAFETY: `value` is 8 bytes, the size of every general and special register read here.
        let err =
            unsafe { sys::uc_reg_read(self.uc, regid, &mut value as *mut u64 as *mut c_void) };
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

    /// Writes a CoreFoundation string object holding `text` into the object arena.
    fn make_cfstring(&mut self, text: &str) -> Result<u64, EmuError> {
        let bytes = text.as_bytes();
        let size = (32 + bytes.len() as u64 + 15) & !15;
        let object = self.data_next;
        let end = object
            .checked_add(size)
            .ok_or_else(|| EmuError::Image("string address overflow".into()))?;
        if end > DATA_BASE + DATA_SIZE {
            return Err(EmuError::Image("Objective-C object arena is full".into()));
        }
        self.data_next = end;
        let mut header = [0u8; 32];
        header[16..24].copy_from_slice(&(object + 32).to_le_bytes());
        header[24..32].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        self.write_mem(object, &header)?;
        self.write_mem(object + 32, bytes)?;
        Ok(object)
    }

    /// Reads the text of a CoreFoundation string object (`__CFString`). The character
    /// pointer is at offset 16 and the length at offset 24.
    pub fn read_cfstring(&self, object: u64) -> Result<String, EmuError> {
        let data = self.read_u64(
            object
                .checked_add(16)
                .ok_or_else(|| EmuError::Image("CFString address overflow".into()))?,
        )?;
        let len = self.read_u64(
            object
                .checked_add(24)
                .ok_or_else(|| EmuError::Image("CFString address overflow".into()))?,
        )?;
        if len > 4096 {
            return Err(EmuError::Unsupported(
                "string object is implausibly long".into(),
            ));
        }
        let bytes = self.read_mem(data, len as usize)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn read_cstring(&self, address: u64) -> Result<String, EmuError> {
        let mut bytes = Vec::new();
        for offset in 0..4096u64 {
            let current = address
                .checked_add(offset)
                .ok_or_else(|| EmuError::Image("C string address overflow".into()))?;
            let byte = self.read_mem(current, 1)?[0];
            if byte == 0 {
                return String::from_utf8(bytes)
                    .map_err(|_| EmuError::Unsupported("C string is not UTF-8".into()));
            }
            bytes.push(byte);
        }
        Err(EmuError::Unsupported(
            "C string exceeds the 4096-byte limit".into(),
        ))
    }

    /// Sets an emulated 64-bit register.
    pub fn set_reg(&mut self, regid: c_int, value: u64) -> Result<(), EmuError> {
        // SAFETY: `value` is a valid 8-byte source for the register write.
        let err =
            unsafe { sys::uc_reg_write(self.uc, regid, &value as *const u64 as *const c_void) };
        check("uc_reg_write", err)
    }

    fn write_mem(&mut self, address: u64, bytes: &[u8]) -> Result<(), EmuError> {
        // SAFETY: the pointer and length describe a live slice; the range was mapped earlier.
        let err = unsafe {
            sys::uc_mem_write(
                self.uc,
                address,
                bytes.as_ptr() as *const c_void,
                bytes.len(),
            )
        };
        check("uc_mem_write", err)
    }

    fn prepare_runtime(&mut self, image: &LoadedImage) -> Result<(), EmuError> {
        self.map(DATA_BASE, DATA_SIZE)?;
        self.data_next = DATA_BASE;
        let mut objects = HashMap::<String, u64>::new();
        let mut external_classes = Vec::new();
        let mut runtime_image = image.clone();
        for slot in image
            .bind_slots
            .iter()
            .filter(|slot| is_data_symbol(&slot.symbol))
        {
            let object = match objects.get(&slot.symbol) {
                Some(address) => *address,
                None => {
                    if self.data_next + DATA_OBJECT_SIZE > DATA_BASE + DATA_SIZE {
                        return Err(EmuError::Image("too many data imports".into()));
                    }
                    let address = self.data_next;
                    self.data_next += DATA_OBJECT_SIZE;
                    objects.insert(slot.symbol.clone(), address);
                    if let Some(name) = slot.symbol.strip_prefix("_OBJC_CLASS_$_") {
                        external_classes.push((name.to_owned(), address));
                    }
                    address
                }
            };
            self.write_mem(slot.address, &object.to_le_bytes())?;
            let offset = slot
                .address
                .checked_sub(runtime_image.load_base)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| EmuError::Image("data import slot precedes image".into()))?;
            let end = offset
                .checked_add(8)
                .ok_or_else(|| EmuError::Image("data import slot range overflow".into()))?;
            let target = runtime_image
                .memory
                .get_mut(offset..end)
                .ok_or_else(|| EmuError::Image("data import slot exceeds image".into()))?;
            target.copy_from_slice(&object.to_le_bytes());
        }
        self.runtime = Runtime::from_image(&runtime_image, &external_classes)?;
        Ok(())
    }

    fn allocate_instance(&mut self, class_address: u64) -> Result<u64, EmuError> {
        let size = self.runtime.instance_size(class_address) as u64;
        let size = size
            .checked_add(15)
            .map(|value| value & !15)
            .ok_or_else(|| EmuError::Image("object size overflow".into()))?;
        let end = self
            .data_next
            .checked_add(size)
            .ok_or_else(|| EmuError::Image("object address overflow".into()))?;
        if end > DATA_BASE + DATA_SIZE {
            return Err(EmuError::Image("Objective-C object arena is full".into()));
        }
        let object = self.data_next;
        self.data_next = end;
        self.write_mem(object, &class_address.to_le_bytes())?;
        self.runtime.add_instance(object, class_address);
        Ok(object)
    }

    pub(crate) fn objc_get_class(&self, name_pointer: u64) -> Result<u64, EmuError> {
        let name = self.read_cstring(name_pointer)?;
        Ok(self.runtime.class_address(&name).unwrap_or(0))
    }

    pub(crate) fn objc_get_metaclass(&self, name_pointer: u64) -> Result<u64, EmuError> {
        let name = self.read_cstring(name_pointer)?;
        Ok(self
            .runtime
            .class_address(&name)
            .and_then(|address| self.runtime.metaclass(address))
            .unwrap_or(0))
    }

    pub(crate) fn objc_register_selector(&self, name_pointer: u64) -> Result<u64, EmuError> {
        let name = self.read_cstring(name_pointer)?;
        Ok(self.runtime.selector_address(&name).unwrap_or(name_pointer))
    }

    pub(crate) fn objc_set_property_nonatomic(&mut self) -> Result<u64, EmuError> {
        let object = self.arg(0)?;
        let value = self.arg(2)?;
        let offset = self.arg(3)? as i64;
        if object == 0 {
            return Ok(0);
        }
        let address = object
            .checked_add_signed(offset)
            .ok_or_else(|| EmuError::Image("Objective-C property address overflow".into()))?;
        self.write_mem(address, &value.to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn objc_msg_send(&mut self) -> Result<u64, EmuError> {
        let receiver = self.arg(0)?;
        let selector_pointer = self.arg(1)?;
        self.dispatch_objc_message(receiver, selector_pointer, None)
    }

    pub(crate) fn objc_msg_send_super2(&mut self) -> Result<u64, EmuError> {
        let super_info = self.arg(0)?;
        let receiver = self.read_u64(super_info)?;
        let current_class = self.read_u64(
            super_info
                .checked_add(8)
                .ok_or_else(|| EmuError::Image("objc_super address overflow".into()))?,
        )?;
        let start = self
            .runtime
            .superclass(current_class)
            .unwrap_or(current_class);
        self.dispatch_objc_message(receiver, self.arg(1)?, Some(start))
    }

    fn dispatch_objc_message(
        &mut self,
        receiver: u64,
        selector_pointer: u64,
        start_class: Option<u64>,
    ) -> Result<u64, EmuError> {
        if receiver == 0 {
            return Ok(0);
        }
        let selector = self.read_cstring(selector_pointer)?;
        let receiver_is_class = self.runtime.class_name(receiver).is_some();
        let owner = if receiver_is_class {
            self.runtime.class_name(receiver).unwrap_or("?").to_string()
        } else {
            self.runtime
                .instance_class(receiver)
                .and_then(|class| self.runtime.class_name(class))
                .unwrap_or("?")
                .to_string()
        };
        let marker = if receiver_is_class { "" } else { "-" };
        self.messages.push(format!("{owner} {marker}{selector}"));
        if !receiver_is_class && (selector == "setFrame:" || selector == "initWithFrame:") {
            let mut frame = [0f64; 4];
            for (index, slot) in frame.iter_mut().enumerate() {
                *slot = f64::from_bits(self.reg(sys::REG_D0 + index as c_int)?);
            }
            self.view_frames.insert(receiver, frame);
        }
        let class_address = if receiver_is_class {
            receiver
        } else if let Some(class_address) = self.runtime.instance_class(receiver) {
            class_address
        } else {
            self.read_u64(receiver)
                .ok()
                .filter(|address| self.runtime.class_name(*address).is_some())
                .unwrap_or(0)
        };
        let class_name = self
            .runtime
            .class_name(class_address)
            .unwrap_or("<unknown class>")
            .to_owned();
        let lookup_class = start_class.unwrap_or(class_address);
        if let Some(implementation) =
            self.runtime
                .method(lookup_class, &selector, receiver_is_class)
        {
            if !receiver_is_class {
                self.set_reg(sys::REG_X0, receiver)?;
            }
            self.pc_override = Some(implementation);
            return Ok(0);
        }

        if !receiver_is_class && matches!(class_name.as_str(), "NSArray" | "NSMutableArray") {
            match selector.as_str() {
                "addObject:" => {
                    let value = self.arg(2)?;
                    self.arrays.entry(receiver).or_default().push(value);
                    return Ok(0);
                }
                "objectAtIndex:" => {
                    let index = usize::try_from(self.arg(2)?).map_err(|_| {
                        EmuError::Unsupported("NSArray index does not fit host size".into())
                    })?;
                    return self
                        .arrays
                        .get(&receiver)
                        .and_then(|items| items.get(index))
                        .copied()
                        .ok_or_else(|| {
                            EmuError::Unsupported(format!("NSArray index {index} is out of bounds"))
                        });
                }
                "count" => {
                    return Ok(self.arrays.get(&receiver).map_or(0, |items| items.len()) as u64)
                }
                "removeAllObjects" => {
                    self.arrays.entry(receiver).or_default().clear();
                    return Ok(0);
                }
                "containsObject:" => {
                    let item = self.arg(2)?;
                    return Ok(u64::from(
                        self.arrays
                            .get(&receiver)
                            .is_some_and(|items| items.contains(&item)),
                    ));
                }
                _ => {}
            }
        }
        if !receiver_is_class
            && matches!(class_name.as_str(), "NSDictionary" | "NSMutableDictionary")
        {
            match selector.as_str() {
                "setObject:forKey:" => {
                    let value = self.arg(2)?;
                    let key = self.arg(3)?;
                    self.dictionaries
                        .entry(receiver)
                        .or_default()
                        .insert(key, value);
                    return Ok(0);
                }
                "objectForKey:" => {
                    let key = self.arg(2)?;
                    return Ok(self
                        .dictionaries
                        .get(&receiver)
                        .and_then(|items| items.get(&key))
                        .copied()
                        .unwrap_or(0));
                }
                "count" => {
                    return Ok(self
                        .dictionaries
                        .get(&receiver)
                        .map_or(0, |items| items.len()) as u64)
                }
                "removeAllObjects" => {
                    self.dictionaries.entry(receiver).or_default().clear();
                    return Ok(0);
                }
                _ => {}
            }
        }

        if receiver_is_class
            && matches!(
                selector.as_str(),
                "alloc"
                    | "new"
                    | "buttonWithType:"
                    | "array"
                    | "arrayWithObject:"
                    | "arrayWithObjects:"
                    | "arrayWithCapacity:"
                    | "dictionary"
                    | "dictionaryWithCapacity:"
                    | "imageNamed:"
                    | "imageNamed:inBundle:compatibleWithTraitCollection:"
                    | "colorWithWhite:alpha:"
                    | "colorWithRed:green:blue:alpha:"
                    | "fontWithName:size:"
                    | "systemFontOfSize:"
                    | "boldSystemFontOfSize:"
            )
        {
            let object = self.allocate_instance(receiver)?;
            if matches!(
                selector.as_str(),
                "array" | "arrayWithObject:" | "arrayWithObjects:" | "arrayWithCapacity:"
            ) {
                let mut values = Vec::new();
                if selector == "arrayWithObject:" {
                    values.push(self.arg(2)?);
                }
                if selector == "arrayWithObjects:" {
                    // Apple's arm64 ABI passes the first variadic object in x2 and the
                    // rest on the stack, starting at SP, ending at a nil entry.
                    let first = self.arg(2)?;
                    if first != 0 {
                        values.push(first);
                        let sp = self.reg(sys::REG_SP)?;
                        for index in 0..256u64 {
                            let value = self.read_u64(sp + 8 * index)?;
                            if value == 0 {
                                break;
                            }
                            values.push(value);
                        }
                    }
                }
                self.arrays.insert(object, values);
            } else if matches!(selector.as_str(), "dictionary" | "dictionaryWithCapacity:") {
                self.dictionaries.insert(object, HashMap::new());
            }
            return Ok(object);
        }
        if !receiver_is_class
            && (selector == "init"
                || selector.starts_with("initWith")
                || matches!(
                    selector.as_str(),
                    "retain" | "autorelease" | "retainAutoreleasedReturnValue" | "copy"
                ))
        {
            return Ok(receiver);
        }
        if selector == "release" || selector == "dealloc" {
            return Ok(0);
        }
        if selector == "class" && !receiver_is_class {
            return Ok(class_address);
        }
        if selector == "isKindOfClass:" && !receiver_is_class {
            let expected = self.arg(2)?;
            return Ok(u64::from(self.runtime.is_subclass(class_address, expected)));
        }
        if selector == "respondsToSelector:" && !receiver_is_class {
            let name = self.read_cstring(self.arg(2)?)?;
            return Ok(u64::from(
                self.runtime.method(class_address, &name, false).is_some(),
            ));
        }
        if selector == "setRootViewController:" && !receiver_is_class {
            self.window_roots.insert(receiver, self.arg(2)?);
            return Ok(0);
        }
        if selector == "view" && !receiver_is_class {
            let controller_class = self.runtime.class_address("UIViewController");
            if controller_class.is_some_and(|class| self.runtime.is_subclass(class_address, class))
            {
                if let Some(view) = self.controller_views.get(&receiver) {
                    return Ok(*view);
                }
                let view_class = self.runtime.class_address("UIView").ok_or_else(|| {
                    EmuError::Unsupported("UIKit class UIView is unavailable".into())
                })?;
                let view = self.allocate_instance(view_class)?;
                self.controller_views.insert(receiver, view);
                return Ok(view);
            }
        }
        // A presented controller replaces the screen until it is dismissed.
        if !receiver_is_class && selector == "presentModalViewController:animated:" {
            let controller = self.arg(2)?;
            self.presented.push(controller);
            // Build the controller's view now, as UIKit does when a controller is shown.
            let view_selector = self.data_next;
            self.write_mem(view_selector, b"view\0")?;
            self.data_next += 16;
            let _ = self.dispatch_objc_message(controller, view_selector, None)?;
            // viewDidLoad is optional; when the app defines it, it runs on return from here.
            let did_load_selector = self.data_next;
            self.write_mem(did_load_selector, b"viewDidLoad\0")?;
            self.data_next += 16;
            let _ = self.dispatch_objc_message(controller, did_load_selector, None);
            return Ok(0);
        }
        if !receiver_is_class
            && matches!(
                selector.as_str(),
                "dismissModalViewControllerAnimated:" | "dismissViewControllerAnimated:completion:"
            )
        {
            self.presented.pop();
            return Ok(0);
        }
        // Text fields are not editable yet, so their text reads as nil (no string).
        if !receiver_is_class && selector == "text" && class_name == "UITextField" {
            return match self.view_texts.get(&receiver).cloned() {
                Some(text) => self.make_cfstring(&text),
                None => Ok(0),
            };
        }
        // CGColorRef is only handed to layer setters, which are no-ops, so the color object stands in.
        if !receiver_is_class && selector == "CGColor" {
            return Ok(receiver);
        }
        // Layer properties are only set, never drawn, so a view stands in for its layer.
        if !receiver_is_class && selector == "layer" {
            return Ok(receiver);
        }
        // Core Animation factories return a new layer object each time.
        if receiver_is_class && selector == "layer" {
            return self.allocate_instance(receiver);
        }
        if receiver_is_class
            && matches!(
                selector.as_str(),
                "mainScreen"
                    | "sharedApplication"
                    | "currentDevice"
                    | "clearColor"
                    | "whiteColor"
                    | "blackColor"
                    | "redColor"
                    | "grayColor"
                    | "darkGrayColor"
            )
        {
            if let Some(object) = self.singletons.get(&receiver) {
                return Ok(*object);
            }
            let object = self.allocate_instance(receiver)?;
            self.singletons.insert(receiver, object);
            return Ok(object);
        }
        if !receiver_is_class && selector == "addTarget:action:forControlEvents:" {
            let target = self.arg(2)?;
            let action = self.arg(3)?;
            self.button_actions.insert(receiver, (target, action));
        }
        if matches!(
            selector.as_str(),
            "addSubview:"
                | "insertSubview:atIndex:"
                | "insertSublayer:atIndex:"
                | "addSublayer:"
                | "removeFromSuperview"
                | "bringSubviewToFront:"
                | "sendSubviewToBack:"
                | "setNeedsLayout"
                | "layoutIfNeeded"
                | "setNeedsDisplay"
                | "viewDidLoad"
                | "viewWillAppear:"
                | "viewDidAppear:"
                | "viewWillDisappear:"
                | "viewDidDisappear:"
                | "makeKeyAndVisible"
                | "setDelegate:"
                | "setDataSource:"
                | "addTarget:action:forControlEvents:"
                | "addGestureRecognizer:"
                | "becomeFirstResponder"
                | "resignFirstResponder"
        ) || selector.starts_with("set") && selector.ends_with(':')
        {
            if selector == "addSubview:" && !receiver_is_class {
                let child = self.arg(2)?;
                self.view_children.entry(receiver).or_default().push(child);
            }
            if !receiver_is_class && (selector == "setText:" || selector == "setTitle:forState:") {
                // The text is a CoreFoundation string; anything else simply has no text.
                if let Ok(text) = self.read_cfstring(self.arg(2)?) {
                    self.view_texts.insert(receiver, text);
                }
            }
            if selector == "makeKeyAndVisible" {
                if let Some(root) = self.window_roots.get(&receiver).copied() {
                    if let Some(class_address) = self.runtime.instance_class(root) {
                        if let (Some(selector), Some(implementation)) = (
                            self.runtime.selector_address("viewDidLoad"),
                            self.runtime.method(class_address, "viewDidLoad", false),
                        ) {
                            self.set_reg(sys::REG_X0, root)?;
                            self.set_reg(sys::REG_X0 + 1, selector)?;
                            self.pc_override = Some(implementation);
                        }
                    }
                }
            }
            return Ok(0);
        }
        if matches!(
            selector.as_str(),
            "bounds" | "frame" | "isPad" | "userInterfaceIdiom"
        ) {
            self.set_reg(sys::REG_X0 + 1, 0)?;
            return Ok(0);
        }
        // CoreFoundation string constants (__CFString) keep their length at offset 24.
        // They have no class object we track, so length is read from that field.
        if selector == "length" && self.runtime.class_name(class_address).is_none() {
            return self.read_u64(receiver + 24);
        }
        Err(EmuError::Unsupported(format!(
            "Objective-C message {class_name} {selector} is not implemented"
        )))
    }

    fn start_application(&mut self, delegate_name: &str) -> Result<u64, EmuError> {
        let class_address = self.runtime.class_address(delegate_name).ok_or_else(|| {
            EmuError::Unsupported(format!(
                "application delegate class {delegate_name} was not found"
            ))
        })?;
        let selector = "application:didFinishLaunchingWithOptions:";
        let selector_address = self.runtime.selector_address(selector).ok_or_else(|| {
            EmuError::Unsupported(format!(
                "application delegate does not implement {selector}"
            ))
        })?;
        let implementation = self
            .runtime
            .method(class_address, selector, false)
            .ok_or_else(|| {
                EmuError::Unsupported(format!(
                    "application delegate does not implement {selector}"
                ))
            })?;
        let delegate = self.allocate_instance(class_address)?;
        let application = self
            .runtime
            .class_address("UIApplication")
            .map(|class| self.allocate_instance(class))
            .transpose()?
            .unwrap_or(0);
        self.set_reg(sys::REG_X0, delegate)?;
        self.set_reg(sys::REG_X0 + 1, selector_address)?;
        self.set_reg(sys::REG_X0 + 2, application)?;
        self.set_reg(sys::REG_X0 + 3, 0)?;
        self.pc_override = Some(implementation);
        Ok(0)
    }

    /// Reserves `size` bytes (at least 16, 16-byte aligned) in the Swift heap.
    fn heap_alloc(&mut self, size: u64) -> Result<u64, EmuError> {
        let size = size
            .max(16)
            .checked_add(15)
            .map(|value| value & !15)
            .ok_or_else(|| EmuError::Image("allocation size overflow".into()))?;
        let address = self.heap_next;
        let end = address
            .checked_add(size)
            .filter(|end| *end <= HEAP_BASE + HEAP_SIZE)
            .ok_or_else(|| EmuError::Image("Swift heap is full".into()))?;
        self.heap_next = end;
        Ok(address)
    }

    fn write_bytes(&mut self, address: u64, bytes: &[u8]) -> Result<(), EmuError> {
        self.write_mem(address, bytes)
    }

    fn write_u64(&mut self, address: u64, value: u64) -> Result<(), EmuError> {
        self.write_mem(address, &value.to_le_bytes())
    }

    /// Makes the emulator continue at `address` when the current host function returns,
    /// with the link register still pointing at the original caller.
    fn redirect(&mut self, address: u64) {
        self.pc_override = Some(address);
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
        let err =
            unsafe { sys::uc_mem_read(self.uc, address, out.as_mut_ptr() as *mut c_void, len) };
        check("uc_mem_read", err)?;
        Ok(out)
    }

    /// The view tree the app built, starting at the first window's root controller view.
    pub fn screen(&self) -> Option<ScreenNode> {
        if let Some(presented) = self.presented.last() {
            return Some(match self.controller_views.get(presented) {
                Some(view) => self.screen_node(*view, 0),
                None => ScreenNode {
                    address: *presented,
                    frame: None,
                    class: "UIViewController".into(),
                    text: None,
                    children: Vec::new(),
                },
            });
        }
        let controller = *self.window_roots.values().next()?;
        let view = *self.controller_views.get(&controller)?;
        Some(self.screen_node(view, 0))
    }

    fn screen_node(&self, view: u64, depth: usize) -> ScreenNode {
        let class = self
            .runtime
            .instance_class(view)
            .and_then(|class| self.runtime.class_name(class))
            .unwrap_or("UIView")
            .to_string();
        let children = if depth < 64 {
            self.view_children
                .get(&view)
                .map(|items| items.iter().map(|child| self.screen_node(*child, depth + 1)).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        ScreenNode {
            address: view,
            frame: self.view_frames.get(&view).map(|f| [f[0] as f32, f[1] as f32, f[2] as f32, f[3] as f32]),
            class,
            text: self.view_texts.get(&view).cloned(),
            children,
        }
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
            if symbol != "_objc_msgSend" && symbol != "_objc_msgSendSuper2" {
                machine.host_calls.push(symbol);
            }
            let next_pc = match machine.pc_override.take() {
                Some(address) => address,
                None => {
                    if let Err(error) = machine.set_reg(sys::REG_X0, value) {
                        machine.stop = Some(Stop::Fault {
                            pc: address,
                            message: error.to_string(),
                        });
                        machine.stop_emulation();
                        return;
                    }
                    caller
                }
            };
            if let Err(error) = machine.set_reg(sys::REG_PC, next_pc) {
                machine.stop = Some(Stop::Fault {
                    pc: address,
                    message: error.to_string(),
                });
                machine.stop_emulation();
            }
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
pub fn start(
    image: &LoadedImage,
    stubs: &[ImportStub],
    host: HashMap<&'static str, HostFn>,
    limits: Limits,
) -> Result<(Session, RunReport), EmuError> {
    start_with_frameworks(image, stubs, host, limits, &[])
}

/// Like `start`, and also maps embedded frameworks. Each framework is an image already
/// mapped at its own load address; the app's imports that name a framework export were
/// bound to that export when the app was loaded, so calls to them run framework code.
pub fn start_with_frameworks(
    image: &LoadedImage,
    stubs: &[ImportStub],
    host: HashMap<&'static str, HostFn>,
    limits: Limits,
    frameworks: &[LoadedImage],
) -> Result<(Session, RunReport), EmuError> {
    let entry = image
        .entry_address
        .ok_or_else(|| EmuError::Image("the image has no entry point".into()))?;

    let mut machine = Machine::open()?;
    machine.host = host;

    // The image, with its rebases and binds already applied to `memory`.
    let image_size = round_up(image.memory.len() as u64);
    machine.map(image.load_base, image_size)?;
    machine.write_mem(image.load_base, &image.memory)?;
    machine.map(HEAP_BASE, HEAP_SIZE)?;
    for framework in frameworks {
        let size = round_up(framework.memory.len() as u64);
        machine.map(framework.load_base, size)?;
        machine.write_mem(framework.load_base, &framework.memory)?;
    }
    machine.prepare_runtime(image)?;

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
    let report = report_after(&mut machine, err);
    Ok((Session { machine, limits }, report))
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
        let words: [u32; 5] = [
            0xaa1e_03e9,
            0x5800_0090,
            0xd63f_0200,
            0xaa09_03fe,
            0xd65f_03c0,
        ];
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

            sections: Vec::new(),
            bind_slots: Vec::new(),
        }
    }

    /// Calls `swift_allocObject(0x1234, 32, 0)` through a stub and returns.
    fn swift_alloc_program() -> Vec<u8> {
        let words: [u32; 8] = [
            0xaa1e_03e9, // mov x9, x30
            0xd282_4680, // mov x0, #0x1234 (metadata)
            0xd280_0401, // mov x1, #32 (size)
            0xd280_0002, // mov x2, #0 (alignment mask)
            0x5800_0090, // ldr x16, stub
            0xd63f_0200, // blr x16
            0xaa09_03fe, // mov x30, x9
            0xd65f_03c0, // ret
        ];
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend_from_slice(&STUB.to_le_bytes());
        bytes
    }

    #[test]
    fn swift_alloc_object_writes_a_header_in_the_heap() {
        let mut image = image();
        let code = swift_alloc_program();
        image.memory[..code.len()].copy_from_slice(&code);
        image.stubs[0].symbol = "_swift_allocObject".into();
        let mut host = HashMap::new();
        crate::swift::register(&mut host);

        let (session, report) = start(&image, &image.stubs, host, Limits::default()).unwrap();
        assert_eq!(report.stop, Stop::Returned);
        let object = report.return_value;
        assert!((HEAP_BASE..HEAP_BASE + HEAP_SIZE).contains(&object));
        assert_eq!(session.machine.read_u64(object).unwrap(), 0x1234);
        assert_eq!(session.machine.read_u64(object + 8).unwrap(), 1);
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

            sections: Vec::new(),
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

/// Runs the image from its entry point and returns the report, discarding the session.
pub fn run(
    image: &LoadedImage,
    stubs: &[ImportStub],
    host: HashMap<&'static str, HostFn>,
    limits: Limits,
) -> Result<RunReport, EmuError> {
    start(image, stubs, host, limits).map(|(_, report)| report)
}

/// Builds the report for the end of a run or an action.
fn report_after(machine: &mut Machine, err: sys::uc_err) -> RunReport {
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
    RunReport {
        stop,
        host_calls: std::mem::take(&mut machine.host_calls),
        final_pc,
        return_value: machine.reg(sys::REG_X0).unwrap_or(0),
        messages: std::mem::take(&mut machine.messages),
        screen: machine.screen(),
    }
}

/// A launched app that stays alive, so the window can send it taps.
pub struct Session {
    machine: Box<Machine>,
    limits: Limits,
}

impl Session {
    /// Sets the text the window typed into a text field.
    pub fn set_text(&mut self, field: u64, text: &str) {
        self.machine.view_texts.insert(field, text.to_string());
    }

    /// The app's current screen.
    pub fn screen(&self) -> Option<ScreenNode> {
        self.machine.screen()
    }

    /// Performs the action the app wired to a control with addTarget:action:, as a tap would.
    /// A control with no action does nothing. Returns what the action sent.
    pub fn tap(&mut self, control: u64) -> Result<RunReport, EmuError> {
        let machine = &mut self.machine;
        let Some((target, selector)) = machine.button_actions.get(&control).copied() else {
            return Ok(RunReport {
                stop: Stop::Returned,
                host_calls: Vec::new(),
                final_pc: 0,
                return_value: 0,
                messages: Vec::new(),
                screen: machine.screen(),
            });
        };
        let name = machine.read_cstring(selector)?;
        let (class, class_method) = if machine.runtime.class_name(target).is_some() {
            (target, true)
        } else {
            let class = machine.runtime.instance_class(target).ok_or_else(|| {
                EmuError::Unsupported("the control's target is not an object the app created".into())
            })?;
            (class, false)
        };
        let implementation = machine
            .runtime
            .method(class, &name, class_method)
            .ok_or_else(|| EmuError::Unsupported(format!("the app does not implement {name}")))?;

        machine.stop = None;
        machine.set_reg(sys::REG_X0, target)?;
        machine.set_reg(sys::REG_X0 + 1, selector)?;
        machine.set_reg(sys::REG_X30, EXIT_ADDRESS)?;
        // SAFETY: the engine, its memory, and its hooks are the ones the launch set up.
        let err = unsafe {
            sys::uc_emu_start(
                machine.uc,
                implementation,
                EXIT_ADDRESS,
                self.limits.timeout_us,
                self.limits.max_instructions,
            )
        };
        Ok(report_after(machine, err))
    }
}
