//! One local YouTube + Discord preset, serialized as ordinary Direct rules.
use serde_json::{Value, json};
use vpn_presentation::session::{RouteAction, RouteRule, RouteTarget, RoutingInput};

// Flowseal/zapret-discord-youtube, lists/list-general.txt (5c3ee267) and
// lists/list-google.txt (e08fb6da). Only service-specific suffixes, no shared CDNs.
pub(crate) const DOMAINS: &[&str] = &[
    "dis.gd",
    "discord-activities.com",
    "discord-attachments-uploads-prd.storage.googleapis.com",
    "discord.app",
    "discord.co",
    "discord.com",
    "discord.design",
    "discord.dev",
    "discord.gg",
    "discord.gift",
    "discord.gifts",
    "discord.media",
    "discord.new",
    "discord.status",
    "discord.store",
    "discordactivities.com",
    "discordapp.com",
    "discordapp.net",
    "discordcdn.com",
    "discordpartygames.com",
    "discordsays.com",
    "discordsez.com",
    "discordstatus.com",
    "googlevideo.com",
    "wide-youtube.l.google.com",
    "youtu.be",
    "youtube-nocookie.com",
    "youtube-ui.l.google.com",
    "youtube.com",
    "youtube.googleapis.com",
    "youtubeembeddedplayer.googleapis.com",
    "youtubei.googleapis.com",
    "yt-video-upload.l.google.com",
    "yt3.ggpht.com",
    "yt3.googleusercontent.com",
    "yt4.ggpht.com",
    "ytimg.com",
    "ytimg.l.google.com",
];

fn direct(predicate: Value) -> RouteRule {
    RouteRule {
        target: RouteTarget::Predicate(predicate.to_string()),
        action: RouteAction::Direct,
    }
}

fn discovery() -> Value {
    json!({"protocol":"discord"})
}

fn preset_rules() -> [RouteRule; 2] {
    // Voice discovery can use an IP literal. Keep it ahead of the common domain list
    // so the protocol-specific binding still applies during automatic selection.
    [
        direct(discovery()),
        direct(json!({"domain_suffix": DOMAINS})),
    ]
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct ServicePreset {
    pub enabled: bool,
}

impl ServicePreset {
    pub fn extract(rules: &mut Vec<RouteRule>) -> Self {
        let preset = preset_rules();
        let enabled = rules.ends_with(&preset);
        if enabled {
            rules.truncate(rules.len() - preset.len());
        }
        Self { enabled }
    }

    pub fn append_to(&self, rules: &mut Vec<RouteRule>) {
        if self.enabled {
            rules.extend(preset_rules());
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, text: &mut String) {
        if enabled {
            let Ok(mut policy) = serde_json::from_str::<Value>(text) else {
                return;
            };
            if !ensure_discovery(&mut policy) {
                return;
            }
            *text = format!("{policy:#}");
        }
        // Custom rules may still reference the voice strategy.
        self.enabled = enabled;
    }
}

fn ensure_discovery(policy: &mut Value) -> bool {
    if !policy["anti_dpi_profiles"].is_object() {
        return false;
    }
    if policy.get("rules").is_none() {
        policy["rules"] = json!([]);
    }
    let Some(bindings) = policy["rules"].as_array() else {
        return false;
    };
    if bindings.iter().any(|rule| rule["match"] == discovery()) {
        return true;
    }
    let name = voice_strategy(&mut policy["anti_dpi_profiles"]);
    let Some(bindings) = policy["rules"].as_array_mut() else {
        return false;
    };
    bindings.push(json!({"match":discovery(), "anti_dpi":name}));
    true
}
fn voice_strategy(profiles: &mut Value) -> String {
    let mut name = "voice".to_owned();
    let mut index = 1;
    while let Some(profile) = profiles.get(&name) {
        if profile["strategy"] == "discord_discovery_repeat" {
            break;
        }
        index += 1;
        name = format!("voice-{index}");
    }
    if profiles.get(&name).is_none() {
        profiles[&name] = json!({"strategy":"discord_discovery_repeat"});
    }
    name
}

pub(crate) fn default_policy() -> String {
    format!(
        "{:#}",
        json!({
            "anti_dpi_profiles":{"web":{"strategy":"tls_record_split"},"quic":{"strategy":"quic_initial_repeat"}},
            "anti_dpi":{"tcp":"web","udp":"quic"}
        })
    )
}

pub fn basic_anti_dpi_profile(title: String) -> RoutingInput {
    let mut input = RoutingInput {
        title,
        anti_dpi: default_policy(),
        ..Default::default()
    };
    let mut preset = ServicePreset::default();
    preset.set_enabled(true, &mut input.anti_dpi);
    preset.append_to(&mut input.rules);
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_dpi_preset_targets_video_chat_and_voice_without_a_catch_all() {
        let input = basic_anti_dpi_profile("Test".into());
        input.validate().unwrap();
        assert_eq!(input.rules.len(), 2);
        assert_eq!(input.rules[0], direct(json!({"protocol":"discord"})));
        assert_eq!(input.rules[1], direct(json!({"domain_suffix":DOMAINS})));
        check_domains();
        check_exclusions();
        let policy: Value = serde_json::from_str(&input.anti_dpi).unwrap();
        assert_eq!(policy["anti_dpi"], json!({"tcp":"web","udp":"quic"}));
        assert_eq!(policy["rules"][0]["match"], discovery());
        let voice = policy["rules"][0]["anti_dpi"].as_str().unwrap();
        assert_eq!(
            policy["anti_dpi_profiles"][voice]["strategy"],
            "discord_discovery_repeat"
        );
    }
    fn check_domains() {
        for name in [
            "youtube.com",
            "youtu.be",
            "googlevideo.com",
            "ytimg.com",
            "youtubei.googleapis.com",
            "youtubeembeddedplayer.googleapis.com",
            "discord.com",
            "discord.gg",
            "discordapp.com",
            "discord.media",
            "discord-attachments-uploads-prd.storage.googleapis.com",
        ] {
            assert!(DOMAINS.contains(&name));
        }
    }
    fn check_exclusions() {
        for name in [
            "google.com",
            "googleapis.com",
            "ggpht.com",
            "play.google.com",
            "cloudfront.net",
            "dns.google",
        ] {
            assert!(!DOMAINS.contains(&name));
        }
        assert!(DOMAINS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn anti_dpi_services_preserve_custom_rules_and_bindings() {
        let mut policy: Value = serde_json::from_str(&default_policy()).unwrap();
        policy["anti_dpi_profiles"]["voice"] = json!({"strategy":"stun_binding_repeat"});
        let mut text = policy.to_string();
        let custom = direct(json!({"domain_suffix":["custom.example"]}));
        let mut rules = vec![custom.clone()];
        let mut preset = ServicePreset::extract(&mut rules);
        preset.set_enabled(true, &mut text);
        preset.set_enabled(false, &mut text);
        preset.append_to(&mut rules);
        assert_eq!(rules, std::slice::from_ref(&custom));
        preset.set_enabled(true, &mut text);
        preset.append_to(&mut rules);
        let saved = rules.clone();
        let restored = ServicePreset::extract(&mut rules);
        assert_eq!(restored, preset);
        assert_eq!(rules, [custom]);
        restored.append_to(&mut rules);
        assert_eq!(saved, rules);
        check_voice_binding(&text);
    }
    fn check_voice_binding(text: &str) {
        let policy: Value = serde_json::from_str(text).unwrap();
        assert_eq!(policy["rules"].as_array().unwrap().len(), 1);
        assert_eq!(policy["rules"][0]["anti_dpi"], "voice-2");
        assert_eq!(
            policy["anti_dpi_profiles"]["voice"]["strategy"],
            "stun_binding_repeat"
        );
    }
}
