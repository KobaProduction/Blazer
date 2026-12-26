use super::*;
use crate::release_feed::REPOSITORY;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

const COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TIMEOUT: Duration = Duration::from_secs(5);

struct Publication<'a> {
    platform: Platform,
    package_url: String,
    package: &'a [u8],
}

impl<'a> Publication<'a> {
    fn new(platform: Platform, channel: ReleaseChannel, package: &'a [u8]) -> Self {
        let prefix = match channel {
            ReleaseChannel::Nightly => "Blazer-nightly-0.2.3",
            ReleaseChannel::Stable => "Blazer-0.2",
        };
        let name = format!("{prefix}-{}{}", platform.key(), platform.package_suffix());
        let base = format!("{REPOSITORY}/releases/download/{}", tag(channel));
        Self {
            platform,
            package_url: format!("{base}/{name}"),
            package,
        }
    }
}

struct Registry {
    url: String,
    bytes: Vec<u8>,
}

impl Registry {
    fn new(publications: &[&Publication<'_>], channel: ReleaseChannel) -> Self {
        let packages = package_map(publications);
        let channel_name = match channel {
            ReleaseChannel::Nightly => "nightly",
            ReleaseChannel::Stable => "stable",
        };
        let manifest = json!({
            "schema": 3, "version": "0.2", "channel": channel_name,
            "sequence": 18, "commit": COMMIT, "packages": packages,
        });
        Self {
            url: format!(
                "{REPOSITORY}/releases/download/{}/release-manifest.json",
                tag(channel)
            ),
            bytes: serde_json::to_vec(&manifest).unwrap(),
        }
    }
}
fn package_map(publications: &[&Publication<'_>]) -> serde_json::Map<String, Value> {
    publications
            .iter()
            .map(|publication| {
                let name = publication.package_url.rsplit('/').next().unwrap();
                (publication.platform.key().to_owned(), json!({
                    "name": name, "size": publication.package.len(), "sha256": sha256(publication.package),
                }))
            })
            .collect()
}
fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn asset(url: &str, bytes: &[u8]) -> Value {
    json!({
        "name": url.rsplit('/').next().unwrap(), "state": "uploaded",
        "browser_download_url": url, "size": bytes.len(),
        "digest": format!("sha256:{}", sha256(bytes)),
    })
}

fn tag(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Nightly => "nightly",
        ReleaseChannel::Stable => "v0.2",
    }
}

fn expected_endpoint(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Nightly => {
            "https://api.github.com/repos/KobaProduction/Blazer/releases/tags/nightly"
        }
        ReleaseChannel::Stable => {
            "https://api.github.com/repos/KobaProduction/Blazer/releases/latest"
        }
    }
}

fn release(
    publications: &[&Publication<'_>],
    channel: ReleaseChannel,
    registry: &Registry,
) -> Vec<u8> {
    let mut assets = vec![asset(&registry.url, &registry.bytes)];
    assets.extend(
        publications
            .iter()
            .map(|item| asset(&item.package_url, item.package)),
    );
    serde_json::to_vec(&json!({
        "tag_name": tag(channel), "draft": false,
        "prerelease": channel == ReleaseChannel::Nightly, "assets": assets,
    }))
    .unwrap()
}
struct HttpFixture {
    address: SocketAddr,
    client: Client,
}

impl HttpFixture {
    // Mapping to loopback exists only inside this test-only transport.
    fn get(&self, url: &str, timeout: Duration) -> Result<Response, String> {
        let url = Url::parse(url).unwrap();
        assert_eq!(url.scheme(), "https");
        assert!(matches!(
            url.host_str(),
            Some("api.github.com" | "github.com")
        ));
        self.client
            .get(format!("http://{}{}", self.address, url.path()))
            .timeout(timeout.min(TIMEOUT))
            .send()
            .map_err(network)
    }

    fn check(&self, platform: Platform, channel: ReleaseChannel) -> Result<CheckResult, String> {
        let installed = Installed {
            version: ReleaseVersion::parse("0.1").unwrap(),
            channel,
            build: BuildIdentity::parse(&"a".repeat(40), 17),
        };
        check_with_transport(
            &update_endpoint(channel, None),
            &installed,
            platform,
            |url| self.get(url.as_str(), CHECK_TIMEOUT),
            |url, timeout| self.get(url, timeout),
        )
    }

    fn run<T>(routes: &[(&str, &[u8])], run: impl FnOnce(Self) -> T) -> T {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .build()
            .unwrap();
        std::thread::scope(|scope| {
            let server = scope.spawn(move || {
                for (url, body) in routes {
                    let path = Url::parse(url).unwrap();
                    reply(accept(&listener), path.path(), body);
                }
            });
            let result = run(Self { address, client });
            server.join().unwrap();
            result
        })
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("expected a loopback HTTP request: {error}"),
        }
    }
}

fn reply(mut stream: TcpStream, path: &str, body: &[u8]) {
    // Windows accepts sockets in the listener's nonblocking mode.
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), format!("GET {path} HTTP/1.1"));
    while line != "\r\n" {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
    }
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    stream.write_all(body).unwrap();
}

#[cfg(feature = "update-test-support")]
fn fixture_channel(nightly: bool) -> ReleaseChannel {
    if nightly {
        ReleaseChannel::Nightly
    } else {
        ReleaseChannel::Stable
    }
}

/// Serve a release from loopback and give the consumer the checked asset and streaming GET body.
#[cfg(feature = "update-test-support")]
pub fn with_update_fixture<T>(
    platform: Platform,
    nightly: bool,
    expected_bytes: &[u8],
    served_bytes: &[u8],
    consume: impl FnOnce(ReleaseAsset, Box<dyn Read>) -> T,
) -> T {
    let channel = fixture_channel(nightly);
    let publication = Publication::new(platform, channel, expected_bytes);
    let registry = Registry::new(&[&publication], channel);
    let feed = release(&[&publication], channel, &registry);
    HttpFixture::run(
        &[
            (expected_endpoint(channel), &feed),
            (&registry.url, &registry.bytes),
            (&publication.package_url, served_bytes),
        ],
        |http| {
            let CheckResult::Available(asset) = http.check(platform, channel).unwrap() else {
                panic!("expected package for {platform:?} {channel:?}");
            };
            let response =
                download_with_transport(&asset, |url, timeout| http.get(url, timeout)).unwrap();
            consume(asset, Box::new(response))
        },
    )
}

#[test]
fn windows_and_linux_check_and_download_their_nightly_and_stable_packages_over_http() {
    for channel in [ReleaseChannel::Nightly, ReleaseChannel::Stable] {
        let windows = Publication::new(Platform::WindowsX86_64, channel, b"MZ Windows fixture");
        let linux = Publication::new(Platform::LinuxX86_64, channel, b"!<arch> Linux fixture");
        let registry = Registry::new(&[&windows, &linux], channel);
        let feed = release(&[&windows, &linux], channel, &registry);
        let endpoint = expected_endpoint(channel);
        for (platform, publication) in [
            (Platform::WindowsX86_64, &windows),
            (Platform::LinuxX86_64, &linux),
        ] {
            HttpFixture::run(
                &[
                    (endpoint, &feed),
                    (&registry.url, &registry.bytes),
                    (&publication.package_url, publication.package),
                ],
                |http| verify_download(http, platform, channel, publication),
            );
        }
    }
}

#[test]
fn wrong_platform_is_not_available_and_wrong_channel_stops_before_the_registry() {
    let nightly = ReleaseChannel::Nightly;
    let linux = Publication::new(Platform::LinuxX86_64, nightly, b"!<arch> Linux fixture");
    let registry = Registry::new(&[&linux], nightly);
    let feed = release(&[&linux], nightly, &registry);
    check_missing_platform(&feed, &registry, nightly);
    HttpFixture::run(
        &[(expected_endpoint(ReleaseChannel::Stable), &feed)],
        |http| {
            assert!(matches!(
                http.check(Platform::LinuxX86_64, ReleaseChannel::Stable),
                Ok(CheckResult::Unpublished)
            ));
        },
    );
}

#[cfg(test)]
fn verify_download(
    http: HttpFixture,
    platform: Platform,
    channel: ReleaseChannel,
    publication: &Publication<'_>,
) {
    let CheckResult::Available(asset) = http.check(platform, channel).unwrap() else {
        panic!("expected package for {platform:?} {channel:?}");
    };
    assert_eq!(asset.download_url, publication.package_url);
    let response = download_with_transport(&asset, |url, timeout| http.get(url, timeout)).unwrap();
    let bytes = read_response(response, asset.size).unwrap();
    assert_eq!(bytes, publication.package);
    assert_eq!(asset.sha256, sha256(&bytes));
}

#[cfg(test)]
fn check_missing_platform(feed: &[u8], registry: &Registry, nightly: ReleaseChannel) {
    HttpFixture::run(
        &[
            (expected_endpoint(nightly), feed),
            (&registry.url, &registry.bytes),
        ],
        |http| {
            assert!(matches!(
                http.check(Platform::WindowsX86_64, nightly),
                Ok(CheckResult::Unpublished)
            ));
        },
    );
}
#[test]
fn corrupt_manifest_bytes_stop_before_the_package_get() {
    let channel = ReleaseChannel::Nightly;
    let platform = Platform::WindowsX86_64;
    let publication = Publication::new(platform, channel, b"MZ Windows fixture");
    let registry = Registry::new(&[&publication], channel);
    let feed = release(&[&publication], channel, &registry);
    let mut corrupt = registry.bytes.clone();
    corrupt[0] = b'!';
    let endpoint = expected_endpoint(channel);
    HttpFixture::run(&[(endpoint, &feed), (&registry.url, &corrupt)], |http| {
        assert!(
            matches!(http.check(platform, channel), Err(error) if error == "UpdateManifest: SHA-256 or size mismatch")
        );
    });
}
