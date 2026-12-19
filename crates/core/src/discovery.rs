use crate::packet::{self, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredDevice {
    pub host: Ipv4Addr,
    pub device_id: u32,
}

#[cfg(target_os = "windows")]
fn disable_udp_connreset(socket: &UdpSocket) {
    use std::{ffi::c_void, os::windows::io::AsRawSocket};
    const SIO_UDP_CONNRESET: u32 = 0x9800_000C;
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAIoctl(
            s: usize,
            dw_io_control_code: u32,
            lpv_in_buffer: *const c_void,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
            lp_completion_routine: *mut c_void,
        ) -> i32;
    }
    let disable: i32 = 0;
    let mut returned: u32 = 0;
    unsafe {
        let _ = WSAIoctl(
            socket.as_raw_socket() as usize,
            SIO_UDP_CONNRESET,
            (&raw const disable).cast(),
            std::mem::size_of::<i32>() as u32,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn disable_udp_connreset(_socket: &UdpSocket) {}

pub(crate) fn should_ignore_recv_error(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused | ErrorKind::Interrupted
    )
}

pub(crate) fn broadcast_bindings(
    interfaces: &[if_addrs::Interface],
) -> Vec<(Ipv4Addr, Vec<Ipv4Addr>)> {
    let mut physical = Vec::new();
    let mut virtual_ifaces = Vec::new();
    for interface in interfaces {
        if interface.is_loopback() || interface.oper_status != if_addrs::IfOperStatus::Up {
            continue;
        }
        let if_addrs::IfAddr::V4(v4) = &interface.addr else {
            continue;
        };
        if !crate::engine::is_routable_local_ipv4(u32::from(v4.ip))
            || crate::engine::is_tunnel_interface_name(&interface.name)
        {
            continue;
        }
        let mut targets = Vec::new();
        if let Some(broadcast) = v4.broadcast {
            targets.push(broadcast);
        }
        if !targets.contains(&Ipv4Addr::BROADCAST) {
            targets.push(Ipv4Addr::BROADCAST);
        }
        if crate::engine::is_virtual_interface_name(&interface.name) {
            virtual_ifaces.push((v4.ip, targets));
        } else {
            physical.push((v4.ip, targets));
        }
    }
    let chosen = if !physical.is_empty() {
        physical
    } else if !virtual_ifaces.is_empty() {
        virtual_ifaces
    } else {
        return vec![(Ipv4Addr::UNSPECIFIED, vec![Ipv4Addr::BROADCAST])];
    };
    let mut deduped: Vec<(Ipv4Addr, Vec<Ipv4Addr>)> = Vec::new();
    for (ip, targets) in chosen {
        if let Some((_, existing)) = deduped.iter_mut().find(|(addr, _)| *addr == ip) {
            for target in targets {
                if !existing.contains(&target) {
                    existing.push(target);
                }
            }
        } else {
            deduped.push((ip, targets));
        }
    }
    deduped
}

fn open_broadcast_sockets(
    bindings: Vec<(Ipv4Addr, Vec<Ipv4Addr>)>,
) -> Result<Vec<(UdpSocket, Vec<Ipv4Addr>)>> {
    let mut sockets = Vec::new();
    let mut fallback_targets = vec![Ipv4Addr::BROADCAST];
    for (bind_ip, targets) in bindings {
        for target in &targets {
            if !fallback_targets.contains(target) {
                fallback_targets.push(*target);
            }
        }
        if let Ok(socket) = UdpSocket::bind((bind_ip, 0))
            && socket.set_broadcast(true).is_ok()
            && socket.set_nonblocking(true).is_ok()
        {
            let _ = socket.set_write_timeout(Some(Duration::from_secs(1)));
            disable_udp_connreset(&socket);
            sockets.push((socket, targets));
        }
    }
    if sockets.is_empty() {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_broadcast(true)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_write_timeout(Some(Duration::from_secs(1)));
        disable_udp_connreset(&socket);
        sockets.push((socket, fallback_targets));
    }
    Ok(sockets)
}

/// Discovery deliberately never returns the header's possible token bytes.
pub fn discover(duration: Duration) -> Result<Vec<DiscoveredDevice>> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let sockets = open_broadcast_sockets(broadcast_bindings(&interfaces))?;
    let mut devices = BTreeMap::new();
    let start = Instant::now();
    let mut buffer = [0u8; 65535];
    for round in 0..3 {
        let mut sent = false;
        for (socket, targets) in &sockets {
            for host in targets {
                sent |= socket
                    .send_to(&packet::HELLO, (*host, packet::PORT))
                    .is_ok();
            }
        }
        if round == 0 && !sent {
            return Err(crate::Error::Validation(
                "无法发送局域网广播，请检查网络权限".into(),
            ));
        }
        let deadline = start + duration * (round + 1) / 3;
        while Instant::now() < deadline {
            let mut got_any = false;
            for (socket, _) in &sockets {
                loop {
                    match socket.recv_from(&mut buffer) {
                        Ok((length, SocketAddr::V4(from))) if length == packet::HEADER_LEN => {
                            got_any = true;
                            if let Ok(header) = packet::header(&buffer[..length])
                                && header.device_id != 0
                                && header.device_id != u32::MAX
                            {
                                devices.insert(
                                    header.device_id,
                                    DiscoveredDevice {
                                        host: *from.ip(),
                                        device_id: header.device_id,
                                    },
                                );
                            }
                        }
                        Ok(_) => {
                            got_any = true;
                        }
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            break;
                        }
                        Err(e) if should_ignore_recv_error(e.kind()) => {
                            got_any = true;
                            continue;
                        }
                        Err(_) => {
                            break;
                        }
                    }
                }
            }
            if !got_any {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(5)));
            }
        }
    }
    let mut devices: Vec<_> = devices.into_values().collect();
    devices.sort_by_key(|d| d.host.octets());
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use if_addrs::{IfAddr, IfOperStatus, Ifv4Addr, Interface};

    fn make_v4(
        name: &str,
        ip: Ipv4Addr,
        broadcast: Option<Ipv4Addr>,
        status: IfOperStatus,
    ) -> Interface {
        Interface {
            name: name.into(),
            addr: IfAddr::V4(Ifv4Addr {
                ip,
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                prefixlen: 24,
                broadcast,
            }),
            index: None,
            oper_status: status,
            #[cfg(windows)]
            adapter_name: name.into(),
        }
    }

    #[test]
    fn broadcast_bindings_filter_down_tunnel_and_virtual_interfaces() {
        let ifaces = vec![
            make_v4(
                "en0",
                Ipv4Addr::new(192, 168, 31, 10),
                Some(Ipv4Addr::new(192, 168, 31, 255)),
                IfOperStatus::Up,
            ),
            make_v4(
                "Ethernet 2",
                Ipv4Addr::new(192, 168, 50, 20),
                Some(Ipv4Addr::new(192, 168, 50, 255)),
                IfOperStatus::Down,
            ),
            make_v4(
                "Meta",
                Ipv4Addr::new(198, 18, 0, 1),
                Some(Ipv4Addr::new(198, 18, 0, 255)),
                IfOperStatus::Up,
            ),
            make_v4(
                "vEthernet (WSL)",
                Ipv4Addr::new(172, 24, 0, 1),
                Some(Ipv4Addr::new(172, 24, 0, 255)),
                IfOperStatus::Up,
            ),
            make_v4("lo0", Ipv4Addr::new(127, 0, 0, 1), None, IfOperStatus::Up),
        ];
        let bindings = broadcast_bindings(&ifaces);
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0, Ipv4Addr::new(192, 168, 31, 10));
        assert_eq!(
            bindings[0].1,
            vec![Ipv4Addr::new(192, 168, 31, 255), Ipv4Addr::BROADCAST]
        );
    }

    #[test]
    fn broadcast_bindings_fall_back_to_virtual_when_no_physical_interface() {
        let ifaces = vec![
            make_v4(
                "vEthernet (Default Switch)",
                Ipv4Addr::new(172, 20, 0, 1),
                Some(Ipv4Addr::new(172, 20, 0, 255)),
                IfOperStatus::Up,
            ),
            make_v4(
                "sing-box",
                Ipv4Addr::new(172, 19, 0, 1),
                None,
                IfOperStatus::Up,
            ),
        ];
        let bindings = broadcast_bindings(&ifaces);
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0, Ipv4Addr::new(172, 20, 0, 1));
    }

    #[test]
    fn broadcast_bindings_fall_back_to_unspecified_when_empty() {
        let bindings = broadcast_bindings(&[]);
        assert_eq!(
            bindings,
            vec![(Ipv4Addr::UNSPECIFIED, vec![Ipv4Addr::BROADCAST])]
        );
    }

    #[test]
    fn recv_error_ignores_udp_connreset_and_refused() {
        assert!(should_ignore_recv_error(ErrorKind::ConnectionReset));
        assert!(should_ignore_recv_error(ErrorKind::ConnectionRefused));
        assert!(should_ignore_recv_error(ErrorKind::Interrupted));
        assert!(!should_ignore_recv_error(ErrorKind::PermissionDenied));
        assert!(!should_ignore_recv_error(ErrorKind::NetworkUnreachable));
    }
}
