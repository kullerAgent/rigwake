#![cfg(any(feature = "dev", feature = "inject"))]
//! The forwarded socket's bind (stage 3, plan reading 6): one UDP socket on one address and port,
//! with exclusive use, so no other program can share the port. It decides nothing: the link checks
//! the address before it calls this, and a failed bind is never tried again on another port (S9).
//!
//! It is called after the home socket is bound, so the standard library has started Winsock. The
//! three calls are the standard library's own imports already. From step 2 it is in both programs
//! that run (the step 2 plan's reading 3): the installed one binds the port of screen-port.json on
//! the home address, the development one its fixed loopback port.

use std::io;
use std::net::{SocketAddrV4, UdpSocket};
use std::os::windows::io::{AsRawSocket, FromRawSocket, RawSocket};

use windows::Win32::Networking::WinSock::{
    AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_UDP, SO_EXCLUSIVEADDRUSE, SOCK_DGRAM, SOCKADDR, SOCKADDR_IN, SOCKET,
    SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSASocketW, bind, setsockopt,
};

/// A UDP socket bound to `address` with exclusive use, not inherited by any child program, with
/// the same flags the standard library gives its own. Windows' error if it can't be made or bound.
pub fn bind_exclusive(address: SocketAddrV4) -> io::Result<UdpSocket> {
    // SAFETY: plain values, no protocol record; Windows makes a new socket or fails.
    let made = unsafe {
        WSASocketW(i32::from(AF_INET.0), SOCK_DGRAM.0, IPPROTO_UDP.0, None, 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT)
    };
    let made = made.map_err(|_| io::Error::last_os_error())?;
    // SAFETY: the handle is the new socket's, owned by nothing else. From here the `UdpSocket` owns
    // it and closes it, on every way out.
    let socket = unsafe { UdpSocket::from_raw_socket(made.0 as RawSocket) };
    let handle = SOCKET(socket.as_raw_socket() as usize);
    let on = 1i32.to_ne_bytes();
    // SAFETY: the socket lives through the call; the value is the four bytes of a BOOL.
    if unsafe { setsockopt(handle, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&on)) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let name = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: address.port().to_be(),
        sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(address.ip().octets()) } },
        sin_zero: [0; 8],
    };
    let length = size_of::<SOCKADDR_IN>() as i32;
    // SAFETY: the socket and `name` live through the call; `length` is the record's own size.
    if unsafe { bind(handle, (&raw const name).cast::<SOCKADDR>(), length) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};

    #[test]
    fn the_forwarded_socket_is_exclusive() {
        // A socket of the standard library's first, so Winsock has started, as in the link.
        let _home = UdpSocket::bind("127.0.0.1:0").expect("a home socket binds");
        let first = bind_exclusive(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("the forwarded socket binds");
        let at = first.local_addr().expect("it has an address");
        let SocketAddr::V4(at) = at else { panic!("an IPv4 address: {at}") };
        assert_eq!(*at.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(at.port(), 0);
        // A second bind of the same port fails, ours and the standard library's alike.
        assert!(bind_exclusive(at).is_err(), "a second exclusive bind");
        assert!(UdpSocket::bind(at).is_err(), "a plain bind");
        // It takes datagrams as any socket does.
        let other = UdpSocket::bind("127.0.0.1:0").expect("a sender binds");
        other.send_to(b"over loopback", at).expect("a datagram goes");
        first.set_read_timeout(Some(std::time::Duration::from_secs(2))).expect("it waits");
        let mut buffer = [0u8; 64];
        let (size, from) = first.recv_from(&mut buffer).expect("it arrives");
        assert_eq!(&buffer[..size], b"over loopback");
        assert_eq!(from, other.local_addr().expect("the sender's address"));
        // Once it is gone, the port is free again.
        drop(first);
        assert!(bind_exclusive(at).is_ok(), "the port is free once the socket is gone");
    }
}
