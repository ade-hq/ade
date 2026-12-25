//! Windows: the display adapters on the PCI bus that Plug and Play has present, read from the
//! registry (local-engines.md 2.2, ADE-26). Adapter LUIDs change at every boot, so the id comes from
//! the PCI location instead.

use super::{GpuBackend, GpuDevice};

const AMD_VENDOR: u16 = 0x1002;
const NVIDIA_VENDOR: u16 = 0x10de;
const INTEL_VENDOR: u16 = 0x8086;

/// The highest device number on a PCI bus.
const LAST_DEVICE: u8 = 0x1f;
/// The highest function number of a PCI device.
const LAST_FUNCTION: u8 = 7;

/// The values the registry keeps for one display adapter.
struct AdapterValues {
    /// The hardware key under `Enum\PCI`, such as `VEN_1002&DEV_744C&SUBSYS_0E3B1002&REV_C8`.
    hardware: String,
    /// `LocationInformation`, such as `PCI bus 3, device 0, function 0`.
    location: String,
    /// `DriverDesc` of the driver key.
    driver_description: Option<String>,
    /// `DeviceDesc` of the device key, such as `@oem12.inf,%amd744c.1%;AMD Radeon RX 7900 XTX`.
    device_description: Option<String>,
    /// `HardwareInformation.qwMemorySize`, or else `HardwareInformation.MemorySize`, as stored.
    memory: Option<Vec<u8>>,
}

/// The device of an adapter, or `None` without a location or with a vendor no engine runs on.
fn adapter_device(values: AdapterValues) -> Option<GpuDevice> {
    let id = location_id(&values.location)?;
    let backends = vendor_backends(hardware_vendor(&values.hardware)?)?;
    let name = values
        .driver_description
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            let description = values.device_description?;
            let name = description_name(&description);
            (!name.is_empty()).then(|| name.to_owned())
        })
        .unwrap_or(values.hardware);
    Some(GpuDevice {
        id,
        backends,
        name,
        total_bytes: values
            .memory
            .as_deref()
            .and_then(memory_bytes)
            .filter(|bytes| *bytes > 0),
        available_bytes: None,
        unified: false,
    })
}

/// The compute stacks of a vendor's cards on Windows (local-engines.md 3: Strata runs `hip` on
/// AMD and `cuda13` on NVIDIA), or `None` for a vendor whose adapter no engine runs on, such as
/// the display of a virtual machine or a server's management controller.
fn vendor_backends(vendor: u16) -> Option<Vec<GpuBackend>> {
    match vendor {
        AMD_VENDOR => Some(vec![GpuBackend::Hip, GpuBackend::Vulkan]),
        NVIDIA_VENDOR => Some(vec![GpuBackend::Cuda13, GpuBackend::Vulkan]),
        INTEL_VENDOR => Some(vec![GpuBackend::Vulkan]),
        _ => None,
    }
}

/// The id of `PCI bus 3, device 0, function 0`. Windows translates the words of this text, so only
/// its three numbers count, in this order. It names no PCI domain, so the domain is `0`.
fn location_id(location: &str) -> Option<String> {
    let mut numbers = location
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let bus: u8 = numbers.next()?.parse().ok()?;
    let device: u8 = numbers.next()?.parse().ok()?;
    let function: u8 = numbers.next()?.parse().ok()?;
    if numbers.next().is_some() || device > LAST_DEVICE || function > LAST_FUNCTION {
        return None;
    }
    // The form of the Linux id (local-engines.md 2.2), so one card has one id on both systems.
    Some(format!("pci:0000:{bus:02x}:{device:02x}.{function:x}"))
}

/// The vendor of `VEN_1002&DEV_744C&…`.
fn hardware_vendor(hardware: &str) -> Option<u16> {
    let start = hardware.to_ascii_uppercase().find("VEN_")? + "VEN_".len();
    let digits = hardware.get(start..start + 4)?;
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

/// The text after the last `;` of an indirect description, or the whole text.
fn description_name(description: &str) -> &str {
    description
        .rsplit_once(';')
        .map_or(description, |(_, name)| name)
        .trim()
}

/// A memory size as the registry stores it: a QWORD, a DWORD, or four or eight little-endian
/// bytes of a binary value.
fn memory_bytes(stored: &[u8]) -> Option<u64> {
    match *stored {
        [a, b, c, d] => Some(u64::from(u32::from_le_bytes([a, b, c, d]))),
        [a, b, c, d, e, f, g, h] => Some(u64::from_le_bytes([a, b, c, d, e, f, g, h])),
        _ => None,
    }
}

/// Blocking: a walk of the PCI devices in the registry.
#[cfg(windows)]
pub(super) fn gpu_devices() -> Vec<GpuDevice> {
    registry::display_adapters()
        .into_iter()
        .filter_map(adapter_device)
        .collect()
}

#[cfg(windows)]
mod registry {
    use std::ffi::{OsStr, OsString, c_void};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
        RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    use super::AdapterValues;

    const PCI_DEVICES: &str = r"SYSTEM\CurrentControlSet\Enum\PCI";
    const DRIVER_KEYS: &str = r"SYSTEM\CurrentControlSet\Control\Class";
    /// The device setup class of display adapters.
    const DISPLAY_CLASS: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
    /// A registry key name has at most 255 characters.
    const KEY_NAME_UNITS: usize = 256;
    /// Longer text values are not adapter names or locations.
    const TEXT_UNITS: usize = 1024;
    /// The memory size of the adapter as a QWORD, which reaches past 4 GiB.
    const QWORD_MEMORY: &str = "HardwareInformation.qwMemorySize";
    /// The older memory size, a DWORD or four bytes, which stops at 4 GiB.
    const DWORD_MEMORY: &str = "HardwareInformation.MemorySize";

    /// The present display adapters, in the order of their keys.
    pub(super) fn display_adapters() -> Vec<AdapterValues> {
        let mut adapters = Vec::new();
        for hardware in subkeys(PCI_DEVICES) {
            let hardware_key = format!(r"{PCI_DEVICES}\{hardware}");
            for instance in subkeys(&hardware_key) {
                let key = format!(r"{hardware_key}\{instance}");
                let display = text(&key, "ClassGUID")
                    .is_some_and(|class| class.eq_ignore_ascii_case(DISPLAY_CLASS));
                // Plug and Play keeps the volatile `Control` key only while the device is
                // present; a removed card keeps the rest of its keys.
                if !display || !key_exists(&format!(r"{key}\Control")) {
                    continue;
                }
                let Some(location) = text(&key, "LocationInformation") else {
                    continue;
                };
                let driver_name = text(&key, "Driver");
                let driver = driver_name.map(|name| format!(r"{DRIVER_KEYS}\{name}"));
                let driver = driver.as_deref();
                adapters.push(AdapterValues {
                    hardware: hardware.clone(),
                    location,
                    driver_description: driver.and_then(|driver| text(driver, "DriverDesc")),
                    device_description: text(&key, "DeviceDesc"),
                    memory: driver.and_then(memory),
                });
            }
        }
        adapters
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain([0]).collect()
    }

    fn open(key: &str) -> Result<HKEY, u32> {
        let name = wide(key);
        let root = HKEY_LOCAL_MACHINE;
        let mut handle: HKEY = ptr::null_mut();
        // SAFETY: the name is NUL terminated and the handle is written only on success.
        let status = unsafe { RegOpenKeyExW(root, name.as_ptr(), 0, KEY_READ, &mut handle) };
        if status == ERROR_SUCCESS {
            Ok(handle)
        } else {
            Err(status)
        }
    }

    fn close(handle: HKEY) {
        // SAFETY: the handle came from a successful RegOpenKeyExW and is closed once.
        unsafe { RegCloseKey(handle) };
    }

    /// A key that exists, even one this user may not open.
    fn key_exists(key: &str) -> bool {
        match open(key) {
            Ok(handle) => {
                close(handle);
                true
            }
            Err(status) => status != ERROR_FILE_NOT_FOUND,
        }
    }

    fn subkeys(key: &str) -> Vec<String> {
        let Ok(handle) = open(key) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_UNITS];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            // SAFETY: the handle is open, and length is the number of UTF-16 units the buffer
            // holds; the optional out parameters are null.
            let status = unsafe {
                RegEnumKeyExW(
                    handle,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let units = buffer.get(..length as usize).unwrap_or_default();
            names.push(OsString::from_wide(units).to_string_lossy().into_owned());
        }
        close(handle);
        names
    }

    /// A value read into `buffer`, with the number of bytes written.
    fn value(key: &str, name: &str, flags: u32, buffer: &mut [u8]) -> Option<usize> {
        let (key, name) = (wide(key), wide(name));
        let mut size = buffer.len() as u32;
        // SAFETY: both names are NUL terminated and size is the writable byte count of buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(size as usize)
    }

    fn text(key: &str, name: &str) -> Option<String> {
        let mut buffer = vec![0u8; TEXT_UNITS * size_of::<u16>()];
        let size = value(key, name, RRF_RT_REG_SZ, &mut buffer)?;
        let units: Vec<u16> = buffer
            .get(..size)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(OsString::from_wide(&units).to_string_lossy().into_owned())
    }

    fn memory(driver: &str) -> Option<Vec<u8>> {
        let mut buffer = [0u8; 8];
        let read = |name: &str, flags: u32, buffer: &mut [u8; 8]| {
            let size = value(driver, name, flags, buffer)?;
            buffer.get(..size).map(<[u8]>::to_vec)
        };
        if let Some(stored) = read(QWORD_MEMORY, RRF_RT_REG_QWORD, &mut buffer) {
            return Some(stored);
        }
        let flags = RRF_RT_REG_DWORD | RRF_RT_REG_BINARY;
        read(DWORD_MEMORY, flags, &mut buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(hardware: &str, location: &str, memory: &[u8]) -> AdapterValues {
        AdapterValues {
            hardware: hardware.to_owned(),
            location: location.to_owned(),
            driver_description: None,
            device_description: Some("@oem1.inf,%amd744c%;AMD Radeon RX 7900 XTX".to_owned()),
            memory: Some(memory.to_vec()),
        }
    }

    const AMD: &str = "VEN_1002&DEV_744C&SUBSYS_0E3B1002&REV_C8";
    const FIRST_SLOT: &str = "PCI bus 3, device 0, function 0";
    const GIB_24: [u8; 8] = 0x6_0000_0000_u64.to_le_bytes();

    #[test]
    fn an_amd_adapter_takes_its_id_from_the_location_and_its_name_from_the_description() {
        let device = adapter_device(adapter(AMD, FIRST_SLOT, &GIB_24));
        assert_eq!(
            device,
            Some(GpuDevice {
                id: "pci:0000:03:00.0".to_owned(),
                backends: vec![GpuBackend::Hip, GpuBackend::Vulkan],
                name: "AMD Radeon RX 7900 XTX".to_owned(),
                total_bytes: Some(24 << 30),
                available_bytes: None,
                unified: false,
            })
        );
    }

    #[test]
    fn a_translated_location_gives_the_same_id_and_a_wrong_one_none() {
        let location = "PCI-Bus 10, Gerät 31, Funktion 7";
        assert_eq!(location_id(location).as_deref(), Some("pci:0000:0a:1f.7"));
        assert_eq!(location_id("PCI bus 3, device 0"), None);
        assert_eq!(location_id("PCI bus 3, device 32, function 0"), None);
        assert_eq!(location_id("PCI bus 3, device 0, function 8"), None);
        assert_eq!(location_id("PCI bus 256, device 0, function 0"), None);
        assert_eq!(location_id("PCI bus 3, device 0, function 0, 1"), None);
    }

    #[test]
    fn two_cards_of_one_model_keep_apart_by_slot() {
        let second = "PCI bus 67, device 0, function 0";
        let first = adapter_device(adapter(AMD, FIRST_SLOT, &GIB_24)).unwrap();
        let other = adapter_device(adapter(AMD, second, &GIB_24)).unwrap();
        assert_eq!(first.name, other.name);
        assert_eq!(other.id, "pci:0000:43:00.0");
    }

    #[test]
    fn the_driver_name_comes_first_and_the_memory_reads_in_both_stored_sizes() {
        let mut values = adapter(
            "ven_10de&dev_2684&subsys_16f310de&rev_a1",
            "PCI bus 1, device 0, function 0",
            &0x2000_0000_u32.to_le_bytes(),
        );
        values.driver_description = Some(" NVIDIA GeForce RTX 4090 ".to_owned());
        let device = adapter_device(values).unwrap();
        assert_eq!(device.name, "NVIDIA GeForce RTX 4090");
        assert_eq!(device.backends, [GpuBackend::Cuda13, GpuBackend::Vulkan]);
        assert_eq!(device.total_bytes, Some(512 << 20));
        let intel = "VEN_8086&DEV_A780&SUBSYS_7D981462&REV_04";
        let intel = adapter_device(adapter(intel, "PCI bus 0, device 2, function 0", &[])).unwrap();
        assert_eq!(intel.backends, [GpuBackend::Vulkan]);
        assert_eq!(intel.id, "pci:0000:00:02.0");
    }

    #[test]
    fn an_adapter_without_a_memory_reading_lists_with_none() {
        for stored in [&[][..], &[0; 8], &[1, 2, 3]] {
            let device = adapter_device(adapter(AMD, FIRST_SLOT, stored)).unwrap();
            assert_eq!(device.total_bytes, None);
        }
        let mut unread = adapter(AMD, FIRST_SLOT, &[]);
        unread.memory = None;
        assert_eq!(adapter_device(unread).unwrap().total_bytes, None);
    }

    #[test]
    fn an_adapter_without_a_location_or_of_another_vendor_is_left_out() {
        assert_eq!(adapter_device(adapter(AMD, "on the board", &GIB_24)), None);
        assert_eq!(
            adapter_device(adapter("DEV_744C", FIRST_SLOT, &GIB_24)),
            None
        );
        let virtual_display = "VEN_1414&DEV_008E&SUBSYS_00000000&REV_00";
        assert_eq!(
            adapter_device(adapter(virtual_display, FIRST_SLOT, &GIB_24)),
            None
        );
        let mut nameless = adapter(AMD, FIRST_SLOT, &GIB_24);
        nameless.device_description = None;
        assert_eq!(adapter_device(nameless).unwrap().name, AMD);
    }
}
