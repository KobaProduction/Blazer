use super::*;

pub struct UserSecretProtection;

pub trait CatalogProtection: Send {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, ClientError>;
    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, ClientError>;
}

impl CatalogProtection for UserSecretProtection {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, ClientError> {
        protect(plaintext)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, ClientError> {
        unprotect(ciphertext)
    }
}

#[cfg(windows)]
fn protect(plaintext: &[u8]) -> Result<Vec<u8>, ClientError> {
    windows_dpapi::encrypt_data(plaintext, windows_dpapi::Scope::User, None)
        .map_err(|_| ClientError::StorageUnavailable)
}

#[cfg(windows)]
fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, ClientError> {
    windows_dpapi::decrypt_data(ciphertext, windows_dpapi::Scope::User, None)
        .map_err(|_| ClientError::StorageCorrupt)
}

#[cfg(not(windows))]
fn protect(_plaintext: &[u8]) -> Result<Vec<u8>, ClientError> {
    Err(ClientError::StorageUnavailable)
}

#[cfg(not(windows))]
fn unprotect(_ciphertext: &[u8]) -> Result<Vec<u8>, ClientError> {
    Err(ClientError::StorageUnavailable)
}

pub struct SealedCatalogStore {
    directory: PathBuf,
    protection: Box<dyn CatalogProtection>,
    _writer_lock: CatalogLock,
}

impl SealedCatalogStore {
    pub fn new(directory: PathBuf) -> Result<Self, ClientError> {
        Self::with_protection(directory, Box::new(UserSecretProtection))
    }

    pub fn with_protection(
        directory: PathBuf,
        protection: Box<dyn CatalogProtection>,
    ) -> Result<Self, ClientError> {
        fs::create_dir_all(&directory).map_err(|_| ClientError::StorageUnavailable)?;
        let writer_lock = lock_catalog(&directory)?;
        Ok(Self {
            directory,
            protection,
            _writer_lock: writer_lock,
        })
    }

    pub(super) fn path(&self) -> PathBuf {
        self.directory.join("catalog.sealed")
    }

    pub fn subscription_hwid(&self) -> Result<Secret, ClientError> {
        subscription_device_id(&self.directory)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

/// The backend owns the catalog's writer lock while creating or reading the installation ID.
pub(crate) fn subscription_device_id(directory: &Path) -> Result<Secret, ClientError> {
    let path = directory.join(SUBSCRIPTION_DEVICE_ID_FILE);
    match fs::File::open(&path) {
        Ok(file) => read_subscription_device_id(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let id = uuid::Uuid::new_v4().hyphenated().to_string();
            save_subscription_device_id(directory, &path, &id)?;
            Ok(Secret::new(id))
        }
        Err(_) => Err(ClientError::StorageUnavailable),
    }
}

fn read_subscription_device_id(file: fs::File) -> Result<Secret, ClientError> {
    let mut value = String::new();
    file.take(37)
        .read_to_string(&mut value)
        .map_err(|_| ClientError::StorageCorrupt)?;
    let id = uuid::Uuid::parse_str(&value).map_err(|_| ClientError::StorageCorrupt)?;
    if id.get_version() != Some(uuid::Version::Random) || value != id.hyphenated().to_string() {
        return Err(ClientError::StorageCorrupt);
    }
    Ok(Secret::new(value))
}

fn save_subscription_device_id(directory: &Path, path: &Path, id: &str) -> Result<(), ClientError> {
    let temporary = directory.join(format!(
        ".subscription-device-id.{}.pending",
        uuid::Uuid::new_v4()
    ));
    let result = write_device_id(&temporary, id).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|_| ClientError::StorageWrite)
}
fn write_device_id(temporary: &Path, id: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(temporary)?;
    file.write_all(id.as_bytes())?;
    file.sync_all()
}
fn validate_catalog(catalog: &Catalog) -> Result<(), ClientError> {
    catalog.settings.probe.validate()?;
    for item in &catalog.profiles {
        if let ProxyProtocol::Graph(graph) = &item.profile.protocol {
            graph.validate()?;
        }
    }
    Ok(())
}

pub(super) fn open_lock_file(directory: &Path) -> Result<fs::File, ClientError> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("catalog.lock"))
        .map_err(|_| ClientError::StorageUnavailable)
}

#[cfg(not(target_os = "android"))]
fn lock_catalog(directory: &Path) -> Result<CatalogLock, ClientError> {
    let file = open_lock_file(directory)?;
    file.try_lock()
        .map_err(|_| ClientError::StorageUnavailable)?;
    Ok(file)
}

#[cfg(target_os = "android")]
fn lock_catalog(directory: &Path) -> Result<CatalogLock, ClientError> {
    CatalogLock::acquire(directory)
}

impl StateStorePort for SealedCatalogStore {
    fn load(&self) -> Result<Option<Catalog>, ClientError> {
        let mut file = match fs::File::open(self.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ClientError::StorageUnavailable),
        };
        let mut ciphertext = Vec::new();
        Read::by_ref(&mut file)
            .take((MAX_ENCRYPTED_BYTES + 1) as u64)
            .read_to_end(&mut ciphertext)
            .map_err(|_| ClientError::StorageCorrupt)?;
        if ciphertext.len() > MAX_ENCRYPTED_BYTES || !ciphertext.starts_with(HEADER) {
            return Err(ClientError::StorageCorrupt);
        }
        let plaintext = Zeroizing::new(self.protection.unprotect(&ciphertext[HEADER.len()..])?);
        if plaintext.len() > MAX_CATALOG_BYTES {
            return Err(ClientError::StorageCorrupt);
        }
        let stored: StoredCatalog =
            serde_json::from_slice(&plaintext).map_err(|_| ClientError::StorageCorrupt)?;
        stored.into_catalog().map(Some)
    }

    fn save(&self, catalog: &Catalog) -> Result<(), ClientError> {
        validate_catalog(catalog)?;
        let mut plaintext = CatalogBuffer::default();
        serde_json::to_writer(&mut plaintext, &StoredCatalog::from_catalog(catalog))
            .map_err(|_| plaintext.error())?;
        let ciphertext = self.protection.protect(&plaintext.bytes)?;
        if ciphertext.len() > MAX_ENCRYPTED_BYTES - HEADER.len() {
            return Err(ClientError::StorageWrite);
        }
        let temporary = self
            .directory
            .join(format!("catalog.{}.pending", uuid::Uuid::new_v4()));
        let result = write_encrypted(&temporary, &ciphertext).and_then(|()| {
            fs::rename(&temporary, self.path()).map_err(|_| ClientError::StorageWrite)
        });
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}
