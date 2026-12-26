//! The socket lives in the same private directory as the locked catalog.
use client_core::RuntimeControl;
use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const NAME: &str = "blazer-runtime.sock";

fn endpoint(directory: PathBuf) -> io::Result<PathBuf> {
    let owner = fs::symlink_metadata(&directory)?.uid();
    if owner != fs::metadata("/proc/self")?.uid() {
        return Err(io::Error::other("unexpected catalog owner"));
    }
    Ok(directory.join(NAME))
}

pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(directory: PathBuf, control: RuntimeControl) -> io::Result<Self> {
        let path = endpoint(directory)?;
        let listener = bind_runtime(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let worker = thread::Builder::new()
            .name("blazer-runtime".into())
            .spawn(move || accept_requests(listener, control, done))?;
        Ok(Self {
            path,
            stop,
            worker: Some(worker),
        })
    }
}
fn bind_runtime(path: &std::path::Path) -> io::Result<UnixListener> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_socket()
            || UnixStream::connect(path)
                .err()
                .is_none_or(|e| e.kind() != io::ErrorKind::ConnectionRefused)
        {
            return Err(io::Error::other("runtime socket in use"));
        }
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}
fn accept_requests(listener: UnixListener, control: RuntimeControl, done: Arc<AtomicBool>) {
    while !done.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((socket, _)) => {
                let _ = serve(socket, &control);
            }
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn serve(mut stream: UnixStream, control: &RuntimeControl) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut request = zeroize::Zeroizing::new(String::new());
    (&stream).take(65793).read_to_string(&mut request)?;
    if request.len() > 65792 {
        return Err(io::Error::other("oversized request"));
    }
    stream.write_all(control.execute(&request).as_bytes())
}

pub fn command(args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let request = zeroize::Zeroizing::new(RuntimeControl::request(args, io::stdin().lock())?);
    let path = endpoint(
        crate::app::data_directory().map_err(|_| io::Error::other("catalog unavailable"))?,
    )?;
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(50)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(request.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = String::new();
    stream.take(4096).read_to_string(&mut reply)?;
    if reply.is_empty() || reply.starts_with("error=") {
        return Err(io::Error::other(format!("runtime request failed: {reply}")).into());
    }
    println!("{reply}");
    Ok(())
}
