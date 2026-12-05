//! This machine's addresses on the local network, for telling other devices
//! where to reach a service it runs.

use std::net::Ipv4Addr;

/// IPv4 addresses of wired and wireless adapters that are up, private ones
/// first. Virtual adapters (VPN tunnels and the like) are left out, since a
/// device on the same network cannot reach them.
#[must_use]
pub fn local_network_addresses() -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = imp::addresses()
        .into_iter()
        .filter(|address| {
            !address.is_loopback() && !address.is_link_local() && !address.is_unspecified()
        })
        .collect();
    addresses.dedup();
    addresses.sort_by_key(|address| !address.is_private());
    addresses
}

#[cfg(windows)]
mod imp {
    use std::net::Ipv4Addr;
    use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    /// Ethernet and Wi-Fi adapters that are up and have a gateway.
    pub fn addresses() -> Vec<Ipv4Addr> {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        for _ in 0..3 {
            // u64 cells keep the adapter records aligned.
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: `first` points at `size` writable bytes, as the call requires.
            let result = unsafe {
                GetAdaptersAddresses(u32::from(AF_INET.0), flags, None, Some(first), &mut size)
            };
            if result == ERROR_BUFFER_OVERFLOW.0 {
                continue;
            }
            if result != 0 {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut adapter = first.cast_const();
            // SAFETY: the list and its address lists live in `buffer`, which
            // outlives the walk; each `Next` is null or the next record.
            while let Some(record) = unsafe { adapter.as_ref() } {
                let wired_or_wireless =
                    record.IfType == IF_TYPE_ETHERNET_CSMACD || record.IfType == IF_TYPE_IEEE80211;
                if record.OperStatus == IfOperStatusUp
                    && wired_or_wireless
                    && !record.FirstGatewayAddress.is_null()
                {
                    let mut unicast = record.FirstUnicastAddress;
                    // SAFETY: as above.
                    while let Some(entry) = unsafe { unicast.as_ref() } {
                        let socket = entry.Address.lpSockaddr;
                        // SAFETY: a non-null socket address of family AF_INET
                        // is a SOCKADDR_IN.
                        if !socket.is_null() && unsafe { (*socket).sa_family } == AF_INET {
                            let ipv4 = unsafe { &*socket.cast::<SOCKADDR_IN>() };
                            let raw = unsafe { ipv4.sin_addr.S_un.S_addr };
                            out.push(Ipv4Addr::from(u32::from_be(raw)));
                        }
                        unicast = entry.Next;
                    }
                }
                adapter = record.Next;
            }
            return out;
        }
        Vec::new()
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::CStr;
    use std::net::Ipv4Addr;

    /// Interfaces that are up, not loopback and not a tunnel.
    pub fn addresses() -> Vec<Ipv4Addr> {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: `list` receives a list the call allocates, freed below.
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut entry = list;
        // SAFETY: each `ifa_next` is null or the next entry of the same list.
        while let Some(interface) = unsafe { entry.as_ref() } {
            let flags = interface.ifa_flags;
            let up = flags & (libc::IFF_UP as u32) != 0;
            let loopback = flags & (libc::IFF_LOOPBACK as u32) != 0;
            let point_to_point = flags & (libc::IFF_POINTOPOINT as u32) != 0;
            // SAFETY: interface names are NUL-terminated C strings.
            let name = unsafe { CStr::from_ptr(interface.ifa_name) }.to_string_lossy();
            let tunnel = ["utun", "tun", "tap", "ppp", "ipsec", "wg", "tailscale"]
                .iter()
                .any(|prefix| name.starts_with(prefix));
            let address = interface.ifa_addr;
            // SAFETY: a non-null address of family AF_INET is a sockaddr_in.
            if up
                && !loopback
                && !point_to_point
                && !tunnel
                && !address.is_null()
                && i32::from(unsafe { (*address).sa_family }) == libc::AF_INET
            {
                let ipv4 = unsafe { &*address.cast::<libc::sockaddr_in>() };
                out.push(Ipv4Addr::from(u32::from_be(ipv4.sin_addr.s_addr)));
            }
            entry = interface.ifa_next;
        }
        // SAFETY: `list` came from getifaddrs and is freed once.
        unsafe { libc::freeifaddrs(list) };
        out
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn addresses() -> Vec<std::net::Ipv4Addr> {
        Vec::new()
    }
}
