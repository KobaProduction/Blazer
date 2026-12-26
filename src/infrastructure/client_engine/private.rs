#[cfg(windows)]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt as _;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(windows)]
use win_custody::{SecurityDescriptor, current_user_sid_string};

use vpn_domain::client::ClientError;

#[cfg(windows)]
pub(super) const RUNTIME_EXECUTABLE: &str = "engine.exe";
#[cfg(not(windows))]
pub(super) const RUNTIME_EXECUTABLE: &str = "engine";

pub(super) struct PrivateDirectory(pub(super) PathBuf, #[cfg(windows)] Option<File>);

pub(super) const RUNTIME_PROFILE: &str = "profile.json";

impl PrivateDirectory {
    pub(super) fn create(data_directory: &Path) -> Result<Self, ClientError> {
        let base = data_directory.join("runtime");
        fs::create_dir_all(&base).map_err(|_| ClientError::StorageUnavailable)?;
        reject_reparse(&base)?;
        let base = base
            .canonicalize()
            .map_err(|_| ClientError::StorageUnavailable)?;
        let path = base.join(format!("engine-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(|_| ClientError::StorageUnavailable)?;
        reject_reparse(&path)?;
        let owned = Self(
            path,
            #[cfg(windows)]
            None,
        );
        make_private(&owned.0)?;
        Ok(owned)
    }

    pub(super) fn write_profile(&mut self, document: &[u8]) -> Result<PathBuf, ClientError> {
        let path = self.0.join(RUNTIME_PROFILE);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            // Windows removes the profile when its last handle closes, even if Blazer exits
            // without running Drop. BlazeCore readers share delete access.
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        }
        let mut file = options.open(&path).map_err(|_| ClientError::StorageWrite)?;
        file.write_all(document)
            .and_then(|()| file.sync_all())
            .map_err(|_| ClientError::StorageWrite)?;
        #[cfg(windows)]
        {
            self.1 = Some(file);
        }
        Ok(path)
    }

    pub(super) fn release_profile(&mut self) -> Result<(), ClientError> {
        #[cfg(windows)]
        {
            drop(self.1.take());
            match fs::symlink_metadata(self.0.join(RUNTIME_PROFILE)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(ClientError::StorageWrite),
            }
        }
        #[cfg(not(windows))]
        fs::remove_file(self.0.join(RUNTIME_PROFILE)).map_err(|_| ClientError::StorageWrite)
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.1.take());
        // Only remove known files in our uniquely created, non-reparse directory.
        if reject_reparse(&self.0).is_err() {
            return;
        }
        for filename in [RUNTIME_EXECUTABLE, RUNTIME_PROFILE] {
            let _ = fs::remove_file(self.0.join(filename));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(windows)]
fn reject_reparse(path: &Path) -> Result<(), ClientError> {
    use std::os::windows::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path).map_err(|_| ClientError::StorageUnavailable)?;
    if metadata.file_attributes() & 0x400 != 0 {
        Err(ClientError::StorageUnavailable)
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn reject_reparse(path: &Path) -> Result<(), ClientError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| ClientError::StorageUnavailable)?;
    if metadata.file_type().is_symlink() {
        Err(ClientError::StorageUnavailable)
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn make_private(path: &Path) -> Result<(), ClientError> {
    // The API can also reset descendants, so only apply it to our empty directory.
    if fs::read_dir(path)
        .map_err(|_| ClientError::StorageUnavailable)?
        .next()
        .is_some()
    {
        return Err(ClientError::StorageUnavailable);
    }
    let sid = current_user_sid_string().map_err(|_| ClientError::StorageUnavailable)?;
    let mut sddl = String::from("D:P(A;OICI;FA;;;SY)");
    if sid != "S-1-5-18" {
        sddl.push_str(&format!("(A;OICI;FA;;;{sid})"));
    }
    SecurityDescriptor::from_sddl(&sddl)
        .and_then(|descriptor| descriptor.apply_to_tree(path, true))
        .map_err(|_| ClientError::StorageUnavailable)
}

#[cfg(not(windows))]
fn make_private(path: &Path) -> Result<(), ClientError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| ClientError::StorageUnavailable)
}

#[cfg(windows)]
pub(super) fn hidden_command(path: &Path) -> Command {
    let mut command = Command::new(path);
    command.creation_flags(0x08000000);
    command
}

#[cfg(not(windows))]
pub(super) fn hidden_command(path: &Path) -> Command {
    Command::new(path)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const CHILD_DIRECTORY: &str = "BLAZER_TEST_RUNTIME_PROFILE_DIRECTORY";
    const ABRUPT_EXIT: i32 = 57;
    fn run_child(root: &Path) {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "client_engine::private::tests::windows_releases_runtime_profile_after_abrupt_owner_exit",
            ])
            .env(CHILD_DIRECTORY, root)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(ABRUPT_EXIT));
    }
    fn check_entries(live: &PrivateDirectory, live_profile: &Path) {
        let entries = fs::read_dir(live.0.parent().unwrap())
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            let profile = entry.path().join(RUNTIME_PROFILE);
            if profile == live_profile {
                assert_eq!(fs::read(&profile).unwrap(), b"live fixture");
            } else {
                assert_eq!(
                    fs::metadata(profile).unwrap_err().kind(),
                    std::io::ErrorKind::NotFound
                );
            }
        }
    }
    #[test]
    fn windows_releases_runtime_profile_after_abrupt_owner_exit() {
        if let Some(root) = std::env::var_os(CHILD_DIRECTORY) {
            let mut directory = PrivateDirectory::create(Path::new(&root)).unwrap();
            let path = directory.write_profile(b"child fixture").unwrap();
            assert_eq!(fs::read(path).unwrap(), b"child fixture");
            std::process::exit(ABRUPT_EXIT);
        }

        let root = tempfile::tempdir().unwrap();
        let mut live = PrivateDirectory::create(root.path()).unwrap();
        let live_profile = live.write_profile(b"live fixture").unwrap();
        run_child(root.path());
        check_entries(&live, &live_profile);
        drop(live);
        assert!(!live_profile.exists());
    }
}
