import Foundation
import NetworkExtension

struct ProviderRequest {
    private let endpoint: String
    private let mtu: Int
    private let document: [String: Any]
    let observatoryProfile: String?
    let payload: Data

    init?(_ payload: Data) {
        guard payload.count <= 64 * 1024,
              let body = (try? JSONSerialization.jsonObject(with: payload)) as? [String: Any],
              let endpoint = body["endpoint"] as? String,
              !endpoint.isEmpty, endpoint.utf8.count <= 253,
              let mtu = body["mtu"] as? Int, (1280...1500).contains(mtu),
              let document = body["configuration"] as? [String: Any],
              Self.validDocument(document, mtu: mtu)
        else { return nil }
        self.endpoint = endpoint
        self.payload = payload
        self.mtu = mtu
        self.document = document
        if let profile = body["observatoryProfile"] {
            guard let profile = profile as? String, profile.utf8.count <= 64 * 1024 else { return nil }
            observatoryProfile = profile
        } else { observatoryProfile = nil }
    }

    private static func validDocument(_ document: [String: Any], mtu: Int) -> Bool {
        guard document["version"] as? Int == 1,
              document["management"] == nil,
              let inbounds = document["inbounds"] as? [String: [String: Any]], inbounds.count == 1,
              let inbound = inbounds["blazer-ingress"],
              inbound["listen"] == nil, inbound["path"] == nil,
              let tun = inbound["tun"] as? [String: Any],
              tun["device_name"] as? String == "Blazer",
              tun["mtu"] as? Int == mtu
        else { return false }
        return tun["device_fd"] == nil && tun["auto_route"] == nil
    }

    func configuration(readinessPort: UInt16, observedConfiguration: [String: Any]? = nil) -> String? {
        // The loopback listener only answers protocol negotiation. It cannot forward traffic.
        var configuration = observedConfiguration ?? document
        guard var inbounds = configuration["inbounds"] as? [String: Any],
              var routing = configuration["routing"] as? [String: Any] else { return nil }
        let name = "blazer-readiness"
        inbounds[name] = [
            "listen": "127.0.0.1:\(readinessPort)",
            "protocol": ["type": "mixed"],
            "routing": name
        ]
        routing[name] = ["rules": [], "default": ["type": "reject"]]
        configuration["inbounds"] = inbounds
        configuration["routing"] = routing
        guard let data = try? JSONSerialization.data(withJSONObject: configuration) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    func networkSettings() -> NEPacketTunnelNetworkSettings {
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: endpoint)
        let ipv4 = NEIPv4Settings(addresses: ["198.18.0.1"], subnetMasks: ["255.255.255.0"])
        ipv4.includedRoutes = [.default()]
        settings.ipv4Settings = ipv4
        let ipv6 = NEIPv6Settings(addresses: ["fd9c:5d15:f7c6::1"], networkPrefixLengths: [64])
        ipv6.includedRoutes = [.default()]
        settings.ipv6Settings = ipv6
        let dns = NEDNSSettings(servers: ["198.18.0.2"])
        dns.matchDomains = [""]
        settings.dnsSettings = dns
        settings.mtu = NSNumber(value: mtu)
        return settings
    }
}
