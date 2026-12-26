use super::*;

struct SystemUuids;

impl UuidPort for SystemUuids {
    fn new_uuid(&self) -> String {
        vpn_infrastructure::new_profile_uuid()
    }
}

pub(super) struct WorkerServices {
    pub(super) services: ClientServices,
    pub(super) subscription_hwid: Option<Secret>,
}

pub(super) fn process_services(options: &ClientCoreOptions) -> Result<WorkerServices, ClientError> {
    let store = SealedCatalogStore::new(options.data_dir.clone())?;
    let engine = BlazeCoreProcess::new(
        TrustedEngineSpec {
            source_path: options.engine_path.clone(),
            expected_sha256: options.expected_engine_sha256.clone(),
            expected_version: options.expected_engine_version.clone(),
        },
        options.data_dir.clone(),
        options.local_proxy_port,
    );
    #[cfg(windows)]
    let engine = if option_env!("BLAZER_WINDOWS_CORE_VERSION").is_some()
        && options.engine_path == bundled_engine_path()
    {
        engine.with_proxy_channels()
    } else {
        engine
    };
    Ok(default_services(store, Box::new(engine)))
}

pub(super) fn default_services(
    store: SealedCatalogStore,
    engine: Box<dyn ClientEnginePort>,
) -> WorkerServices {
    let subscription_hwid = store.subscription_hwid().ok();
    let source = HttpSubscriptionSource::new(store.directory().to_path_buf());
    let services = ClientServices {
        store: Box::new(store),
        source: Box::new(source),
        normalizer: Box::new(SubscriptionNormalizer),
        uuids: Box::new(SystemUuids),
        engine,
    };
    WorkerServices {
        services,
        subscription_hwid,
    }
}
