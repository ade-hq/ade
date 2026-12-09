use std::net::Ipv4Addr;

use crate::PlatformError;

/// The machine's own IPv4 addresses that can face a home network (platform.md 16). The core
/// decides which of them it may listen on; this layer only knows how the OS names interfaces.
pub trait NetworkSource: Send + Sync {
    /// Addresses of interfaces that are up and running, without loopback, point-to-point links
    /// (VPN tunnels) and the bridges container and VM managers create for themselves.
    fn lan_candidates(&self) -> Result<Vec<InterfaceAddress>, PlatformError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub interface: String,
    pub address: Ipv4Addr,
}

/// Interface names that container and VM managers, and VPN clients, give their own links. Their
/// addresses are private too, but nobody on the home network reaches the machine through them.
pub const VIRTUAL_INTERFACE_PREFIXES: &[&str] = &[
    "docker",
    "br-",
    "virbr",
    "veth",
    "podman",
    "cni",
    "flannel",
    "cali",
    "vnet",
    "lxcbr",
    "lxdbr",
    "incusbr",
    "vboxnet",
    "vmnet",
    "tun",
    "tap",
    "wg",
    "tailscale",
    "zt",
    "utun",
    "bridge",
];

pub fn is_virtual_interface(name: &str) -> bool {
    VIRTUAL_INTERFACE_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

pub(crate) struct UnsupportedNetwork;

impl NetworkSource for UnsupportedNetwork {
    fn lan_candidates(&self) -> Result<Vec<InterfaceAddress>, PlatformError> {
        Err(PlatformError::unsupported("network addresses"))
    }
}
