//! The local network addresses a link offers: the PC's private IPv4 addresses in use on
//! wired and wireless adapters that are up and have a gateway, at most two. str0m finds no
//! addresses itself.

use std::io;
use std::net::{IpAddr, Ipv4Addr};

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
    IP_ADAPTER_GATEWAY_ADDRESS_LH, IP_ADAPTER_UNICAST_ADDRESS_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, IpDadStatePreferred, SOCKADDR_IN, SOCKET_ADDRESS};

use crate::link::policy::{AddressRule, HomeNet};

/// The most addresses a link offers.
pub const MOST: usize = 2;

/// The size of the first buffer for Windows' adapter list, in bytes: Windows' own advice.
const FIRST_SIZE: u32 = 15_000;

/// What the address rule needs to know about one network adapter.
#[derive(Debug, Clone)]
pub struct Adapter {
    /// The adapter is up.
    pub up: bool,
    /// Windows' interface type: `IF_TYPE_ETHERNET_CSMACD`, `IF_TYPE_IEEE80211`, …
    pub if_type: u32,
    /// The adapter has a default gateway.
    pub has_gateway: bool,
    /// Windows' IPv4 route metric for the adapter: lower is preferred.
    pub metric: u32,
    /// Its IPv4 addresses in use (`read_ipv4`), in the order Windows lists them.
    pub ipv4: Vec<OwnAddress>,
    /// Its IPv4 gateways (`read_gateways`), in the order Windows lists them: the router's
    /// own addresses, which are never home (rule 3).
    pub gateways: Vec<Ipv4Addr>,
}

/// One of an adapter's own IPv4 addresses, with its on-link prefix length as Windows gives
/// it (`OnLinkPrefixLength`): the size of the local network around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnAddress {
    pub address: Ipv4Addr,
    pub prefix: u8,
}

/// The addresses to offer: private IPv4 addresses on wired and wireless adapters that are
/// up and have a gateway. The lowest metric first, then the system's order; no address
/// twice; at most `MOST`. Virtual switches, tunnels and VPNs are left out: they have
/// another type or no gateway.
pub fn pick(adapters: &[Adapter]) -> Vec<Ipv4Addr> {
    pick_where(adapters, |address| AddressRule::Private.allows(IpAddr::V4(address)))
}

/// `pick`, each address with the home of its own adapter (stage 3, rule 3): the network its on-link
/// prefix gives, without the adapter's gateways. None where that is no home (`HomeNet::of`): such
/// an address is then left out of a ticked link, which keeps every socket to its own home.
pub fn pick_homes(adapters: &[Adapter]) -> Vec<(Ipv4Addr, Option<HomeNet>)> {
    picked(adapters, |address| AddressRule::Private.allows(IpAddr::V4(address)))
        .into_iter()
        .map(|(own, adapter)| (own.address, HomeNet::of(own.address, own.prefix, &adapter.gateways)))
        .collect()
}

/// `pick`, with the address test passed in, so its adapter rules can be tested with
/// documentation addresses.
fn pick_where(adapters: &[Adapter], usable: impl Fn(Ipv4Addr) -> bool) -> Vec<Ipv4Addr> {
    picked(adapters, usable).into_iter().map(|(own, _)| own.address).collect()
}

/// The picked addresses, each with its adapter.
fn picked(adapters: &[Adapter], usable: impl Fn(Ipv4Addr) -> bool) -> Vec<(OwnAddress, &Adapter)> {
    let mut kept: Vec<&Adapter> = adapters
        .iter()
        .filter(|adapter| {
            adapter.up && adapter.has_gateway && matches!(adapter.if_type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
        })
        .collect();
    // A stable sort: adapters with the same metric keep the system's order.
    kept.sort_by_key(|adapter| adapter.metric);
    let mut picked: Vec<(OwnAddress, &Adapter)> = Vec::with_capacity(MOST);
    for (own, adapter) in kept.iter().flat_map(|adapter| adapter.ipv4.iter().map(move |own| (*own, *adapter))) {
        if picked.len() == MOST {
            break;
        }
        if usable(own.address) && !picked.iter().any(|(kept, _)| kept.address == own.address) {
            picked.push((own, adapter));
        }
    }
    picked
}

/// The addresses a link offers on this PC: `pick` over Windows' list of adapters. Empty
/// when no adapter qualifies.
pub fn local_network_addresses() -> io::Result<Vec<Ipv4Addr>> {
    Ok(pick(&adapters()?))
}

/// Windows' adapters, IPv4 only, as `pick` needs them.
pub fn adapters() -> io::Result<Vec<Adapter>> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    let mut size = FIRST_SIZE;
    // The list can grow between the two calls; one retry at the size Windows asks for.
    for _ in 0..2 {
        // u64s, so the records start on the boundary Windows lays them out for.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `first` points at `buffer`, which holds at least `size` bytes, is aligned
        // for the records and lives through the call. Windows writes at most `size` bytes
        // there, or puts the size it needs in `size`.
        let status = unsafe { GetAdaptersAddresses(u32::from(AF_INET.0), flags, None, Some(first), &mut size) };
        match status {
            s if s == ERROR_SUCCESS.0 => {
                // SAFETY: Windows has just written the list into `buffer`, which lives
                // until the list has been read.
                return Ok(unsafe { read_adapters(first) });
            }
            s if s == ERROR_BUFFER_OVERFLOW.0 => continue,
            // No adapter has an IPv4 address.
            s if s == ERROR_NO_DATA.0 => return Ok(Vec::new()),
            s => return Err(io::Error::from_raw_os_error(s as i32)),
        }
    }
    Err(io::Error::other("the list of adapters kept growing"))
}

/// Reads Windows' adapter records.
///
/// # Safety
/// `first` is null or the first record of a list `GetAdaptersAddresses` wrote, in a buffer
/// that lives while this runs.
unsafe fn read_adapters(first: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
    let mut adapters = Vec::new();
    let mut record = first;
    while !record.is_null() {
        // SAFETY: a record in Windows' list is whole and aligned, and the caller keeps its
        // buffer alive. Only plain fields and pointers are read.
        let this = unsafe { &*record };
        adapters.push(Adapter {
            up: this.OperStatus == IfOperStatusUp,
            if_type: this.IfType,
            has_gateway: !this.FirstGatewayAddress.is_null(),
            metric: this.Ipv4Metric,
            // SAFETY: the address list is part of the same buffer.
            ipv4: unsafe { read_ipv4(this.FirstUnicastAddress) },
            // SAFETY: the gateway list is part of the same buffer.
            gateways: unsafe { read_gateways(this.FirstGatewayAddress) },
        });
        record = this.Next;
    }
    adapters
}

/// Reads the IPv4 addresses of an adapter's gateway list. One that is no IPv4 address is
/// left out.
///
/// # Safety
/// `first` is null or the first entry of a gateway list in a buffer `GetAdaptersAddresses`
/// wrote, which lives while this runs.
unsafe fn read_gateways(first: *const IP_ADAPTER_GATEWAY_ADDRESS_LH) -> Vec<Ipv4Addr> {
    let mut gateways = Vec::new();
    let mut entry = first;
    while !entry.is_null() {
        // SAFETY: an entry in Windows' list is whole and aligned, and the caller keeps its
        // buffer alive.
        let this = unsafe { &*entry };
        // SAFETY: the entry's socket address is in the same buffer.
        if let Some(address) = unsafe { ipv4_of(this.Address) } {
            gateways.push(address);
        }
        entry = this.Next;
    }
    gateways
}

/// Reads the IPv4 addresses of an adapter's unicast list that are in use, each with its
/// on-link prefix length: Windows'
/// duplicate-address check has passed (`IpDadStatePreferred`). An address still being
/// checked, found on another device, on its way out or invalid is left out: it may not
/// bind, or another device may answer for it.
///
/// # Safety
/// `first` is null or the first entry of a unicast list in a buffer `GetAdaptersAddresses`
/// wrote, which lives while this runs.
unsafe fn read_ipv4(first: *const IP_ADAPTER_UNICAST_ADDRESS_LH) -> Vec<OwnAddress> {
    let mut addresses = Vec::new();
    let mut entry = first;
    while !entry.is_null() {
        // SAFETY: an entry in Windows' list is whole and aligned, and the caller keeps its
        // buffer alive.
        let this = unsafe { &*entry };
        let in_use = this.DadState == IpDadStatePreferred;
        // SAFETY: the entry's socket address is in the same buffer.
        if in_use && let Some(address) = unsafe { ipv4_of(this.Address) } {
            addresses.push(OwnAddress { address, prefix: this.OnLinkPrefixLength });
        }
        entry = this.Next;
    }
    addresses
}

/// The IPv4 address in a socket address, if it holds one.
///
/// # Safety
/// `address.lpSockaddr` is null or points at `address.iSockaddrLength` readable bytes.
unsafe fn ipv4_of(address: SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    let length = usize::try_from(address.iSockaddrLength).ok()?;
    if address.lpSockaddr.is_null() || length < size_of::<SOCKADDR_IN>() {
        return None;
    }
    // SAFETY: the pointer is not null and has room for a SOCKADDR_IN (checked above),
    // which starts with the family, like every socket address. Read without assuming
    // alignment.
    let inet = unsafe { address.lpSockaddr.cast::<SOCKADDR_IN>().read_unaligned() };
    if inet.sin_family != AF_INET {
        return None;
    }
    // SAFETY: every form of the union is the same four bytes, and any value is valid.
    let raw = unsafe { inet.sin_addr.S_un.S_addr };
    // The address is in network order: its bytes in memory are the address's bytes.
    Some(Ipv4Addr::from(raw.to_ne_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::policy::PRIVATE_BLOCKS;
    use std::ptr;
    use windows::Win32::NetworkManagement::IpHelper::{IF_TYPE_PPP, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL};
    use windows::Win32::Networking::WinSock::{
        AF_INET6, IN_ADDR, IN_ADDR_0, IpDadStateDeprecated, IpDadStateDuplicate, IpDadStateInvalid,
        IpDadStateTentative, NL_DAD_STATE,
    };

    /// The start of the link-local block (RFC 3927). A block start, not the address of any device.
    const LINK_LOCAL: Ipv4Addr = Ipv4Addr::new(169, 254, 0, 0);

    /// True for a documentation address (RFC 5737). In the tests of the adapter rules these
    /// stand in for private addresses: they belong to no device.
    fn documentation(address: Ipv4Addr) -> bool {
        matches!(address.octets(), [192, 0, 2, _] | [198, 51, 100, _] | [203, 0, 113, _])
    }

    /// A documentation address.
    fn doc(last: u8) -> Ipv4Addr {
        Ipv4Addr::new(192, 0, 2, last)
    }

    /// An adapter that is up and has a gateway, its addresses on a 24-bit prefix.
    fn adapter(if_type: u32, metric: u32, ipv4: &[Ipv4Addr]) -> Adapter {
        let ipv4 = ipv4.iter().map(|&address| OwnAddress { address, prefix: 24 }).collect();
        Adapter { up: true, if_type, has_gateway: true, metric, ipv4, gateways: Vec::new() }
    }

    #[test]
    fn pick_keeps_private_ipv4_on_up_adapters_with_a_gateway() {
        let wired = adapter(IF_TYPE_ETHERNET_CSMACD, 25, &[doc(10)]);
        let wireless = adapter(IF_TYPE_IEEE80211, 35, &[Ipv4Addr::new(198, 51, 100, 20)]);
        assert_eq!(
            pick_where(&[wired.clone(), wireless.clone()], documentation),
            vec![doc(10), Ipv4Addr::new(198, 51, 100, 20)]
        );
        // An adapter that is down gives nothing.
        let down = Adapter { up: false, ..wired };
        assert_eq!(pick_where(&[down, wireless], documentation), vec![Ipv4Addr::new(198, 51, 100, 20)]);
        // The real rule keeps private addresses: here the starts of two private blocks.
        let (first, second) = (PRIVATE_BLOCKS[0].0, PRIVATE_BLOCKS[2].0);
        let adapters = [adapter(IF_TYPE_ETHERNET_CSMACD, 25, &[first]), adapter(IF_TYPE_IEEE80211, 35, &[second])];
        assert_eq!(pick(&adapters), vec![first, second]);
    }

    #[test]
    fn pick_leaves_out_virtual_tunnel_and_no_gateway() {
        let tunnel = adapter(IF_TYPE_TUNNEL, 1, &[doc(1)]);
        let loopback = adapter(IF_TYPE_SOFTWARE_LOOPBACK, 1, &[doc(2)]);
        let dial_up = adapter(IF_TYPE_PPP, 1, &[doc(3)]);
        // A virtual switch shows as Ethernet, but has no gateway.
        let virtual_switch = Adapter { has_gateway: false, ..adapter(IF_TYPE_ETHERNET_CSMACD, 1, &[doc(4)]) };
        let home = adapter(IF_TYPE_IEEE80211, 50, &[doc(5)]);
        assert_eq!(pick_where(&[tunnel, loopback, dial_up, virtual_switch, home], documentation), vec![doc(5)]);
    }

    #[test]
    fn pick_takes_at_most_two_by_metric() {
        assert_eq!(MOST, 2);
        let two = adapter(IF_TYPE_ETHERNET_CSMACD, 40, &[doc(1), doc(2)]);
        let best = adapter(IF_TYPE_IEEE80211, 10, &[doc(3)]);
        let level = adapter(IF_TYPE_ETHERNET_CSMACD, 40, &[doc(4)]);
        // The lowest metric first, then the system's order; no more than two.
        assert_eq!(pick_where(&[two.clone(), best.clone(), level.clone()], documentation), vec![doc(3), doc(1)]);
        assert_eq!(pick_where(&[level, two], documentation), vec![doc(4), doc(1)]);
        // An address on two adapters counts once.
        let twin = adapter(IF_TYPE_IEEE80211, 50, &[doc(3), doc(9)]);
        assert_eq!(pick_where(&[best, twin], documentation), vec![doc(3), doc(9)]);
        assert!(pick_where(&[], documentation).is_empty());
    }

    #[test]
    fn pick_refuses_public_link_local_and_loopback() {
        // The real rule. Documentation addresses are public ones.
        let private = PRIVATE_BLOCKS[1].0;
        let refused = [doc(7), Ipv4Addr::new(203, 0, 113, 7), LINK_LOCAL, Ipv4Addr::LOCALHOST];
        assert!(pick(&[adapter(IF_TYPE_ETHERNET_CSMACD, 25, &refused)]).is_empty());
        let mut mixed = refused.to_vec();
        mixed.push(private);
        assert_eq!(pick(&[adapter(IF_TYPE_ETHERNET_CSMACD, 25, &mixed)]), vec![private]);
    }

    /// An IPv4 socket address as Windows lists it, on port 0.
    fn socket_address(address: Ipv4Addr) -> SOCKADDR_IN {
        SOCKADDR_IN {
            sin_family: AF_INET,
            sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(address.octets()) } },
            ..Default::default()
        }
    }

    #[test]
    fn read_ipv4_keeps_only_addresses_in_use() {
        // A unicast list made here, laid out as Windows writes it: one entry for each state
        // of the duplicate-address check, each with its own documentation address.
        let states = [
            IpDadStatePreferred,
            IpDadStateTentative,
            IpDadStateDuplicate,
            IpDadStateDeprecated,
            IpDadStateInvalid,
            IpDadStatePreferred,
        ];
        let mut inets: Vec<SOCKADDR_IN> = (1..=6).map(|last| socket_address(doc(last))).collect();
        let mut entries = unicast_list(&states, &mut inets, &[24, 24, 24, 24, 24, 16]);
        // SAFETY: the list is whole, and `entries` and `inets` live through the call.
        let kept = unsafe { read_ipv4(entries.as_mut_ptr()) };
        // Not one still being checked, found on another device, on its way out or invalid.
        assert_eq!(kept, vec![OwnAddress { address: doc(1), prefix: 24 }, OwnAddress { address: doc(6), prefix: 16 }]);
    }

    /// A socket address as Windows lists it, pointing at `inet`.
    fn socket_address_of(inet: &mut SOCKADDR_IN) -> SOCKET_ADDRESS {
        SOCKET_ADDRESS { lpSockaddr: ptr::from_mut(inet).cast(), iSockaddrLength: size_of::<SOCKADDR_IN>() as i32 }
    }

    /// A unicast list made here, laid out as Windows writes it, one entry for each state, with
    /// its address and its on-link prefix length. The entries point at `inets`.
    fn unicast_list(
        states: &[NL_DAD_STATE],
        inets: &mut [SOCKADDR_IN],
        prefixes: &[u8],
    ) -> Vec<IP_ADAPTER_UNICAST_ADDRESS_LH> {
        let mut entries: Vec<IP_ADAPTER_UNICAST_ADDRESS_LH> = states
            .iter()
            .zip(inets.iter_mut())
            .zip(prefixes)
            .map(|((&state, inet), &prefix)| IP_ADAPTER_UNICAST_ADDRESS_LH {
                Address: socket_address_of(inet),
                DadState: state,
                OnLinkPrefixLength: prefix,
                ..Default::default()
            })
            .collect();
        let count = entries.len();
        let first = entries.as_mut_ptr();
        for index in 1..count {
            // SAFETY: both entries are inside `entries`, which nothing else touches meanwhile.
            unsafe { (*first.add(index - 1)).Next = first.add(index) };
        }
        entries
    }

    /// A gateway list made here, laid out as Windows writes it. The entries point at `inets`.
    fn gateway_list(inets: &mut [SOCKADDR_IN]) -> Vec<IP_ADAPTER_GATEWAY_ADDRESS_LH> {
        let mut entries: Vec<IP_ADAPTER_GATEWAY_ADDRESS_LH> = inets
            .iter_mut()
            .map(|inet| IP_ADAPTER_GATEWAY_ADDRESS_LH { Address: socket_address_of(inet), ..Default::default() })
            .collect();
        let count = entries.len();
        let first = entries.as_mut_ptr();
        for index in 1..count {
            // SAFETY: both entries are inside `entries`, which nothing else touches meanwhile.
            unsafe { (*first.add(index - 1)).Next = first.add(index) };
        }
        entries
    }

    #[test]
    fn the_adapter_read_gives_prefix_and_gateways() {
        // Two adapter records made here, as Windows writes them. Documentation addresses
        // stand in for the home's: they belong to no device.
        let mut wired_inets = [socket_address(doc(30)), socket_address(Ipv4Addr::new(198, 51, 100, 30))];
        let mut wired_unicast = unicast_list(&[IpDadStatePreferred, IpDadStatePreferred], &mut wired_inets, &[24, 20]);
        // Two gateways and, between them, an entry that holds no IPv4 address.
        let mut not_ipv4 = socket_address(doc(99));
        not_ipv4.sin_family = AF_INET6;
        let mut gateway_inets = [socket_address(doc(1)), not_ipv4, socket_address(doc(254))];
        let mut gateways = gateway_list(&mut gateway_inets);
        let mut wireless_inets = [socket_address(Ipv4Addr::new(203, 0, 113, 8))];
        let mut wireless_unicast = unicast_list(&[IpDadStatePreferred], &mut wireless_inets, &[28]);
        let mut records = [
            IP_ADAPTER_ADDRESSES_LH {
                OperStatus: IfOperStatusUp,
                IfType: IF_TYPE_ETHERNET_CSMACD,
                Ipv4Metric: 25,
                FirstUnicastAddress: wired_unicast.as_mut_ptr(),
                FirstGatewayAddress: gateways.as_mut_ptr(),
                ..Default::default()
            },
            IP_ADAPTER_ADDRESSES_LH {
                IfType: IF_TYPE_IEEE80211,
                Ipv4Metric: 35,
                FirstUnicastAddress: wireless_unicast.as_mut_ptr(),
                ..Default::default()
            },
        ];
        let first = records.as_mut_ptr();
        // SAFETY: both records are inside `records`, which nothing else touches meanwhile.
        unsafe { (*first).Next = first.add(1) };
        // SAFETY: the lists are whole, and every buffer they point into lives through the call.
        let read = unsafe { read_adapters(first) };
        assert_eq!(read.len(), 2);
        let (wired, wireless) = (&read[0], &read[1]);
        assert!(wired.up && wired.has_gateway);
        assert_eq!((wired.if_type, wired.metric), (IF_TYPE_ETHERNET_CSMACD, 25));
        assert_eq!(
            wired.ipv4,
            vec![
                OwnAddress { address: doc(30), prefix: 24 },
                OwnAddress { address: Ipv4Addr::new(198, 51, 100, 30), prefix: 20 },
            ]
        );
        assert_eq!(wired.gateways, vec![doc(1), doc(254)]);
        assert!(!wireless.up && !wireless.has_gateway);
        assert_eq!(wireless.ipv4, vec![OwnAddress { address: Ipv4Addr::new(203, 0, 113, 8), prefix: 28 }]);
        assert!(wireless.gateways.is_empty());
    }
}
