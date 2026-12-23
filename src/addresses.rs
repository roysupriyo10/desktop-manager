//! The IP addresses this machine has, on every interface.

use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use anyhow::Result;

/// Which interfaces come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// Traffic leaves by it.
    InUse,
    Other,
    /// What containers and virtual machines hang on.
    Bridge,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    /// Good for nothing but this machine, or the one next to it on the same wire.
    pub near: bool,
    pub place: Place,
    pub interface: String,
    pub ip: IpAddr,
}

/// The interface that traffic leaves by.
fn in_use() -> Option<String> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    let ways = routes.lines().skip(1).filter_map(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let (interface, to, metric) = (parts.first()?, parts.get(1)?, parts.get(6)?);
        let first = metric.parse::<u32>().ok()?;
        (*to == "00000000").then(|| (first, interface.to_string()))
    });
    ways.min().map(|(_, interface)| interface)
}

fn place(interface: &str, in_use: Option<&str>) -> Place {
    if Some(interface) == in_use {
        Place::InUse
    } else if Path::new("/sys/class/net")
        .join(interface)
        .join("bridge")
        .exists()
    {
        Place::Bridge
    } else {
        Place::Other
    }
}

/// Those that others can reach first, and of these the ones of the connection in use.
pub fn sort(found: Vec<(String, IpAddr)>, place: impl Fn(&str) -> Place) -> Vec<Address> {
    let near = |ip: &IpAddr| match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local(),
    };
    let address = |(interface, ip): (String, IpAddr)| Address {
        near: near(&ip),
        place: place(&interface),
        interface,
        ip,
    };
    let mut addresses: Vec<Address> = found.into_iter().map(address).collect();
    addresses.sort();
    addresses
}

pub fn list() -> Result<Vec<Address>> {
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: it only writes where the list starts.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut found = Vec::new();
    let mut next = first;
    while !next.is_null() {
        // SAFETY: a list of the system's own, whole until it is freed below. The family says
        // which kind of address it points to.
        unsafe {
            let one = &*next;
            next = one.ifa_next;
            let Some(address) = one.ifa_addr.as_ref() else {
                continue;
            };
            let ip = match i32::from(address.sa_family) {
                libc::AF_INET => {
                    let address = &*one.ifa_addr.cast::<libc::sockaddr_in>();
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)))
                },
                libc::AF_INET6 => {
                    let address = &*one.ifa_addr.cast::<libc::sockaddr_in6>();
                    IpAddr::V6(Ipv6Addr::from(address.sin6_addr.s6_addr))
                },
                _ => continue,
            };
            let interface = CStr::from_ptr(one.ifa_name).to_string_lossy();
            found.push((interface.into_owned(), ip));
        }
    }
    // SAFETY: nothing points into it any more.
    unsafe { libc::freeifaddrs(first) };
    let in_use = in_use();
    Ok(sort(found, |interface| place(interface, in_use.as_deref())))
}
