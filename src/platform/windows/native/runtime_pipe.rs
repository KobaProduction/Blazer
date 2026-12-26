//! Per-user, per-session control of the existing catalog owner.
use super::import_handoff::{
    catalog_identity, invalid_frame, protect, read_frame, session_peer, verify_owner, write_frame,
};
use client_core::RuntimeControl;
use std::{
    ffi::OsString,
    io,
    path::Path,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use win_custody::{
    PipeAccess, PipeClient, PipeDirection, PipeServer, PipeWait, SecurityDescriptor,
    current_session_id, current_user_sid_string,
};
use windows_dpapi::{Scope, decrypt_data};
use zeroize::Zeroizing;

const REQUEST: &[u8] = b"Blazer runtime command v1";
const RESPONSE: &[u8] = b"Blazer runtime result v1";
const SLICE: Duration = Duration::from_millis(100);
const TIMEOUT: Duration = Duration::from_secs(50);

fn name(path: &Path, sid: &str, session: u32) -> io::Result<String> {
    Ok(format!(
        r"\\.\pipe\Blazer.Runtime.{sid}.{session}.{}",
        catalog_identity(path)?
    ))
}

pub struct Server(Arc<AtomicBool>, Option<thread::JoinHandle<()>>);

impl Server {
    pub fn start(path: &Path, control: RuntimeControl) -> io::Result<Self> {
        let sid = current_user_sid_string()?;
        let session = current_session_id()?;
        let security = SecurityDescriptor::from_sddl(&format!("O:{sid}D:P(A;;GRGW;;;{sid})"))?;
        let server = PipeServer::create(
            &name(path, &sid, session)?,
            PipeDirection::Duplex,
            &security,
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let worker = thread::Builder::new()
            .name("blazer-runtime".into())
            .spawn(move || listen(server, session, control, done))?;
        Ok(Self(stop, Some(worker)))
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        if let Some(worker) = self.1.take() {
            let _ = worker.join();
        }
    }
}

fn listen(server: PipeServer, session: u32, control: RuntimeControl, done: Arc<AtomicBool>) {
    while !done.load(Ordering::Acquire) {
        if server.connect(&PipeWait::within(SLICE)).is_ok() {
            let _ = serve(&server, session, &control);
        }
        let _ = server.disconnect();
    }
}

fn serve(server: &PipeServer, session: u32, control: &RuntimeControl) -> io::Result<()> {
    let peer = session_peer(server.client_process_id()?, session)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let wait = PipeWait::until(deadline).with_peer(&peer);
    let frame = read_frame(deadline, |b| server.read(b, &wait))?;
    let payload = Zeroizing::new(
        decrypt_data(&frame, Scope::User, Some(REQUEST)).map_err(|_| invalid_frame())?,
    );
    let (nonce, request) = payload.split_at_checked(16).ok_or_else(invalid_frame)?;
    let answer = control.execute(std::str::from_utf8(request).map_err(|_| invalid_frame())?);
    let frame = protect(&[nonce, answer.as_bytes()].concat(), RESPONSE)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let wait = PipeWait::until(deadline).with_peer(&peer);
    write_frame(&frame, deadline, |c| server.write_all(c, &wait))?;
    let _ = server.read(&mut [0], &wait);
    Ok(())
}

pub fn command(path: &Path, args: impl Iterator<Item = OsString>) -> ExitCode {
    match RuntimeControl::request(args, io::stdin().lock()).and_then(|request| send(path, &request))
    {
        Ok(reply) => {
            println!("{reply}");
            if reply.starts_with("error=") {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            eprintln!("runtime: {error}");
            ExitCode::FAILURE
        }
    }
}

fn send(path: &Path, request: &str) -> io::Result<String> {
    let sid = current_user_sid_string()?;
    let session = current_session_id()?;
    let client = PipeClient::open(
        &name(path, &sid, session)?,
        PipeAccess::ReadWrite,
        Instant::now() + Duration::from_secs(2),
        SLICE,
    )?;
    verify_owner(&client, &sid)?;
    let peer = session_peer(client.server_process_id()?, session)?;
    let deadline = Instant::now() + TIMEOUT;
    let wait = PipeWait::until(deadline).with_peer(&peer);
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| invalid_frame())?;
    let frame = protect(&[&nonce[..], request.as_bytes()].concat(), REQUEST)?;
    write_frame(&frame, deadline, |c| client.write_all(c, &wait))?;
    let response = read_frame(deadline, |b| client.read(b, &wait))?;
    decode_response(&response, &nonce)
}

fn decode_response(response: &[u8], nonce: &[u8]) -> io::Result<String> {
    let bytes = decrypt_data(response, Scope::User, Some(RESPONSE)).map_err(|_| invalid_frame())?;
    let text = bytes.strip_prefix(nonce).ok_or_else(invalid_frame)?;
    String::from_utf8(text.to_owned()).map_err(|_| invalid_frame())
}
