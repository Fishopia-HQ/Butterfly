use crate::EmuError;
use butterfly_macho::loader::LoadedImage;
use std::collections::HashMap;

const POINTER_SIZE: usize = 8;
const CLASS_DATA_OFFSET: u64 = 32;
const CLASS_NAME_OFFSET: u64 = 24;
const CLASS_METHODS_OFFSET: u64 = 32;
const CLASS_INSTANCE_SIZE_OFFSET: u64 = 8;

#[derive(Debug, Clone)]
pub(crate) struct ObjcClass {
    pub name: String,
    pub address: u64,
    pub metaclass: u64,
    pub superclass: u64,
    pub instance_size: usize,
    pub methods: HashMap<String, u64>,
    pub class_methods: HashMap<String, u64>,
}

#[derive(Debug, Default)]
pub(crate) struct Runtime {
    classes_by_address: HashMap<u64, ObjcClass>,
    classes_by_name: HashMap<String, u64>,
    instances: HashMap<u64, u64>,
    selectors: HashMap<String, u64>,
}

impl Runtime {
    pub fn from_image(
        image: &LoadedImage,
        external_classes: &[(String, u64)],
    ) -> Result<Self, EmuError> {
        let mut runtime = Self::default();
        for (name, address) in external_classes {
            runtime.insert_class(ObjcClass {
                name: name.clone(),
                address: *address,
                metaclass: 0,
                superclass: 0,
                instance_size: 64,
                methods: HashMap::new(),
                class_methods: HashMap::new(),
            });
        }

        let Some(classlist) = image
            .sections
            .iter()
            .find(|section| section.name == "__objc_classlist")
        else {
            return Ok(runtime);
        };
        if classlist.size % POINTER_SIZE != 0 {
            return Err(EmuError::Image(
                "__objc_classlist size is not pointer-aligned".into(),
            ));
        }

        for offset in (0..classlist.size).step_by(POINTER_SIZE) {
            let class_address = image_u64(image, classlist.address + offset as u64)?;
            if class_address == 0 {
                continue;
            }
            let class = parse_class(image, class_address, &mut runtime.selectors)?;
            runtime.insert_class(class);
        }
        for (name, parent) in [
            ("UIResponder", "NSObject"),
            ("UIView", "UIResponder"),
            ("UIControl", "UIView"),
            ("UIButton", "UIControl"),
            ("UILabel", "UIView"),
            ("UIImageView", "UIView"),
            ("UITextField", "UIControl"),
            ("UIScrollView", "UIView"),
            ("UITableView", "UIScrollView"),
            ("UITableViewCell", "UIView"),
            ("UIViewController", "UIResponder"),
            ("UIWindow", "UIView"),
            ("UIApplication", "UIResponder"),
        ] {
            if let (Some(class), Some(superclass)) = (
                runtime.classes_by_name.get(name).copied(),
                runtime.classes_by_name.get(parent).copied(),
            ) {
                if let Some(record) = runtime.classes_by_address.get_mut(&class) {
                    if record.superclass == 0 {
                        record.superclass = superclass;
                    }
                }
            }
        }
        Ok(runtime)
    }

    fn insert_class(&mut self, class: ObjcClass) {
        self.classes_by_name
            .insert(class.name.clone(), class.address);
        self.classes_by_address.insert(class.address, class);
    }

    pub fn class_address(&self, name: &str) -> Option<u64> {
        self.classes_by_name.get(name).copied()
    }

    pub fn class_name(&self, address: u64) -> Option<&str> {
        self.classes_by_address
            .get(&address)
            .map(|class| class.name.as_str())
    }

    pub fn superclass(&self, address: u64) -> Option<u64> {
        self.classes_by_address
            .get(&address)
            .map(|class| class.superclass)
            .filter(|superclass| *superclass != 0)
    }

    pub fn metaclass(&self, address: u64) -> Option<u64> {
        self.classes_by_address
            .get(&address)
            .map(|class| class.metaclass)
            .filter(|metaclass| *metaclass != 0)
    }

    pub fn instance_class(&self, object: u64) -> Option<u64> {
        self.instances.get(&object).copied()
    }

    pub fn instance_size(&self, class_address: u64) -> usize {
        self.classes_by_address
            .get(&class_address)
            .map(|class| class.instance_size)
            .unwrap_or(64)
            .max(16)
    }

    pub fn add_instance(&mut self, object: u64, class_address: u64) {
        self.instances.insert(object, class_address);
    }

    pub fn selector_address(&self, name: &str) -> Option<u64> {
        self.selectors.get(name).copied()
    }

    pub fn method(&self, class_address: u64, selector: &str, class_method: bool) -> Option<u64> {
        let mut current = class_address;
        for _ in 0..64 {
            let class = self.classes_by_address.get(&current)?;
            let methods = if class_method {
                &class.class_methods
            } else {
                &class.methods
            };
            if let Some(implementation) = methods.get(selector) {
                return Some(*implementation);
            }
            if class.superclass == 0 || class.superclass == current {
                return None;
            }
            current = class.superclass;
        }
        None
    }

    pub fn is_subclass(&self, mut class_address: u64, target: u64) -> bool {
        for _ in 0..64 {
            if class_address == target {
                return true;
            }
            let Some(class) = self.classes_by_address.get(&class_address) else {
                return false;
            };
            if class.superclass == 0 || class.superclass == class_address {
                return false;
            }
            class_address = class.superclass;
        }
        false
    }
}

fn parse_class(
    image: &LoadedImage,
    address: u64,
    selectors: &mut HashMap<String, u64>,
) -> Result<ObjcClass, EmuError> {
    let superclass = image_u64(image, address + 8)?;
    let isa = image_u64(image, address)?;
    let data = image_u64(image, address + CLASS_DATA_OFFSET)? & !0x7;
    if data == 0 {
        return Err(EmuError::Image(
            "Objective-C class has no class_ro_t".into(),
        ));
    }
    let name_pointer = image_u64(image, data + CLASS_NAME_OFFSET)?;
    let name = image_cstring(image, name_pointer)?;
    let instance_size = image_u32(image, data + CLASS_INSTANCE_SIZE_OFFSET)? as usize;
    let methods = parse_methods(
        image,
        image_u64(image, data + CLASS_METHODS_OFFSET)?,
        selectors,
    )?;

    let class_data = image_u64(image, isa + CLASS_DATA_OFFSET)? & !0x7;
    let class_methods = if class_data == 0 {
        HashMap::new()
    } else {
        parse_methods(
            image,
            image_u64(image, class_data + CLASS_METHODS_OFFSET)?,
            selectors,
        )?
    };

    Ok(ObjcClass {
        name,
        address,
        metaclass: isa,
        superclass,
        instance_size,
        methods,
        class_methods,
    })
}

fn parse_methods(
    image: &LoadedImage,
    list_address: u64,
    selectors: &mut HashMap<String, u64>,
) -> Result<HashMap<String, u64>, EmuError> {
    /// Set in the list header when entries hold 32-bit offsets instead of pointers.
    const RELATIVE_METHODS: u32 = 0x8000_0000;
    if list_address == 0 {
        return Ok(HashMap::new());
    }
    let header = image_u32(image, list_address)?;
    let relative = header & RELATIVE_METHODS != 0;
    let entry_size = (header & 0x0000_fffc) as usize;
    let count = image_u32(image, list_address + 4)? as usize;
    let minimum = if relative { 12 } else { 3 * POINTER_SIZE };
    if entry_size < minimum || count > 100_000 {
        return Err(EmuError::Image(
            "Objective-C method list has invalid dimensions".into(),
        ));
    }
    let mut methods = HashMap::with_capacity(count);
    for index in 0..count {
        let entry = list_address
            .checked_add(8)
            .and_then(|base| base.checked_add((index * entry_size) as u64))
            .ok_or_else(|| EmuError::Image("method list address overflow".into()))?;
        let (name_target, implementation) = if relative {
            (relative_target(image, entry)?, relative_target(image, entry + 8)?)
        } else {
            (image_u64(image, entry)?, image_u64(image, entry + 16)?)
        };
        if name_target == 0 || implementation == 0 {
            continue;
        }
        let (name, name_pointer) = if relative {
            selector_from_reference(image, name_target)?
        } else {
            (image_cstring(image, name_target)?, name_target)
        };
        selectors.entry(name.clone()).or_insert(name_pointer);
        methods.insert(name, implementation);
    }
    Ok(methods)
}

/// Follows a 32-bit offset stored at `field`, relative to the field's own address.
fn relative_target(image: &LoadedImage, field: u64) -> Result<u64, EmuError> {
    let offset = image_u32(image, field)? as i32;
    Ok(field.wrapping_add_signed(i64::from(offset)))
}

/// A relative method name points at a C string, or at a selector reference that holds the
/// string's address. Returns the selector name and the address of its string.
fn selector_from_reference(image: &LoadedImage, target: u64) -> Result<(String, u64), EmuError> {
    if let Ok(name) = image_cstring(image, target) {
        if !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Ok((name, target));
        }
    }
    let string = image_u64(image, target)?;
    Ok((image_cstring(image, string)?, string))
}

fn image_slice(image: &LoadedImage, address: u64, size: usize) -> Result<&[u8], EmuError> {
    let offset = address
        .checked_sub(image.load_base)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| EmuError::Image("Objective-C metadata address precedes image".into()))?;
    let end = offset
        .checked_add(size)
        .ok_or_else(|| EmuError::Image("Objective-C metadata range overflow".into()))?;
    image
        .memory
        .get(offset..end)
        .ok_or_else(|| EmuError::Image("Objective-C metadata lies outside image".into()))
}

fn image_u32(image: &LoadedImage, address: u64) -> Result<u32, EmuError> {
    let bytes = image_slice(image, address, 4)?;
    Ok(u32::from_le_bytes(
        bytes.try_into().expect("four-byte range checked"),
    ))
}

fn image_u64(image: &LoadedImage, address: u64) -> Result<u64, EmuError> {
    let bytes = image_slice(image, address, 8)?;
    Ok(u64::from_le_bytes(
        bytes.try_into().expect("eight-byte range checked"),
    ))
}

fn image_cstring(image: &LoadedImage, address: u64) -> Result<String, EmuError> {
    let offset = address
        .checked_sub(image.load_base)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| EmuError::Image("Objective-C string precedes image".into()))?;
    let tail = image
        .memory
        .get(offset..)
        .ok_or_else(|| EmuError::Image("Objective-C string lies outside image".into()))?;
    let end = tail
        .iter()
        .take(4096)
        .position(|byte| *byte == 0)
        .ok_or_else(|| EmuError::Image("Objective-C string is not terminated".into()))?;
    std::str::from_utf8(&tail[..end])
        .map(str::to_owned)
        .map_err(|_| EmuError::Image("Objective-C string is not UTF-8".into()))
}
