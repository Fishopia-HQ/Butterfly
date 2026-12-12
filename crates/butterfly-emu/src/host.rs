//! Host implementations of imported functions.
//!
//! Each entry maps an import name to Rust code. The function reads its arguments from
//! the emulated registers (x0 to x7) and returns the value for x0. Add entries here as
//! the app reaches them; `butterfly ipa run` reports the next missing one.

use crate::{EmuError, HostFn, Machine};
use std::collections::HashMap;

/// Host functions available to every run.
pub fn default_host() -> HashMap<&'static str, HostFn> {
    let mut host: HashMap<&'static str, HostFn> = HashMap::new();
    // Autorelease pools only matter once objects are reference counted. Until then a
    // non-null token is enough: the pool push returns it and the pop accepts it.
    host.insert("_objc_autoreleasePoolPush", |_: &mut Machine| Ok(1));
    host.insert("_objc_autoreleasePoolPop", |_: &mut Machine| Ok(0));
    host.insert("_UIApplicationMain", ui_application_main);
    host
}

/// `int UIApplicationMain(int argc, char **argv, NSString *principal, NSString *delegate)`.
/// Launching needs the Objective-C runtime to create the delegate and send it messages,
/// which is not implemented yet. This reads the delegate name so the stop says what the
/// app was about to start.
fn ui_application_main(machine: &mut Machine) -> Result<u64, EmuError> {
    let delegate = machine.arg(3)?;
    let name = if delegate == 0 {
        "nil".to_string()
    } else {
        machine.read_cfstring(delegate)?
    };
    Err(EmuError::Unsupported(format!(
        "UIApplicationMain would launch delegate {name}; the Objective-C runtime is not implemented yet"
    )))
}
