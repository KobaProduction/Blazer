use super::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

const COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TIMEOUT: Duration = Duration::from_secs(5);

struct Publication<'a> {
    manifest_url: String,
    package_url: String,
    manifest: Vec<u8>,
    package: &'a [u8],
}

impl<'a> Publication<'a> {
    fn new(platform: Platform, channel: ReleaseChannel, package: &'a [u8]) -> Self {
        let (key, suffix) = match platform {
            Platform::WindowsX86_64 => ("windows-x86_64", "-setup.exe"),
            Platform::LinuxX86_64 => ("linux-x86_64", ".bin"),
        };
        let (channel_name, prefix) = match channel {
            ReleaseChannel::Nightly => ("nightly", "Blazer-nightly-bbbbbbbbbbbb-18"),
            ReleaseChannel::Stable => ("stable", "Blazer-0.2"),
        };
        let name = format!("{prefix}-{key}{suffix}");
        let base = format!("{REPOSITORY}/releases/download/{}", tag(channel));
        let manifest = json!({
            "schema": 2, "version": "0.2", "channel": channel_name, "sequence": 18,
            "commit": COMMIT, "platform": key,
            "package": {"name": name, "size": package.len(), "sha256": sha256(package)},
        });
        Self {
            manifest_url: format!("{base}/{prefix}-{key}-update.json"),
            package_url: format!("{base}/{name}"),
            manifest: serde_json::to_vec(&manifest).unwrap(),
            package,
        }
    }

    fn assets(&self) -> [Value; 2] {
        [
            asset(&self.manifest_url, &self.manifest),
            asset(&self.package_url, self.package),
        ]
    }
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

fn release(publications: &[&Publication<'_>], channel: ReleaseChannel) -> Vec<u8> {
    let assets: Vec<_> = publications
        .iter()
        .flat_map(|publication| publication.assets())
        .collect();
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

/// Serve a release from loopback and give the consumer the checked asset and streaming GET body.
#[cfg(feature = "update-test-support")]
pub fn with_update_fixture<T>(
    platform: Platform,
    nightly: bool,
    expected_bytes: &[u8],
    served_bytes: &[u8],
    consume: impl FnOnce(ReleaseAsset, Box<dyn Read>) -> T,
) -> T {
    let channel = if nightly {
        ReleaseChannel::Nightly
    } else {
        ReleaseChannel::Stable
    };
    let publication = Publication::new(platform, channel, expected_bytes);
    let feed = release(&[&publication], channel);
    HttpFixture::run(
        &[
            (expected_endpoint(channel), &feed),
            (&publication.manifest_url, &publication.manifest),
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
        let linux = Publication::new(Platform::LinuxX86_64, channel, b"\x7fELF Linux fixture");
        let feed = release(&[&windows, &linux], channel);
        let endpoint = expected_endpoint(channel);
        for (platform, publication) in [
            (Platform::WindowsX86_64, &windows),
            (Platform::LinuxX86_64, &linux),
        ] {
            HttpFixture::run(
                &[
                    (endpoint, &feed),
                    (&publication.manifest_url, &publication.manifest),
                    (&publication.package_url, publication.package),
                ],
                |http| {
                    let CheckResult::Available(asset) = http.check(platform, channel).unwrap()
                    else {
                        panic!("expected package for {platform:?} {channel:?}");
                    };
                    assert_eq!(asset.download_url, publication.package_url);
                    let response =
                        download_with_transport(&asset, |url, timeout| http.get(url, timeout))
                            .unwrap();
                    let bytes = read_response(response, asset.size).unwrap();
                    assert_eq!(bytes, publication.package);
                    assert_eq!(asset.sha256, sha256(&bytes));
                },
            );
        }
    }
}

#[test]
fn wrong_platform_or_channel_stops_after_the_feed_get() {
    let nightly = ReleaseChannel::Nightly;
    let linux = Publication::new(Platform::LinuxX86_64, nightly, b"\x7fELF Linux fixture");
    let feed = release(&[&linux], nightly);
    for (platform, channel) in [
        (Platform::WindowsX86_64, nightly),
        (Platform::LinuxX86_64, ReleaseChannel::Stable),
    ] {
        let endpoint = expected_endpoint(channel);
        HttpFixture::run(&[(endpoint, &feed)], |http| {
            assert!(matches!(
                http.check(platform, channel),
                Ok(CheckResult::Unpublished)
            ));
        });
    }
}

#[test]
fn corrupt_manifest_bytes_stop_before_the_package_get() {
    let channel = ReleaseChannel::Nightly;
    let platform = Platform::WindowsX86_64;
    let publication = Publication::new(platform, channel, b"MZ Windows fixture");
    let feed = release(&[&publication], channel);
    let mut corrupt = publication.manifest.clone();
    corrupt[0] = b'!';
    let endpoint = expected_endpoint(channel);
    HttpFixture::run(
        &[(endpoint, &feed), (&publication.manifest_url, &corrupt)],
        |http| {
            assert!(
                matches!(http.check(platform, channel), Err(error) if error == "UpdateManifest: SHA-256 or size mismatch")
            );
        },
    );
}
