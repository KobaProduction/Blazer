//! Fingerprint aliases from import formats and identifiers supported by BlazeCore.

const SUPPORTED: &[&str] = &[
    "firefox-120",
    "firefox-148",
    "hello360_11_0",
    "hello360_7_5",
    "helloandroid_11_okhttp",
    "hellochrome_100",
    "hellochrome_102",
    "hellochrome_106_shuffle",
    "hellochrome_115_pq",
    "hellochrome_120",
    "hellochrome_120_pq",
    "hellochrome_131",
    "hellochrome_133",
    "hellochrome_155",
    "hellochrome_58",
    "hellochrome_62",
    "hellochrome_70",
    "hellochrome_72",
    "hellochrome_83",
    "hellochrome_87",
    "hellochrome_96",
    "helloedge_106",
    "helloedge_85",
    "hellofirefox_102",
    "hellofirefox_105",
    "hellofirefox_55",
    "hellofirefox_56",
    "hellofirefox_63",
    "hellofirefox_65",
    "hellofirefox_99",
    "helloios_11_1",
    "helloios_12_1",
    "helloios_13",
    "helloios_14",
    "helloqq_11_1",
    "hellosafari_16_0",
    "hellosafari_26_3",
    "random",
    "unsafe",
];

const ALIASES: &[(&str, &str)] = &[
    ("360", "hello360_7_5"),
    ("android", "helloandroid_11_okhttp"),
    ("chrome", "hellochrome_155"),
    ("chrome-120", "hellochrome_120"),
    ("chrome-155", "hellochrome_155"),
    ("edge", "helloedge_85"),
    ("firefox_120", "firefox-120"),
    ("hellofirefox_120", "firefox-120"),
    ("firefox", "firefox-148"),
    ("firefox_148", "firefox-148"),
    ("firefox_auto", "firefox-148"),
    ("hellofirefox_auto", "firefox-148"),
    ("hellofirefox_148", "firefox-148"),
    ("hello360_auto", "hello360_7_5"),
    ("hellochrome_auto", "hellochrome_155"),
    ("helloedge_auto", "helloedge_85"),
    ("hellogolang", "unsafe"),
    ("helloios_auto", "helloios_14"),
    ("helloqq_auto", "helloqq_11_1"),
    ("hellosafari_auto", "hellosafari_26_3"),
    ("ios", "helloios_14"),
    ("qq", "helloqq_11_1"),
    ("safari", "hellosafari_26_3"),
];

pub(crate) fn import_name(name: &str) -> Option<&'static str> {
    SUPPORTED
        .iter()
        .copied()
        .find(|&id| id == name)
        .or_else(|| {
            ALIASES
                .iter()
                .find_map(|&(alias, id)| (alias == name).then_some(id))
        })
}

pub(crate) fn is_supported(name: &str) -> bool {
    SUPPORTED.contains(&name)
}

#[test]
fn aliases_resolve_to_supported_identifiers() {
    for &(alias, id) in ALIASES {
        assert!(!is_supported(alias));
        assert!(is_supported(id));
        assert_eq!(import_name(alias), Some(id));
    }
}
