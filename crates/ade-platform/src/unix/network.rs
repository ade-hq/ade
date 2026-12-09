//! The machine's IPv4 interface addresses through `getifaddrs(3)`, which Linux and macOS share.

use std::ffi::CStr;
use std::io;
use std::net::Ipv4Addr;

use crate::{InterfaceAddress, NetworkSource, PlatformError, is_virtual_interface};

pub(crate) struct UnixNetwork;

impl NetworkSource for UnixNetwork {
    fn lan_candidates(&self) -> Result<Vec<InterfaceAddress>, PlatformError> {
        let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs writes a list head we free below with freeifaddrs.
        if unsafe { libc::getifaddrs(&mut first) } != 0 {
            return Err(PlatformError::io(
                "list network interfaces",
                io::Error::last_os_error(),
            ));
        }
        let mut found = Vec::new();
        let mut entry = first;
        while !entry.is_null() {
            // SAFETY: every node of the list stays valid until freeifaddrs.
            let current = unsafe { &*entry };
            entry = current.ifa_next;
            let flags = current.ifa_flags as libc::c_int;
            let wanted = flags & libc::IFF_UP != 0
                && flags & libc::IFF_RUNNING != 0
                && flags & libc::IFF_LOOPBACK == 0
                && flags & libc::IFF_POINTOPOINT == 0;
            if !wanted || current.ifa_addr.is_null() || current.ifa_name.is_null() {
                continue;
            }
            // SAFETY: ifa_addr is non-null and its family says which sockaddr it holds.
            if libc::c_int::from(unsafe { (*current.ifa_addr).sa_family }) != libc::AF_INET {
                continue;
            }
            // SAFETY: an AF_INET address is a sockaddr_in.
            let address = unsafe { &*(current.ifa_addr as *const libc::sockaddr_in) };
            // SAFETY: ifa_name is a NUL-terminated string owned by the list.
            let name = unsafe { CStr::from_ptr(current.ifa_name) };
            let Ok(name) = name.to_str() else {
                continue;
            };
            if is_virtual_interface(name) {
                continue;
            }
            found.push(InterfaceAddress {
                interface: name.to_owned(),
                address: Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)),
            });
        }
        // SAFETY: the head came from getifaddrs and is freed once.
        unsafe { libc::freeifaddrs(first) };
        Ok(found)
    }
}
