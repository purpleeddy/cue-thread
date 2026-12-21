//! The loopback port cannot be reserved across process startup. Check the
//! connected peer on every request, before sending even a health probe.
use std::{
    io,
    mem::{align_of, offset_of, size_of, size_of_val},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::windows::io::AsRawHandle,
    process::Child,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR, WAIT_FAILED, WAIT_TIMEOUT},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCPROW_OWNER_PID as Row,
        MIB_TCPTABLE_OWNER_PID as Table, TCP_TABLE_OWNER_PID_CONNECTIONS,
    },
    Networking::WinSock::AF_INET,
    System::Threading::WaitForSingleObject,
};

const LOOPBACK: u32 = u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets());
const DENIED: io::ErrorKind = io::ErrorKind::PermissionDenied;

fn rows(buffer: &[u32], bytes: usize) -> io::Result<&[Row]> {
    const START: usize = offset_of!(Table, table);
    const {
        assert!(START >= size_of::<u32>());
        assert!(align_of::<u32>() >= align_of::<Table>());
    }
    if bytes < START || bytes > size_of_val(buffer) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let count = buffer[0] as usize;
    if count > (bytes - START) / size_of::<Row>() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: The C layout determines the header padding and stride. The
    // aligned, initialized buffer contains all count rows, each all DWORDs.
    Ok(unsafe { std::slice::from_raw_parts(buffer.as_ptr().byte_add(START).cast::<Row>(), count) })
}

fn snapshot(buffer: &mut Vec<u32>) -> io::Result<&[Row]> {
    // The table can grow between calls. Bound both allocation and retries.
    for _ in 0..4 {
        let mut bytes = size_of_val(buffer.as_slice()) as u32;
        // SAFETY: bytes describes the entire writable buffer, aligned for
        // the IPv4 owner table. No references to the rows exist during FFI.
        let result = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut bytes,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        match result {
            NO_ERROR => return rows(buffer, bytes as usize),
            ERROR_INSUFFICIENT_BUFFER if bytes <= 16 * 1024 * 1024 => {
                buffer.resize((bytes as usize).div_ceil(size_of::<u32>()), 0);
            }
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    Err(io::ErrorKind::WouldBlock.into())
}

fn owner(rows: &[Row], local: u16, peer: u16) -> io::Result<Option<u32>> {
    // Match the server end, with both ports reversed. Looking up the
    // listener alone would not identify which process accepted this stream.
    let mut matches = rows.iter().filter(|row| {
        row.dwState == MIB_TCP_STATE_ESTAB as u32
            && row.dwLocalAddr == LOOPBACK
            && row.dwRemoteAddr == LOOPBACK
            && row.dwLocalPort as u16 == peer.to_be()
            && row.dwRemotePort as u16 == local.to_be()
    });
    let pid = matches.next().map(|row| row.dwOwningPid);
    if matches.next().is_some() {
        return Err(DENIED.into());
    }
    Ok(pid.filter(|id| *id != 0))
}

pub(super) fn verify_peer(stream: &TcpStream, child: &Child) -> io::Result<()> {
    let (SocketAddr::V4(local), SocketAddr::V4(peer)) = (stream.local_addr()?, stream.peer_addr()?)
    else {
        return Err(DENIED.into());
    };
    if *local.ip() != Ipv4Addr::LOCALHOST || *peer.ip() != Ipv4Addr::LOCALHOST || local == peer {
        return Err(DENIED.into());
    }
    let mut buffer = vec![0u32; 1024];
    for attempt in 0..4 {
        // The accept can lag behind the client's completed connect. Never
        // retry a positive match for a different process.
        if attempt > 0 {
            thread::sleep(Duration::from_millis(5));
        }
        if let Some(pid) = owner(snapshot(&mut buffer)?, local.port(), peer.port())? {
            if pid != child.id() {
                return Err(DENIED.into());
            }
            // SAFETY: Child owns the process handle for this entire
            // nonblocking wait. A recycled numeric PID cannot pass alone.
            return match unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } {
                WAIT_TIMEOUT => Ok(()),
                WAIT_FAILED => Err(io::Error::last_os_error()),
                _ => Err(DENIED.into()),
            };
        }
    }
    Err(DENIED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, net::TcpListener, process::Command, time::Instant};

    #[test]
    fn bounds_and_network_byte_order() {
        let table = [1, 5, 0x0100_007f, 0x3412, 0x0100_007f, 0x7856, 678];
        let size = size_of_val(&table);
        for invalid in [0, 3, size - 1, size + 1] {
            assert!(rows(&table, invalid).is_err());
        }
        let peer = rows(&table, size).unwrap()[0];
        let lookup = |rows: &[Row]| owner(rows, 0x5678, 0x1234);
        assert_eq!(lookup(&[peer]).unwrap(), Some(678));
        assert!(lookup(&[peer, peer]).is_err());
        for unrelated in [
            Row {
                dwRemoteAddr: 0,
                ..peer
            },
            Row {
                dwLocalAddr: 0,
                ..peer
            },
            Row {
                dwLocalPort: 0x1234,
                ..peer
            },
            Row {
                dwRemotePort: 0x5678,
                ..peer
            },
            Row {
                dwOwningPid: 0,
                ..peer
            },
            Row { dwState: 2, ..peer },
        ] {
            assert_eq!(lookup(&[unrelated]).unwrap(), None);
        }
        assert_eq!(owner(&[peer], 0x1234, 0x5678).unwrap(), None);
    }

    #[test]
    fn only_the_live_child_can_own_the_connected_peer() -> io::Result<()> {
        const PORT: &str = "CUETHREAD_PEER_TEST_PORT";
        const LIMIT: Duration = Duration::from_secs(5);
        if let Ok(port) = std::env::var(PORT) {
            let mut stream =
                TcpStream::connect((Ipv4Addr::LOCALHOST, port.parse::<u16>().unwrap()))?;
            stream.set_read_timeout(Some(LIMIT))?;
            assert_eq!(stream.read(&mut [0])?, 0);
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let name = module_path!().split_once("::").unwrap().1;
        let case = format!("{name}::only_the_live_child_can_own_the_connected_peer");
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--exact", &case])
            .env(PORT, addr.port().to_string())
            .spawn()?;
        let start = Instant::now();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < LIMIT => {
                    assert!(child.try_wait()?.is_none());
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        };
        verify_peer(&stream, &child)?;
        listener.set_nonblocking(false)?;
        let mut foreign = TcpStream::connect(addr)?;
        let other = listener.accept()?.0;
        assert_eq!(verify_peer(&other, &child).unwrap_err().kind(), DENIED);
        drop(other);
        foreign.set_read_timeout(Some(LIMIT))?;
        assert_eq!(foreign.read(&mut [0])?, 0);
        drop(stream);
        assert!(child.wait()?.success());
        Ok(())
    }
}
