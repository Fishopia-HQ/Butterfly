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
    host.insert("_objc_msgSend", Machine::objc_msg_send);
    host.insert("_objc_msgSendSuper2", Machine::objc_msg_send_super2);
    host.insert("_objc_getClass", |machine| {
        machine.objc_get_class(machine.arg(0)?)
    });
    host.insert("_objc_getRequiredClass", |machine| {
        let address = machine.objc_get_class(machine.arg(0)?)?;
        if address == 0 {
            return Err(EmuError::Unsupported(
                "required Objective-C class was not found".into(),
            ));
        }
        Ok(address)
    });
    host.insert("_objc_lookUpClass", |machine| {
        machine.objc_get_class(machine.arg(0)?)
    });
    host.insert("_objc_getMetaClass", |machine| {
        machine.objc_get_metaclass(machine.arg(0)?)
    });
    host.insert("_sel_getUid", |machine| {
        machine.objc_register_selector(machine.arg(0)?)
    });
    host.insert("_sel_registerName", |machine| {
        machine.objc_register_selector(machine.arg(0)?)
    });
    host.insert("_objc_retain", |machine| machine.arg(0));
    host.insert("_objc_retainAutoreleasedReturnValue", |machine| {
        machine.arg(0)
    });
    host.insert("_objc_autorelease", |machine| machine.arg(0));
    host.insert("_objc_release", |_: &mut Machine| Ok(0));
    host.insert(
        "_objc_setProperty_nonatomic",
        Machine::objc_set_property_nonatomic,
    );
    host.insert("_UIApplicationMain", ui_application_main);
    crate::swift::register(&mut host);
    host
}

/// `int UIApplicationMain(int argc, char **argv, NSString *principal, NSString *delegate)`.
/// Starts the delegate's launch callback in the emulated image.
fn ui_application_main(machine: &mut Machine) -> Result<u64, EmuError> {
    let delegate = machine.arg(3)?;
    let name = if delegate == 0 {
        "nil".to_string()
    } else {
        machine.read_cfstring(delegate)?
    };
    machine.start_application(&name)
}
