//! Windows: the display adapters on the PCI bus that Plug and Play has present, read from the
//! registry, with their PCI location from Plug and Play (local-engines.md 2.2, ADE-26). Adapter
//! LUIDs change at every boot, so the id comes from the PCI location instead.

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
    /// `DEVPKEY_Device_BusNumber` and `DEVPKEY_Device_Address` from Plug and Play, numbers that
    /// are never translated [cm-property].
    bus_and_address: Option<(u32, u32)>,
    /// `LocationInformation` as stored, for an adapter Plug and Play gives no numbers for.
    location: Option<String>,
    /// `DriverDesc` of the driver key.
    driver_description: Option<String>,
    /// `DeviceDesc` of the device key, such as `@oem12.inf,%amd744c.1%;AMD Radeon RX 7900 XTX`.
    device_description: Option<String>,
    /// `HardwareInformation.qwMemorySize` as stored.
    memory: Option<Vec<u8>>,
}

/// The device of an adapter, or `None` without a location or with a vendor no engine runs on.
fn adapter_device(values: AdapterValues) -> Option<GpuDevice> {
    // The stored location still names the card when Plug and Play gives no numbers or ones that
    // are no PCI address.
    let id = values
        .bus_and_address
        .map(|(bus, address)| address_id(bus, address))
        .unwrap_or_else(|| location_id(values.location.as_deref()?))?;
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

/// The id of Plug and Play's bus number and address; a PCI address holds the device in its high
/// word and the function in its low word [cm-property].
fn address_id(bus: u32, address: u32) -> Option<String> {
    pci_id(
        u8::try_from(bus).ok()?,
        u8::try_from(address >> 16).ok()?,
        u8::try_from(address & 0xffff).ok()?,
    )
}

/// The id of a stored `LocationInformation`. The registry usually keeps an indirect text with the
/// numbers in its last parentheses, `@System32\drivers\pci.sys,#65536;PCI bus %1, device %2,
/// function %3;(3,0,0)`, and otherwise the finished text, `PCI bus 3, device 0, function 0`, whose
/// words Windows translates; either way only the three numbers count, in this order.
fn location_id(location: &str) -> Option<String> {
    let location = location.trim();
    let numbers = match location
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
    {
        Some((_, numbers)) => numbers,
        None if location.starts_with('@') => return None,
        None => location,
    };
    let mut numbers = numbers
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let bus: u8 = numbers.next()?.parse().ok()?;
    let device: u8 = numbers.next()?.parse().ok()?;
    let function: u8 = numbers.next()?.parse().ok()?;
    if numbers.next().is_some() {
        return None;
    }
    pci_id(bus, device, function)
}

/// The id of a card in a PCI slot. Windows names no PCI domain here, so the domain is `0`, in the
/// form of the Linux id (local-engines.md 2.2): one card has one id on both systems.
fn pci_id(bus: u8, device: u8, function: u8) -> Option<String> {
    (device <= LAST_DEVICE && function <= LAST_FUNCTION)
        .then(|| format!("pci:0000:{bus:02x}:{device:02x}.{function:x}"))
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

/// The memory size as the registry stores `HardwareInformation.qwMemorySize`, eight
/// little-endian bytes. The older 32-bit `HardwareInformation.MemorySize` is never read: it is
/// wrong for a card past 4 GiB, and nothing tells a wrong value from a right one.
fn memory_bytes(stored: &[u8]) -> Option<u64> {
    if let Ok(bytes) = <[u8; 4]>::try_from(stored) {
        return Some(u64::from(u32::from_le_bytes(bytes)));
    }
    let bytes: [u8; 8] = stored.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

// Sources read on 2026-12-25:
// [cm-property] https://learn.microsoft.com/en-us/windows-hardware/drivers/install/devpkey-device-address
// and https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw

/// Blocking: a walk of the PCI devices in the registry, and a Plug and Play query for each display
/// adapter.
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
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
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
                let driver_name = text(&key, "Driver");
                let driver = driver_name.map(|name| format!(r"{DRIVER_KEYS}\{name}"));
                let driver = driver.as_deref();
                adapters.push(AdapterValues {
                    bus_and_address: super::plug_and_play::bus_and_address(&format!(
                        r"PCI\{hardware}\{instance}"
                    )),
                    location: text(&key, "LocationInformation"),
                    hardware: hardware.clone(),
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
        let size = value(driver, QWORD_MEMORY, RRF_RT_REG_QWORD, &mut buffer)?;
        buffer.get(..size).map(<[u8]>::to_vec)
    }
}

/// The PCI location of a device that Plug and Play has present.
#[cfg(windows)]
mod plug_and_play {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_Address, DEVPKEY_Device_BusNumber, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;

    /// The bus number and address of the device `instance` (`PCI\VEN_…\…`), or `None` when it is
    /// not present or Plug and Play gives no numbers.
    pub(super) fn bus_and_address(instance: &str) -> Option<(u32, u32)> {
        let instance: Vec<u16> = OsStr::new(instance).encode_wide().chain([0]).collect();
        let mut node = 0u32;
        // SAFETY: the instance id is NUL terminated and the node is written only on success.
        let status =
            unsafe { CM_Locate_DevNodeW(&mut node, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        if status != CR_SUCCESS {
            return None;
        }
        Some((
            number(node, &DEVPKEY_Device_BusNumber)?,
            number(node, &DEVPKEY_Device_Address)?,
        ))
    }

    fn number(node: u32, key: &DEVPROPKEY) -> Option<u32> {
        let mut kind: DEVPROPTYPE = 0;
        let mut value = [0u8; 4];
        let mut size = value.len() as u32;
        // SAFETY: the node came from CM_Locate_DevNodeW, and size is the writable byte count of
        // value.
        let status = unsafe {
            CM_Get_DevNode_PropertyW(node, key, &mut kind, value.as_mut_ptr(), &mut size, 0)
        };
        (status == CR_SUCCESS && kind == DEVPROP_TYPE_UINT32 && size == 4)
            .then(|| u32::from_le_bytes(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(hardware: &str, location: &str, memory: &[u8]) -> AdapterValues {
        AdapterValues {
            hardware: hardware.to_owned(),
            bus_and_address: None,
            location: Some(location.to_owned()),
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

    /// `LocationInformation` as the registry stores it for the card on bus 3.
    const STORED_LOCATION: &str =
        r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3;(3,0,0)";

    #[test]
    fn the_stored_indirect_location_gives_the_numbers_of_its_last_parentheses() {
        let device = adapter_device(adapter(AMD, STORED_LOCATION, &GIB_24)).unwrap();
        assert_eq!(device.id, "pci:0000:03:00.0");
        let moved =
            r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3;(67,31,7)";
        assert_eq!(location_id(moved).as_deref(), Some("pci:0000:43:1f.7"));
        let unfilled = r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3";
        assert_eq!(location_id(unfilled), None);
        assert_eq!(location_id(r"@pci.sys,#65536;PCI bus %1;(3,0)"), None);
    }

    #[test]
    fn plug_and_play_numbers_give_the_id_before_any_text() {
        let mut values = adapter(AMD, STORED_LOCATION, &GIB_24);
        // Bus 0x43, device 0 in the high word, function 1 in the low word.
        values.bus_and_address = Some((0x43, 0x0000_0001));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:43:00.1");
        let mut values = adapter(AMD, "", &GIB_24);
        values.location = None;
        values.bus_and_address = Some((3, 0x001f_0007));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:03:1f.7");
        // Numbers that are no PCI address leave the stored location to name the card.
        let mut values = adapter(AMD, STORED_LOCATION, &GIB_24);
        values.bus_and_address = Some((256, 0));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:03:00.0");
        assert_eq!(address_id(256, 0), None);
        assert_eq!(address_id(3, 0x0020_0000), None);
        assert_eq!(address_id(3, 0x0000_0008), None);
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
    fn the_driver_name_comes_first_and_nvidia_and_intel_take_their_backends() {
        let mut values = adapter(
            "ven_10de&dev_2684&subsys_16f310de&rev_a1",
            "PCI bus 1, device 0, function 0",
            &GIB_24,
        );
        values.driver_description = Some(" NVIDIA GeForce RTX 4090 ".to_owned());
        let device = adapter_device(values).unwrap();
        assert_eq!(device.name, "NVIDIA GeForce RTX 4090");
        assert_eq!(device.backends, [GpuBackend::Cuda13, GpuBackend::Vulkan]);
        assert_eq!(device.total_bytes, Some(24 << 30));
        let intel = "VEN_8086&DEV_A780&SUBSYS_7D981462&REV_04";
        let intel = adapter_device(adapter(intel, "PCI bus 0, device 2, function 0", &[])).unwrap();
        assert_eq!(intel.backends, [GpuBackend::Vulkan]);
        assert_eq!(intel.id, "pci:0000:00:02.0");
    }

    #[test]
    fn an_adapter_without_a_memory_reading_lists_with_none() {
        // Four bytes are the 32-bit size, which is never read.
        let four = 0x2000_0000_u32.to_le_bytes();
        for stored in [&[][..], &[0; 8], &[1, 2, 3], &four] {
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
        let mut unlocated = adapter(AMD, "", &GIB_24);
        unlocated.location = None;
        assert_eq!(adapter_device(unlocated), None);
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
