//! The address of this computer in its Tailscale network.

use std::net::{IpAddr, Ipv4Addr};

/// One network interface, as the system describes it.
#[derive(Clone)]
struct Interface {
    is_up: bool,
    /// Its packets go to a program and not to a cable or a radio.
    is_tunnel: bool,
    addresses: Vec<IpAddr>,
}

/// The IPv4 address that Tailscale gave this computer, or several. Empty while it is off.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn own_tailscale() -> Vec<Ipv4Addr> {
    tailscale(&native::interfaces())
}

/// Tailscale gives a device one address in each of these two ranges, 100.64.0.0/10 and
/// fd7a:115c:a1e0::/48. Internet providers use the first range too, and a hostile Wi-Fi could hand
/// out both. So they count only together, and only on a tunnel.
fn tailscale(interfaces: &[Interface]) -> Vec<Ipv4Addr> {
    let mut found = Vec::new();
    for interface in interfaces {
        let mut own = Vec::new();
        let mut has_v6 = false;
        for address in &interface.addresses {
            match address {
                IpAddr::V4(address) if in_tailscale_range(*address) => own.push(*address),
                IpAddr::V6(address) => {
                    has_v6 |= matches!(address.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]);
                }
                IpAddr::V4(_) => {}
            }
        }
        if interface.is_up && interface.is_tunnel && has_v6 {
            found.append(&mut own);
        }
    }
    found
}

/// Whether Tailscale could have given this address to a device.
pub fn in_tailscale_range(address: Ipv4Addr) -> bool {
    matches!(address.octets(), [100, 64..=127, ..])
}

#[cfg(target_os = "macos")]
mod native {
    use super::Interface;
    use libc::{IFF_BROADCAST, IFF_POINTOPOINT, IFF_UP, ifaddrs, sockaddr_in, sockaddr_in6};
    use std::collections::BTreeMap;
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::ptr::null_mut;

    /// All interfaces, or none if the system does not list them.
    pub fn interfaces() -> Vec<Interface> {
        let mut list = null_mut();
        // SAFETY: The output is writable. After a success the list is ours until `freeifaddrs`.
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return Vec::new();
        }
        // There is one entry for each address, so the name brings them together.
        let mut interfaces = BTreeMap::new();
        let mut next = list;
        // SAFETY: Each entry of the list is valid, and the last one points to null.
        while let Some(entry) = unsafe { next.as_ref() } {
            next = entry.ifa_next;
            // SAFETY: Every entry has a terminated name, which lives as long as the list.
            let name = unsafe { CStr::from_ptr(entry.ifa_name) };
            let has = |flag: i32| entry.ifa_flags & flag as u32 != 0;
            let interface = interfaces.entry(name).or_insert_with(|| Interface {
                is_up: has(IFF_UP),
                is_tunnel: has(IFF_POINTOPOINT) && !has(IFF_BROADCAST),
                addresses: Vec::new(),
            });
            interface.addresses.extend(address(entry));
        }
        let interfaces = interfaces.into_values().collect();
        // SAFETY: The list is freed once, and nothing points into it any more.
        unsafe { libc::freeifaddrs(list) };
        interfaces
    }

    /// The IP address of an entry. Some entries have another kind of address, or none.
    fn address(entry: &ifaddrs) -> Option<IpAddr> {
        let address = entry.ifa_addr;
        // SAFETY: The address is null or valid, and its family says how it goes on. It may lie at
        // any place in the list, so it is copied without a rule for its alignment.
        unsafe {
            match i32::from(address.as_ref()?.sa_family) {
                libc::AF_INET => {
                    let address = address.cast::<sockaddr_in>().read_unaligned();
                    Some(Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()).into())
                }
                libc::AF_INET6 => {
                    let address = address.cast::<sockaddr_in6>().read_unaligned();
                    Some(Ipv6Addr::from(address.sin6_addr.s6_addr).into())
                }
                _ => None,
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::Interface;
    use std::ffi::c_void;
    use std::mem::offset_of;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::ptr::null_mut;

    const AF_UNSPEC: u32 = 0;
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;
    /// Leaves out the anycast, multicast and DNS addresses and the long names.
    const FLAGS: u32 = 0x02 | 0x04 | 0x08 | 0x20;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    /// IF_TYPE_PROP_VIRTUAL. The driver of Tailscale, Wintun, gives its adapter this type.
    const TUNNEL: u32 = 53;
    /// IfOperStatusUp
    const UP: i32 = 1;

    /// The beginning of IP_ADAPTER_ADDRESSES_LH.
    #[repr(C)]
    struct Adapter {
        length_and_index: u64,
        next: *const Adapter,
        name: *const u8,
        unicast: *const Unicast,
        others: [*const c_void; 6],
        hardware_address: [u8; 8],
        hardware_address_length: u32,
        flags: u32,
        mtu: u32,
        kind: u32,
        status: i32,
    }

    /// The beginning of IP_ADAPTER_UNICAST_ADDRESS_LH.
    #[repr(C)]
    struct Unicast {
        length_and_flags: u64,
        next: *const Unicast,
        /// A SOCKADDR_IN or a SOCKADDR_IN6. Both begin with their family.
        address: *const u8,
        address_length: i32,
    }

    // The Windows CI SDK check verifies this layout.
    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(offset_of!(Adapter, next) == 8);
        assert!(offset_of!(Adapter, unicast) == 24);
        assert!(offset_of!(Adapter, kind) == 100);
        assert!(offset_of!(Adapter, status) == 104);
        assert!(offset_of!(Unicast, next) == 8);
        assert!(offset_of!(Unicast, address) == 16);
        assert!(offset_of!(Unicast, address_length) == 24);
    };

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetAdaptersAddresses(
            family: u32,
            flags: u32,
            reserved: *mut c_void,
            adapters: *mut c_void,
            size: *mut u32,
        ) -> u32;
    }

    /// All interfaces, or none if the system does not list them.
    pub fn interfaces() -> Vec<Interface> {
        // Microsoft recommends to begin with 15 KB. The list can grow between two calls.
        let mut size = 15 * 1024;
        for _ in 0..3 {
            let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
            let adapters = buffer.as_mut_ptr();
            // SAFETY: The buffer is writable for the size given and aligned for every record.
            let status = unsafe {
                GetAdaptersAddresses(AF_UNSPEC, FLAGS, null_mut(), adapters.cast(), &mut size)
            };
            match status {
                // SAFETY: The call succeeded, so the list is complete. The buffer is still there.
                0 => return unsafe { read(adapters.cast()) },
                ERROR_BUFFER_OVERFLOW => {}
                _ => break,
            }
        }
        Vec::new()
    }

    /// SAFETY: `next` must be null or the first record of a list that `GetAdaptersAddresses` wrote.
    unsafe fn read(mut next: *const Adapter) -> Vec<Interface> {
        let mut interfaces = Vec::new();
        // SAFETY: Each record of both lists is valid, and the last one points to null.
        while let Some(adapter) = unsafe { next.as_ref() } {
            next = adapter.next;
            let mut addresses = Vec::new();
            let mut next = adapter.unicast;
            while let Some(entry) = unsafe { next.as_ref() } {
                next = entry.next;
                addresses.extend(unsafe { address(entry) });
            }
            interfaces.push(Interface {
                is_up: adapter.status == UP,
                is_tunnel: adapter.kind == TUNNEL,
                addresses,
            });
        }
        interfaces
    }

    /// SAFETY: The entry must be one that `GetAdaptersAddresses` wrote.
    unsafe fn address(entry: &Unicast) -> Option<IpAddr> {
        let (address, length) = (entry.address, entry.address_length);
        // SAFETY: The address has this length, and nothing is read behind it.
        unsafe {
            match *address.cast::<u16>().as_ref()? {
                AF_INET if length >= 16 => {
                    let octets = address.add(4).cast::<[u8; 4]>().read();
                    Some(Ipv4Addr::from(octets).into())
                }
                AF_INET6 if length >= 28 => {
                    let octets = address.add(8).cast::<[u8; 16]>().read();
                    Some(Ipv6Addr::from(octets).into())
                }
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "100.64.0.1";
    const OWN_V6: &str = "fd7a:115c:a1e0::1";

    fn tunnel(addresses: &[&str]) -> Interface {
        Interface {
            is_up: true,
            is_tunnel: true,
            addresses: addresses.iter().map(|text| text.parse().unwrap()).collect(),
        }
    }

    fn found(interfaces: &[Interface]) -> Vec<String> {
        let found = tailscale(interfaces);
        found.iter().map(Ipv4Addr::to_string).collect()
    }

    #[test]
    fn a_tunnel_with_both_ranges_is_tailscale() {
        let home = Interface {
            is_tunnel: false,
            ..tunnel(&["192.168.0.2", "fe80::1"])
        };
        let own = tunnel(&["fe80::2", OWN, OWN_V6]);
        assert_eq!(found(&[home.clone(), own.clone()]), [OWN]);
        // Only an address that agents can use, also if the tunnel has others.
        assert_eq!(found(&[tunnel(&["10.0.0.1", OWN_V6, OWN])]), [OWN]);
        for address in ["100.64.0.0", "100.127.255.255"] {
            assert_eq!(found(&[tunnel(&[address, OWN_V6])]), [address]);
        }
        let end = "fd7a:115c:a1e0:ffff:ffff:ffff:ffff:ffff";
        assert_eq!(found(&[tunnel(&[OWN, end])]), [OWN]);
        let second = tunnel(&["100.64.0.2", OWN_V6]);
        assert_eq!(found(&[own, home, second]), [OWN, "100.64.0.2"]);
    }

    #[test]
    fn nothing_else_is_tailscale() {
        let both = tunnel(&[OWN, OWN_V6]);
        for (case, interfaces) in [
            ("nothing", vec![]),
            (
                "one range on each of two interfaces",
                vec![tunnel(&[OWN]), tunnel(&[OWN_V6])],
            ),
            (
                "a Wi-Fi that hands out both ranges",
                vec![Interface {
                    is_tunnel: false,
                    ..both.clone()
                }],
            ),
            (
                "switched off",
                vec![Interface {
                    is_up: false,
                    ..both
                }],
            ),
            ("only IPv4", vec![tunnel(&[OWN, "fe80::1"])]),
            ("only IPv6", vec![tunnel(&["10.0.0.1", OWN_V6])]),
            ("below IPv4", vec![tunnel(&["100.63.255.255", OWN_V6])]),
            ("above IPv4", vec![tunnel(&["100.128.0.0", OWN_V6])]),
            ("below IPv6", vec![tunnel(&[OWN, "fd7a:115c:a1df::1"])]),
            ("above IPv6", vec![tunnel(&[OWN, "fd7a:115c:a1e1::1"])]),
        ] {
            assert_eq!(found(&interfaces), [""; 0], "{case}");
        }
    }

    /// Every computer has this interface, so the test shows that the list is read correctly.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn the_system_lists_its_loopback_interface() {
        let mut own = native::interfaces().into_iter().filter(|interface| {
            let local = IpAddr::from(Ipv4Addr::LOCALHOST);
            interface.addresses.contains(&local)
        });
        let own = own.next().expect("127.0.0.1");
        assert!(own.is_up && !own.is_tunnel);
        assert!(own.addresses.contains(&"::1".parse().unwrap()));
    }
}
