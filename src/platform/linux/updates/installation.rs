use std::convert::Infallible;
use std::ffi::{CString, OsStr};
use std::fs::{self, File, Metadata, Permissions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{self as at, AtFlags, Mode, OFlags};
use rustix::process::{geteuid, getuid};
use sha2::{Digest, Sha256};
use vpn_infrastructure::app_updates::ReleaseAsset;

#[cfg(test)]
mod tests;

const EXECUTABLE: &str = "blazer-linux";
const PREVIOUS: &str = "blazer-linux.previous";
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;
const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);

pub(super) struct ManagedInstall {
    directory: File,
    executable: PathBuf,
    original: Inode,
}

#[derive(Eq, PartialEq)]
struct Inode(u64, u64);

impl Inode {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self(metadata.dev(), metadata.ino()))
    }
}

impl ManagedInstall {
    pub(super) fn current(nightly: bool) -> io::Result<Arc<Self>> {
        let uid = geteuid();
        if uid.is_root() || uid != getuid() {
            return Err(invalid("self-updates require an unprivileged user"));
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| invalid("HOME is unset"))?;
        let channel = if nightly { "nightly" } else { "stable" };
        let directory = home.join(".local/lib/blazer").join(channel);
        if std::env::current_exe()? != directory.join(EXECUTABLE) {
            return Err(invalid(
                "the running binary is outside the user channel directory",
            ));
        }
        Self::open(&directory, &File::open("/proc/self/exe")?)
    }

    fn open(path: &Path, running: &File) -> io::Result<Arc<Self>> {
        let directory = open_private_directory(path)?;
        let managed = Arc::new(Self {
            directory,
            executable: path.join(EXECUTABLE),
            original: Inode::read(running)?,
        });
        managed.validate_original()?;
        Ok(managed)
    }

    pub(super) fn ensure_current(&self) -> Result<(), String> {
        self.validate_original()
            .map_err(|error| format!("ManagedInstallationRequired: {error}"))
    }

    fn validate_original(&self) -> io::Result<()> {
        let path = self
            .executable
            .parent()
            .ok_or_else(|| invalid("missing installation directory"))?;
        if Inode::read(&open_private_directory(path)?)? != Inode::read(&self.directory)? {
            return Err(invalid(
                "the managed directory changed while Blazer was running",
            ));
        }
        let current = private_file(&self.directory, EXECUTABLE, 0o700)?;
        if Inode::read(&current)? != self.original {
            return Err(invalid(
                "the managed executable changed while Blazer was running",
            ));
        }
        Ok(())
    }

    fn lock(&self) -> io::Result<File> {
        let lock = File::from(at::openat(
            &self.directory,
            ".update.lock",
            READ_FLAGS | OFlags::RDWR | OFlags::CREATE,
            Mode::RUSR | Mode::WUSR,
        )?);
        validate_file(&lock.metadata()?, 0o600)?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(lock)
    }

    fn save_previous(&self) -> io::Result<()> {
        match private_file(&self.directory, PREVIOUS, 0o700) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let scratch = random_leaf()?;
        at::linkat(
            &self.directory,
            EXECUTABLE,
            &self.directory,
            &scratch,
            AtFlags::empty(),
        )?;
        let result = at::renameat(&self.directory, &scratch, &self.directory, PREVIOUS);
        let _ = at::unlinkat(&self.directory, &scratch, AtFlags::empty());
        result?;
        self.directory.sync_all()
    }

    fn clear_interrupted_staging(&self) -> io::Result<()> {
        let descriptor = format!("/proc/self/fd/{}", self.directory.as_raw_fd());
        for entry in fs::read_dir(descriptor)? {
            let name = entry?.file_name();
            if !is_staging_leaf(&name) {
                continue;
            }
            if private_file(&self.directory, &name, 0o600).is_ok()
                || private_file(&self.directory, &name, 0o700).is_ok()
            {
                at::unlinkat(&self.directory, &name, AtFlags::empty())?;
            }
        }
        Ok(())
    }
}

fn open_private_directory(path: &Path) -> io::Result<File> {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(invalid("user installation path must be absolute"));
    }
    let flags = READ_FLAGS | OFlags::DIRECTORY;
    let mut directory = File::from(at::open("/", flags, Mode::empty())?);
    for component in components {
        let Component::Normal(name) = component else {
            return Err(invalid("unexpected path component in user installation"));
        };
        directory = File::from(at::openat(&directory, name, flags, Mode::empty())?);
        if !trusted_parent(&directory.metadata()?) {
            return Err(invalid("unsafe parent of the user installation"));
        }
    }
    let metadata = directory.metadata()?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o7777 != 0o700 {
        return Err(invalid(
            "the channel directory must be owned by the user with mode 0700",
        ));
    }
    Ok(directory)
}

fn trusted_parent(metadata: &Metadata) -> bool {
    let mode = metadata.mode();
    let owner = metadata.uid();
    (owner == 0 || owner == geteuid().as_raw())
        && (mode & 0o022 == 0 || (owner == 0 && mode & 0o1000 != 0))
}

fn private_file(dir: &File, name: impl AsRef<OsStr>, mode: u32) -> io::Result<File> {
    let file = File::from(at::openat(dir, name.as_ref(), READ_FLAGS, Mode::empty())?);
    validate_file(&file.metadata()?, mode)?;
    Ok(file)
}

fn validate_file(metadata: &Metadata, mode: u32) -> io::Result<()> {
    if !metadata.is_file()
        || metadata.uid() != geteuid().as_raw()
        || metadata.mode() & 0o7777 != mode
    {
        return Err(invalid(
            "update file is not a private user-owned regular file",
        ));
    }
    Ok(())
}

fn random_leaf() -> io::Result<String> {
    let mut entropy = [0; 16];
    getrandom::fill(&mut entropy).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(format!(".update-{:032x}", u128::from_le_bytes(entropy)))
}

fn is_staging_leaf(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(".update-"))
        .is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

pub(super) struct StagedBinary {
    installed: Arc<ManagedInstall>,
    lock: File,
    name: String,
    file: File,
    size: u64,
    digest: String,
}

impl StagedBinary {
    pub(super) fn download(
        installed: &Arc<ManagedInstall>,
        asset: &ReleaseAsset,
        body: impl Read,
        progress: impl FnMut(u64),
    ) -> Result<Self, String> {
        Self::write(installed, asset.size, &asset.sha256, body, progress)
            .map_err(|error| format!("LinuxUpdateDownload: {error}"))
    }

    fn write(
        installed: &Arc<ManagedInstall>,
        size: u64,
        digest: &str,
        body: impl Read,
        progress: impl FnMut(u64),
    ) -> io::Result<Self> {
        if !(1..=MAX_BINARY_BYTES).contains(&size) || digest.len() != 64 {
            return Err(invalid("invalid update size or SHA-256"));
        }
        let lock = installed.lock()?;
        installed.validate_original()?;
        installed.clear_interrupted_staging()?;
        let name = random_leaf()?;
        let file = File::from(at::openat(
            &installed.directory,
            &name,
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let mut staged = Self {
            installed: Arc::clone(installed),
            lock,
            name,
            file,
            size,
            digest: digest.to_owned(),
        };
        let reader = DownloadReader {
            body,
            progress,
            received: 0,
        };
        if io::copy(&mut reader.take(size + 1), &mut staged.file)? != size {
            return Err(invalid(
                "downloaded executable size differs from the manifest",
            ));
        }
        staged.verify()?;
        staged.file.set_permissions(Permissions::from_mode(0o700))?;
        staged.file.sync_all()?;
        staged.file = staged.open_named()?;
        Ok(staged)
    }

    fn open_named(&self) -> io::Result<File> {
        let named = private_file(&self.installed.directory, &self.name, 0o700)?;
        if Inode::read(&named)? != Inode::read(&self.file)? {
            return Err(invalid("staged executable inode changed"));
        }
        Ok(named)
    }

    fn verify(&mut self) -> io::Result<()> {
        let mut elf = [0; 20];
        self.file.seek(SeekFrom::Start(0))?;
        self.file.read_exact(&mut elf)?;
        if &elf[..6] != b"\x7fELF\x02\x01" || elf[18..20] != [0x3e, 0] {
            return Err(invalid("update payload must be a Linux x86-64 ELF"));
        }
        self.file.seek(SeekFrom::Start(0))?;
        let mut hasher = Sha256::new();
        let copied = io::copy(&mut (&self.file).take(self.size + 1), &mut hasher)?;
        if copied != self.size || format!("{:x}", hasher.finalize()) != self.digest {
            return Err(invalid("staged executable SHA-256 or size mismatch"));
        }
        Ok(())
    }

    pub(super) fn replace(mut self) -> Result<ReplacedBinary, String> {
        self.swap()
            .map_err(|error| format!("LinuxUpdateInstall: {error}"))
    }

    fn swap(&mut self) -> io::Result<ReplacedBinary> {
        let lock = self.lock.try_clone()?;
        self.installed.validate_original()?;
        self.verify()?;
        let executable = self.open_named()?;
        self.installed.save_previous()?;
        let dir = &self.installed.directory;
        at::renameat(dir, &self.name, dir, EXECUTABLE)?;
        let mut replacement = ReplacedBinary {
            installed: Arc::clone(&self.installed),
            executable,
            _lock: lock,
        };
        if let Err(error) = dir.sync_all() {
            return Err(io::Error::other(replacement.restart_error(error)));
        }
        Ok(replacement)
    }
}

impl Drop for StagedBinary {
    fn drop(&mut self) {
        let _ = at::unlinkat(&self.installed.directory, &self.name, AtFlags::empty());
    }
}

struct DownloadReader<R, F> {
    body: R,
    progress: F,
    received: u64,
}

impl<R: Read, F: FnMut(u64)> Read for DownloadReader<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.body.read(buffer)?;
        self.received += read as u64;
        (self.progress)(self.received);
        Ok(read)
    }
}

pub(super) struct ReplacedBinary {
    installed: Arc<ManagedInstall>,
    executable: File,
    _lock: File,
}

impl ReplacedBinary {
    pub(super) fn restart(&mut self) -> Result<(), String> {
        let Err(error) = self.exec_verified();
        Err(self.restart_error(error))
    }

    fn exec_verified(&self) -> io::Result<Infallible> {
        let argv = [CString::new(
            self.installed.executable.as_os_str().as_bytes(),
        )?];
        let env = std::env::vars_os()
            .map(|(mut name, value)| {
                name.push("=");
                name.push(value);
                CString::new(name.into_vec())
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Execute the verified descriptor directly. ENOEXEC must return here for rollback.
        nix::unistd::fexecve(&self.executable, &argv, &env)
            .map_err(|error| io::Error::from_raw_os_error(error as i32))
    }

    fn restart_error(&mut self, error: io::Error) -> String {
        match self.restore() {
            Ok(()) => format!("LinuxUpdateRestart: {error}; previous executable restored"),
            Err(recovery) => format!("LinuxUpdateRestart: {error}; recovery failed: {recovery}"),
        }
    }

    pub(super) fn restore(&mut self) -> Result<(), String> {
        self.restore_previous()
            .map_err(|error| format!("LinuxUpdateRecovery: {error}"))
    }

    fn restore_previous(&self) -> io::Result<()> {
        let dir = &self.installed.directory;
        let active = private_file(dir, EXECUTABLE, 0o700)?;
        let previous = private_file(dir, PREVIOUS, 0o700)?;
        if Inode::read(&active)? != Inode::read(&self.executable)?
            || Inode::read(&previous)? != self.installed.original
        {
            return Err(invalid(
                "the managed executable or its backup changed during restart",
            ));
        }
        at::renameat(dir, PREVIOUS, dir, EXECUTABLE)?;
        dir.sync_all()
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
