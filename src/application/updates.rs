//! Version and immutable build identity policy for application releases.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseVersion([u32; 2]);

impl ReleaseVersion {
    pub fn parse(version: &str) -> Option<Self> {
        let mut parts = version.split('.');
        let version = Self([component(parts.next()?)?, component(parts.next()?)?]);
        parts.next().is_none().then_some(version)
    }

    pub fn fits_android(self) -> bool {
        self.0[0] <= 2099 && self.0[1] <= 999
    }
}

impl fmt::Display for ReleaseVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.0[0], self.0[1])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseChannel {
    Stable,
    Nightly,
}

impl ReleaseChannel {
    pub fn parse(channel: &str) -> Option<Self> {
        match channel {
            "stable" => Some(Self::Stable),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

pub fn nightly_version_label(version: &str, revision: u32) -> String {
    format!("Nightly {version}.{revision}")
}

pub fn compiled_nightly_revision() -> Option<u32> {
    option_env!("BLAZER_NIGHTLY_REVISION")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|revision| *revision > 0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildIdentity {
    pub commit: String,
    pub sequence: u32,
}

impl BuildIdentity {
    pub fn parse(commit: &str, sequence: u32) -> Option<Self> {
        (commit.len() == 40
            && commit
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && (1..=i32::MAX as u32).contains(&sequence))
        .then(|| Self {
            commit: commit.to_owned(),
            sequence,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseIdentity {
    pub version: ReleaseVersion,
    pub channel: ReleaseChannel,
    pub build: BuildIdentity,
}

impl ReleaseIdentity {
    pub fn is_update_for(
        &self,
        installed: ReleaseVersion,
        channel: ReleaseChannel,
        build: Option<&BuildIdentity>,
    ) -> bool {
        if self.channel != channel {
            return false;
        }
        match self.channel {
            ReleaseChannel::Stable => self.version > installed,
            ReleaseChannel::Nightly => {
                self.version >= installed
                    && build.is_some_and(|installed| {
                        self.build.sequence > installed.sequence
                            && self.build.commit != installed.commit
                    })
            }
        }
    }
}

fn component(value: &str) -> Option<u32> {
    let parsed: u32 = value.parse().ok()?;
    (parsed <= u16::MAX as u32 && parsed.to_string() == value).then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_stable_versions_numerically_and_rejects_other_shapes() {
        assert!(ReleaseVersion::parse("1.10").unwrap() > ReleaseVersion::parse("1.2").unwrap());
        for version in ["v1.2", "1", "1.2.3", "1.2-rc.1", "1.02", "1.+2", "65536.0"] {
            assert_eq!(ReleaseVersion::parse(version), None);
        }
    }

    #[test]
    fn preview_updates_use_commit_and_order_without_entering_stable_channel() {
        let current = BuildIdentity::parse(&"a".repeat(40), 10).unwrap();
        let mut next = ReleaseIdentity {
            version: ReleaseVersion::parse("0.1").unwrap(),
            channel: ReleaseChannel::Nightly,
            build: BuildIdentity::parse(&"b".repeat(40), 11).unwrap(),
        };
        assert!(next.is_update_for(next.version, ReleaseChannel::Nightly, Some(&current)));
        assert!(!next.is_update_for(next.version, ReleaseChannel::Stable, Some(&current)));
        next.build.commit = current.commit.clone();
        assert!(!next.is_update_for(next.version, ReleaseChannel::Nightly, Some(&current)));
        next.build.commit = "b".repeat(40);
        next.build.sequence = 9;
        assert!(!next.is_update_for(next.version, ReleaseChannel::Nightly, Some(&current)));
    }

    #[test]
    fn stable_updates_require_stable_channel_and_newer_version() {
        let installed = ReleaseVersion::parse("0.1").unwrap();
        let mut next = ReleaseIdentity {
            version: installed,
            channel: ReleaseChannel::Stable,
            build: BuildIdentity::parse(&"b".repeat(40), 11).unwrap(),
        };
        let nightly = BuildIdentity::parse(&"a".repeat(40), 10).unwrap();
        assert!(!next.is_update_for(installed, ReleaseChannel::Nightly, Some(&nightly)));
        assert!(!next.is_update_for(installed, ReleaseChannel::Stable, None));

        next.version = ReleaseVersion::parse("0.2").unwrap();
        assert!(!next.is_update_for(installed, ReleaseChannel::Nightly, Some(&nightly)));
        assert!(next.is_update_for(installed, ReleaseChannel::Stable, None));
    }

    #[test]
    fn build_identity_rejects_unknown_or_unbounded_source_identity() {
        assert!(BuildIdentity::parse(&"a".repeat(40), 1).is_some());
        for (commit, sequence) in [
            ("A".repeat(40), 1),
            ("a".repeat(39), 1),
            ("a".repeat(40), 0),
            ("a".repeat(40), u32::MAX),
        ] {
            assert!(BuildIdentity::parse(&commit, sequence).is_none());
        }
    }
}
