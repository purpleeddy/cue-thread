//! Desktop-first sharing. A private, single-use ticket connects one local
//! native host to an explicitly selected session. Nothing is sent before
//! authentication, and only the caption protocol travels over this socket.
use crate::{Phase, Pipeline, chrome, storage};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(90);
const AUTH: Duration = Duration::from_secs(2);
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[derive(Serialize, Deserialize)]
struct Ticket {
    port: u16,
    secret: [u8; 32],
    proof: [u8; 32],
}

fn directory() -> io::Result<PathBuf> {
    storage::data_dir().ok_or_else(|| io::ErrorKind::NotFound.into())
}

// Replace a stale ticket atomically after an unclean exit. On drop, only
// remove this instance's ticket, never a newer grant in another window.
struct Invite {
    path: PathBuf,
    ticket: Ticket,
    listener: TcpListener,
    pending: Option<(TcpStream, Instant)>,
    created: Instant,
}

impl Drop for Invite {
    fn drop(&mut self) {
        if read_ticket(&self.path).is_ok_and(|ticket| ticket.secret == self.ticket.secret) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn read_ticket(path: &Path) -> io::Result<Ticket> {
    let file = fs::File::open(path)?;
    Ok(serde_json::from_reader(file.take(1024))?)
}

impl Invite {
    fn create(dir: &Path) -> io::Result<Self> {
        storage::private_dir().recursive(true).create(dir)?;
        let listener = TcpListener::bind((LOCAL, 0))?;
        listener.set_nonblocking(true)?;
        let mut ticket = Ticket {
            port: listener.local_addr()?.port(),
            secret: [0; 32],
            proof: [0; 32],
        };
        for bytes in [&mut ticket.secret, &mut ticket.proof] {
            getrandom::fill(bytes).map_err(|_| io::ErrorKind::Other)?;
        }
        let path = dir.join(".chrome-share");
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &ticket)?;
        file.persist(&path)?;
        Ok(Self {
            path,
            ticket,
            listener,
            pending: None,
            created: Instant::now(),
        })
    }

    fn poll(&mut self) -> io::Result<Option<TcpStream>> {
        if self.created.elapsed() > WAIT {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self.pending.is_none() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    self.pending = Some((stream, Instant::now()));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        let (mut stream, at) = self.pending.take().unwrap();
        let mut received = [0; 32];
        match stream.peek(&mut received) {
            Ok(0) => return Ok(None),
            Ok(32) => {
                stream.read_exact(&mut received)?;
                if received != self.ticket.secret {
                    return Ok(None);
                }
                stream.write_all(&self.ticket.proof)?;
                return Ok(Some(stream));
            }
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Ok(None),
            _ => {}
        }
        if at.elapsed() < AUTH {
            self.pending = Some((stream, at));
        }
        Ok(None)
    }
}

#[derive(Default)]
pub(super) struct Sharing {
    grant: Option<Grant>,
    failed: bool,
}

struct Grant {
    session: u64,
    invite: Option<Invite>,
    stream: Option<TcpStream>,
    output: chrome::Publisher,
    last: Instant,
}

impl Sharing {
    pub fn state(&self, pipeline: &Pipeline) -> Option<&'static str> {
        if chrome::allowed_origin().is_none() || pipeline.phase != Phase::Live {
            return None;
        }
        Some(match &self.grant {
            Some(g) if g.stream.is_some() => "connected",
            Some(_) => "waiting",
            None if self.failed => "failed",
            None => "off",
        })
    }

    pub fn toggle(&mut self, pipeline: &Pipeline, now: Instant) {
        self.failed = false;
        if self.grant.take().is_some() || self.state(pipeline).is_none() {
            return;
        }
        match directory().and_then(|dir| Invite::create(&dir)) {
            Ok(invite) => {
                self.grant = Some(Grant {
                    session: pipeline.session,
                    invite: Some(invite),
                    stream: None,
                    output: chrome::Publisher::since(pipeline.elapsed(now) as i64),
                    last: now,
                })
            }
            Err(_) => self.failed = true,
        }
    }

    pub fn tick(&mut self, pipeline: &Pipeline) -> bool {
        if pipeline.phase != Phase::Live {
            self.failed = false;
            return self.grant.take().is_some();
        }
        let Some(grant) = &mut self.grant else {
            return false;
        };
        if grant.session != pipeline.session {
            self.grant = None;
            return true;
        }
        let waiting = grant.invite.is_some();
        if let Err(reason) = grant.poll(pipeline) {
            self.grant = None;
            self.failed = reason.kind() != io::ErrorKind::ConnectionAborted;
            return true;
        }
        waiting && grant.invite.is_none()
    }
}

impl Grant {
    fn poll(&mut self, pipeline: &Pipeline) -> io::Result<()> {
        if let Some(invite) = &mut self.invite {
            let Some(mut stream) = invite.poll()? else {
                return Ok(());
            };
            writeln!(
                stream,
                "{}",
                json!({"type":"started","target":pipeline.target})
            )?;
            self.stream = Some(stream);
            self.invite = None;
        }
        let stream = self.stream.as_mut().unwrap();
        if !matches!(stream.peek(&mut [0]),Err(e) if e.kind()==io::ErrorKind::WouldBlock) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if self.last.elapsed() >= Duration::from_millis(100) {
            self.last = Instant::now();
            for frame in chrome::publish(pipeline, &mut self.output) {
                writeln!(stream, "{frame}")?;
            }
        }
        Ok(())
    }
}

fn open(ticket: Ticket) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(&(LOCAL, ticket.port).into(), AUTH)?;
    stream.set_read_timeout(Some(AUTH))?;
    stream.write_all(&ticket.secret)?;
    let mut proof = [0; 32];
    stream.read_exact(&mut proof)?;
    if proof != ticket.proof {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}

pub(super) fn relay() -> io::Result<()> {
    use std::io::{BufRead, BufReader};
    let stream = open(read_ticket(&directory()?.join(".chrome-share"))?)?;
    let cancel = stream.try_clone()?;
    std::thread::spawn(move || {
        // EOF or any further command ends the one-way subscription.
        let _ = io::stdin().read(&mut [0]);
        let _ = cancel.shutdown(Shutdown::Both);
    });
    let mut reader = BufReader::new(stream);
    loop {
        let mut bytes = Vec::new();
        if reader
            .by_ref()
            .take(1024 * 1024)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            break;
        }
        chrome::write_frame(&serde_json::from_slice(&bytes)?)?;
    }
    chrome::write_frame(&json!({"type":"stopped"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sharing_excludes_earlier_caption_revisions_and_ends_with_session() {
        use std::io::{BufRead, BufReader};
        use std::sync::{Arc, mpsc};
        let mut pipeline = Pipeline::new(
            Default::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(crate::capture::Silent),
        );
        pipeline.phase = Phase::Live;
        let now = Instant::now();
        pipeline
            .captions
            .ingest(1, 100, 1900, true, "Private words.", vec![], false, now);
        pipeline
            .captions
            .ingest(2, 2500, 3600, true, "New caption.", vec![], false, now);
        let dir = tempfile::tempdir().unwrap();
        let invite = Invite::create(dir.path()).unwrap();
        let ticket = read_ticket(&invite.path).unwrap();
        let mut state = Sharing {
            grant: Some(Grant {
                session: pipeline.session,
                invite: Some(invite),
                stream: None,
                output: chrome::Publisher::since(2000),
                last: now - AUTH,
            }),
            failed: false,
        };
        let host = std::thread::spawn(move || open(ticket).unwrap());
        while !state.tick(&pipeline) {
            assert!(now.elapsed() < AUTH);
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut lines = BufReader::new(host.join().unwrap()).lines();
        let mut next =
            || serde_json::from_str::<serde_json::Value>(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(next()["type"], "started");
        let line = next();
        assert_eq!(line["source_text"], "New caption.");
        assert_eq!(line["revision"], 1);
        pipeline.phase = Phase::Finishing;
        assert!(state.tick(&pipeline));
        assert!(lines.next().is_none());
    }

    #[test]
    fn invite_is_private_single_use_and_rejects_wrong_secret() {
        let dir = tempfile::tempdir().unwrap();
        let mut invite = Invite::create(dir.path()).unwrap();
        let path = invite.path.clone();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        let ticket = read_ticket(&path).unwrap();
        let mut wrong = TcpStream::connect((LOCAL, ticket.port)).unwrap();
        wrong.write_all(&[0; 32]).unwrap();
        assert!(invite.poll().unwrap().is_none());
        drop(wrong);
        let host = std::thread::spawn(move || open(ticket).unwrap());
        let mut server = loop {
            if let Some(stream) = invite.poll().unwrap() {
                break stream;
            }
            assert!(invite.created.elapsed() < AUTH);
            std::thread::sleep(Duration::from_millis(5));
        };
        drop(invite);
        assert!(!path.exists());
        server.write_all(b"ok").unwrap();
        let mut got = [0; 2];
        host.join().unwrap().read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ok");
    }
}
