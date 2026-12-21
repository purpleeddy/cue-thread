//! Verify the owner of this exact connected socket before sending any bytes.
//! A private socket directory alone cannot detect a different same-user peer.
use std::{
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
};

#[cfg(target_os = "macos")]
type Peer = libc::pid_t;
#[cfg(target_os = "linux")]
type Peer = libc::ucred;

pub(super) fn verify_peer(socket: &UnixStream, child: u32) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let option = (libc::SOL_LOCAL, libc::LOCAL_PEERPID);
    #[cfg(target_os = "linux")]
    let option = (libc::SOL_SOCKET, libc::SO_PEERCRED);
    let mut peer = std::mem::MaybeUninit::<Peer>::uninit();
    let expected = std::mem::size_of::<Peer>() as libc::socklen_t;
    let mut len = expected;
    // SAFETY: The socket is borrowed. Storage is sized for the peer credential
    // type required by this platform's getsockopt, including the length pointer.
    let status = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            option.0,
            option.1,
            peer.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    if len != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: The kernel just populated exactly one Peer.
    let peer = unsafe { peer.assume_init() };
    #[cfg(target_os = "linux")]
    let peer = peer.pid;
    if peer <= 0 || peer as u32 != child {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mismatch_is_rejected_before_writing() {
        let dir = tempfile::Builder::new()
            .prefix("cue-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = dir.path().join("test.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let stream = UnixStream::connect(&path).unwrap();
        let (peer, _) = listener.accept().unwrap();
        verify_peer(&stream, std::process::id()).unwrap();
        assert_eq!(
            verify_peer(&stream, std::process::id() + 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(stream);
        assert_eq!(std::io::Read::read(&mut &peer, &mut [0; 1]).unwrap(), 0);
    }
}
