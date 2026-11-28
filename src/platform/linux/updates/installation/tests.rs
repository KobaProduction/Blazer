use super::*;
use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::process::Command;
use vpn_infrastructure::app_updates::{Platform, with_update_fixture};

const EXEC_FIXTURE: &str = "BLAZER_TEST_LINUX_UPDATE_EXEC";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(random_leaf().unwrap());
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let fixture = Self(path);
        fs::write(fixture.0.join(EXECUTABLE), b"old client").unwrap();
        fs::set_permissions(fixture.0.join(EXECUTABLE), Permissions::from_mode(0o700)).unwrap();
        fs::write(fixture.0.join("blazecore"), b"approved core").unwrap();
        fs::write(fixture.0.join("catalog.sealed"), b"catalog").unwrap();
        fixture
    }

    fn managed(&self) -> Arc<ManagedInstall> {
        managed(&self.0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn managed(path: &Path) -> Arc<ManagedInstall> {
    ManagedInstall::open(path, &File::open(path.join(EXECUTABLE)).unwrap()).unwrap()
}

fn stage(installation: &Arc<ManagedInstall>, bytes: &[u8]) -> StagedBinary {
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    StagedBinary::write(installation, bytes.len() as u64, &sha256, bytes, |_| {}).unwrap()
}

fn fixture_elf() -> Vec<u8> {
    let mut header = b"\x7fELF\x02\x01".to_vec();
    header.resize(20, 0);
    header[18] = 0x3e;
    header
}

#[test]
fn invalid_download_or_changed_installation_leaves_existing_client_available() {
    let fixture = Fixture::new();
    let managed = fixture.managed();
    let bytes = fixture_elf();
    let size = bytes.len() as u64;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let bad_digest = "0".repeat(64);
    let orphan = fixture.0.join(random_leaf().unwrap());
    fs::write(&orphan, b"interrupted download").unwrap();
    fs::set_permissions(&orphan, Permissions::from_mode(0o600)).unwrap();
    assert!(StagedBinary::write(&managed, size, &bad_digest, &bytes[..], |_| {}).is_err());
    assert!(StagedBinary::write(&managed, size - 1, &digest, &bytes[..], |_| {}).is_err());
    assert!(StagedBinary::write(&managed, size + 1, &digest, &bytes[..], |_| {}).is_err());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 4);
    assert_eq!(fs::read(fixture.0.join(EXECUTABLE)).unwrap(), b"old client");

    let candidate = stage(&managed, &bytes);
    fs::rename(fixture.0.join(EXECUTABLE), fixture.0.join("moved-client")).unwrap();
    symlink("catalog.sealed", fixture.0.join(EXECUTABLE)).unwrap();
    assert!(candidate.replace().is_err());
    assert_eq!(
        fs::read(fixture.0.join("catalog.sealed")).unwrap(),
        b"catalog"
    );
    assert_eq!(
        fs::read(fixture.0.join("moved-client")).unwrap(),
        b"old client"
    );
}

#[test]
fn tampered_http_download_keeps_the_installed_client() {
    let fixture = Fixture::new();
    let managed = fixture.managed();
    let bytes = fs::read("/bin/false").unwrap();
    let mut tampered = bytes.clone();
    *tampered.last_mut().unwrap() ^= 1;
    with_update_fixture(
        Platform::LinuxX86_64,
        true,
        &bytes,
        &tampered,
        |asset, body| {
            assert!(matches!(
                StagedBinary::download(&managed, &asset, body, |_| {}),
                Err(error) if error.contains("SHA-256")
            ));
        },
    );
    assert_eq!(fs::read(fixture.0.join(EXECUTABLE)).unwrap(), b"old client");
    assert!(!fixture.0.join(PREVIOUS).exists());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 4);
}

#[test]
fn failed_exec_restores_the_previous_binary() {
    let fixture = Fixture::new();
    let managed = fixture.managed();
    let mut replacement = stage(&managed, &fixture_elf()).replace().unwrap();
    let error = replacement.restart().unwrap_err();
    assert!(error.contains("previous executable restored"), "{error}");
    assert_eq!(fs::read(fixture.0.join(EXECUTABLE)).unwrap(), b"old client");
    assert_eq!(
        fs::read(fixture.0.join("blazecore")).unwrap(),
        b"approved core"
    );
    assert_eq!(
        fs::read(fixture.0.join("catalog.sealed")).unwrap(),
        b"catalog"
    );
}

#[test]
fn restart_executes_the_http_download_and_retains_the_old_binary() {
    let fixture = Fixture::new();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "updates::installation::tests::restart_fixture_child",
        ])
        .env(EXEC_FIXTURE, &fixture.0)
        .output()
        .unwrap();
    // The fixture child is replaced by /bin/false. It cannot return to libtest.
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        fs::read(fixture.0.join(EXECUTABLE)).unwrap(),
        fs::read("/bin/false").unwrap()
    );
    assert_eq!(fs::read(fixture.0.join(PREVIOUS)).unwrap(), b"old client");
    assert_eq!(
        fs::read(fixture.0.join("blazecore")).unwrap(),
        b"approved core"
    );
    assert_eq!(
        fs::read(fixture.0.join("catalog.sealed")).unwrap(),
        b"catalog"
    );
}

#[test]
fn restart_fixture_child() {
    let Some(path) = std::env::var_os(EXEC_FIXTURE) else {
        return;
    };
    let managed = managed(Path::new(&path));
    let bytes = fs::read("/bin/false").unwrap();
    let staged = with_update_fixture(
        Platform::LinuxX86_64,
        true,
        &bytes,
        &bytes,
        |asset, body| {
            let mut received = 0;
            let staged =
                StagedBinary::download(&managed, &asset, body, |count| received = count).unwrap();
            assert_eq!(received, asset.size);
            assert_eq!(
                fs::read(managed.executable.as_path()).unwrap(),
                b"old client"
            );
            staged
        },
    );
    staged.replace().unwrap().restart().unwrap();
    panic!("successful exec cannot return");
}
