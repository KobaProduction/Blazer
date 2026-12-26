//! Local activation and import ingress for the Windows desktop session.

use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;
use sha2::{Digest, Sha256};
use vpn_presentation::import::import_link;
use win_custody::{
    ObjectSecurityDescriptor, OwnedSid, PipeAccess, PipeClient, PipeDirection, PipeError,
    PipeServer, PipeWait, Process, ProcessAccess, SecurityDescriptor, current_session_id,
    current_user_sid_string,
};
use windows_dpapi::{Scope, decrypt_data, encrypt_data};
use zeroize::Zeroizing;

const MAX_URI_BYTES: usize = 96 * 1024;
const MAX_FRAME_BYTES: usize = 100 * 1024;
const WRITE_CHUNK_BYTES: usize = 16 * 1024;
const MAX_PENDING: usize = 8;
const NONCE_BYTES: usize = 16;
const REQUEST: &[u8] = b"Blazer desktop import request v1";
const ACK: &[u8] = b"Blazer desktop import acknowledgement v1";
const LISTEN_SLICE: Duration = Duration::from_millis(100);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(1);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(3);

pub enum WindowRequest {
    Activate,
    Import(String),
}

impl WindowRequest {
    pub fn from_uri(uri: &str) -> Option<Self> {
        (uri.len() <= MAX_URI_BYTES && import_link(uri).is_some())
            .then(|| Self::Import(uri.to_owned()))
    }

    fn payload(&self) -> &[u8] {
        match self {
            Self::Activate => &[],
            Self::Import(uri) => uri.as_bytes(),
        }
    }
}

pub struct ImportHandoff {
    pending: Arc<Mutex<Pending>>,
    worker: Option<JoinHandle<PipeServer>>,
    _reservation: Option<PipeServer>,
}

#[derive(Default)]
struct Pending {
    requests: VecDeque<WindowRequest>,
    context: Option<egui::Context>,
    closed: bool,
}

impl ImportHandoff {
    /// Reserves the desktop session before the caller starts the client or forwards to its owner.
    pub fn start(data_dir: &Path, initial: WindowRequest) -> io::Result<Option<Self>> {
        let sid = current_user_sid_string()?;
        let session = current_session_id()?;
        let catalog = catalog_identity(data_dir)?;
        let name = format!(r"\\.\pipe\Blazer.Desktop.{sid}.{session}.{catalog}");
        let security = SecurityDescriptor::from_sddl(&format!("O:{sid}D:P(A;;GRGW;;;{sid})"))?;
        let server = match PipeServer::create(&name, PipeDirection::Duplex, &security) {
            Ok(server) => server,
            // FILE_FLAG_FIRST_PIPE_INSTANCE reports access denied when the name is taken.
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                forward(&name, &sid, session, &initial)?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Self::listen(server, session, initial).map(Some)
    }

    fn listen(server: PipeServer, session: u32, initial: WindowRequest) -> io::Result<Self> {
        let mut inbox = Pending::default();
        if matches!(&initial, WindowRequest::Import(_)) {
            inbox.requests.push_back(initial);
        }
        let pending = Arc::new(Mutex::new(inbox));
        let inbox = Arc::clone(&pending);
        let worker = thread::Builder::new()
            .name("blazer-import".into())
            .spawn(move || serve(server, session, &inbox))?;
        Ok(Self {
            pending,
            worker: Some(worker),
            _reservation: None,
        })
    }

    pub fn attach(&self, context: &egui::Context) {
        self.pending.lock().unwrap().context = Some(context.clone());
        context.request_repaint();
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.lock().unwrap().requests.is_empty()
    }

    pub fn take(&self) -> Option<WindowRequest> {
        self.pending.lock().unwrap().requests.pop_front()
    }

    pub fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            {
                let mut pending = self.pending.lock().unwrap();
                pending.closed = true;
                pending.context = None;
                pending.requests.clear();
            }
            // Keep the name reserved until the owning window finishes client shutdown.
            self._reservation = worker.join().ok();
        }
    }
}

pub(super) fn catalog_identity(path: &Path) -> io::Result<String> {
    std::fs::create_dir_all(path)?;
    let canonical = std::fs::canonicalize(path)?;
    let mut digest = Sha256::new();
    for unit in canonical.as_os_str().encode_wide() {
        digest.update(unit.to_le_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}

impl Drop for ImportHandoff {
    fn drop(&mut self) {
        self.stop();
    }
}

fn forward(name: &str, sid: &str, session: u32, request: &WindowRequest) -> io::Result<()> {
    let deadline = Instant::now() + FORWARD_TIMEOUT;
    let client = PipeClient::open(name, PipeAccess::ReadWrite, deadline, LISTEN_SLICE)?;
    check_deadline(deadline)?;
    verify_owner(&client, sid)?;
    let server = session_peer(client.server_process_id()?, session)?;
    let deadline = deadline.min(Instant::now() + EXCHANGE_TIMEOUT);
    let wait = PipeWait::until(deadline).with_peer(&server);
    let mut nonce = [0; NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| io::Error::other("could not generate import nonce"))?;
    let mut plaintext = Zeroizing::new(Vec::with_capacity(nonce.len() + request.payload().len()));
    plaintext.extend_from_slice(&nonce);
    plaintext.extend_from_slice(request.payload());
    let frame = protect(&plaintext, REQUEST)?;
    write_frame(&frame, deadline, |chunk| client.write_all(chunk, &wait))?;
    let acknowledgement = read_frame(deadline, |buffer| client.read(buffer, &wait))?;
    verify_acknowledgement(&acknowledgement, &nonce)?;
    check_deadline(deadline)?;
    Ok(())
}

fn verify_acknowledgement(acknowledgement: &[u8], nonce: &[u8; NONCE_BYTES]) -> io::Result<()> {
    if decrypt_data(acknowledgement, Scope::User, Some(ACK))
        .ok()
        .as_deref()
        != Some(nonce.as_slice())
    {
        return Err(invalid_frame());
    }
    Ok(())
}

pub(super) fn verify_owner(client: &PipeClient, sid: &str) -> io::Result<()> {
    let expected = OwnedSid::from_string(sid)?;
    let descriptor = ObjectSecurityDescriptor::query_kernel_object(client)?;
    if descriptor
        .owner()
        .map_err(io::Error::other)?
        .matches(&expected)
    {
        return Ok(());
    }
    Err(io::Error::new(
        ErrorKind::PermissionDenied,
        "unexpected import pipe owner",
    ))
}

pub(super) fn session_peer(pid: u32, session: u32) -> io::Result<Process> {
    let peer = Process::open(pid, ProcessAccess::QueryLimitedAndSynchronize)?;
    if peer.session_id()? == session {
        return Ok(peer);
    }
    Err(io::Error::new(
        ErrorKind::PermissionDenied,
        "unexpected import pipe session",
    ))
}

fn serve(server: PipeServer, session: u32, pending: &Mutex<Pending>) -> PipeServer {
    while !pending.lock().unwrap().closed {
        match server.connect(&PipeWait::within(LISTEN_SLICE)) {
            Ok(()) => {
                let _ = accept(&server, session, pending);
            }
            Err(PipeError::TimedOut) => continue,
            Err(_) => {
                // A client can close before the listener observes the connection.
                thread::sleep(LISTEN_SLICE);
            }
        }
        let _ = server.disconnect();
    }
    server
}

fn accept(server: &PipeServer, session: u32, pending: &Mutex<Pending>) -> io::Result<()> {
    let deadline = Instant::now() + EXCHANGE_TIMEOUT;
    let peer = session_peer(server.client_process_id()?, session)?;
    let wait = PipeWait::until(deadline).with_peer(&peer);
    let frame = read_frame(deadline, |buffer| server.read(buffer, &wait))?;
    let (acknowledgement, request) = decode_request(&frame)?;
    let context = enqueue(pending, deadline, request)?;
    let written = write_frame(&acknowledgement, deadline, |chunk| {
        server.write_all(chunk, &wait)
    });
    if let Some(context) = context {
        context.request_repaint();
    }
    written?;
    // DisconnectNamedPipe would discard unread bytes. Wait for the acknowledged client to close.
    let _ = pipe_io(deadline, || server.read(&mut [0], &wait));
    Ok(())
}

fn decode_request(frame: &[u8]) -> io::Result<(Vec<u8>, WindowRequest)> {
    let request = Zeroizing::new(
        decrypt_data(frame, Scope::User, Some(REQUEST)).map_err(|_| invalid_frame())?,
    );
    let (nonce, uri) = request
        .split_at_checked(NONCE_BYTES)
        .ok_or_else(invalid_frame)?;
    let request = if uri.is_empty() {
        WindowRequest::Activate
    } else {
        let uri = std::str::from_utf8(uri).map_err(|_| invalid_frame())?;
        WindowRequest::from_uri(uri).ok_or_else(invalid_frame)?
    };
    let acknowledgement = protect(nonce, ACK)?;
    Ok((acknowledgement, request))
}

fn enqueue(
    pending: &Mutex<Pending>,
    deadline: Instant,
    request: WindowRequest,
) -> io::Result<Option<egui::Context>> {
    let mut pending = pending.lock().unwrap();
    check_deadline(deadline)?;
    if pending.closed || pending.requests.len() >= MAX_PENDING {
        return Err(io::Error::new(
            ErrorKind::WouldBlock,
            "import queue unavailable",
        ));
    }
    pending.requests.push_back(request);
    Ok(pending.context.clone())
}

pub(super) fn protect(plaintext: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
    let ciphertext =
        encrypt_data(plaintext, Scope::User, Some(purpose)).map_err(|_| invalid_frame())?;
    if ciphertext.is_empty() || ciphertext.len() > MAX_FRAME_BYTES {
        return Err(invalid_frame());
    }
    let mut frame = Vec::with_capacity(4 + ciphertext.len());
    let length = u32::try_from(ciphertext.len()).map_err(|_| invalid_frame())?;
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&ciphertext);
    Ok(frame)
}

pub(super) fn read_frame(
    deadline: Instant,
    mut read: impl FnMut(&mut [u8]) -> Result<usize, PipeError>,
) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    read_exact(deadline, &mut read, &mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(invalid_frame());
    }
    let mut ciphertext = vec![0; length];
    read_exact(deadline, &mut read, &mut ciphertext)?;
    Ok(ciphertext)
}

fn read_exact(
    deadline: Instant,
    mut read: impl FnMut(&mut [u8]) -> Result<usize, PipeError>,
    mut buffer: &mut [u8],
) -> io::Result<()> {
    while !buffer.is_empty() {
        let count = pipe_io(deadline, || read(buffer))?;
        if count == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        buffer = &mut buffer[count..];
    }
    Ok(())
}

pub(super) fn write_frame(
    frame: &[u8],
    deadline: Instant,
    mut write: impl FnMut(&[u8]) -> Result<(), PipeError>,
) -> io::Result<()> {
    for chunk in frame.chunks(WRITE_CHUNK_BYTES) {
        pipe_io(deadline, || write(chunk))?;
    }
    Ok(())
}

fn pipe_io<T>(
    deadline: Instant,
    operation: impl FnOnce() -> Result<T, PipeError>,
) -> Result<T, PipeError> {
    check_deadline(deadline)?;
    let result = operation();
    check_deadline(deadline)?;
    result
}

fn check_deadline(deadline: Instant) -> Result<(), PipeError> {
    if Instant::now() >= deadline {
        return Err(PipeError::TimedOut);
    }
    Ok(())
}

pub(super) fn invalid_frame() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid Windows import handoff")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_partial_io_rejects_an_expired_deadline_even_on_synchronous_completion() {
        let result = pipe_io(Instant::now(), || -> Result<(), PipeError> {
            panic!("started I/O after the deadline");
        });
        assert!(matches!(result, Err(PipeError::TimedOut)));

        let deadline = Instant::now() + Duration::from_millis(100);
        let result = read_exact(
            deadline,
            |buffer| {
                buffer[0] = 1;
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                Ok(1)
            },
            &mut [0; 2],
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::TimedOut);
    }
}
