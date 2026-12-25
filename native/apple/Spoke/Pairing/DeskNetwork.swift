#if os(macOS)
import Foundation
import Network
import SystemConfiguration

/// An address and a port as the engine writes them, such as `192.168.1.20:48972`.
struct SocketAddress: Equatable, Sendable {
    let host: String
    let port: UInt16

    init(host: String, port: UInt16) {
        self.host = host
        self.port = port
    }

    init?(_ text: String) {
        guard let colon = text.lastIndex(of: ":"), let port = UInt16(text[text.index(after: colon)...]) else { return nil }
        var host = text[..<colon]
        if host.first == "[", host.last == "]" { host = host.dropFirst().dropLast() } else if host.contains(":") { return nil }
        guard !host.isEmpty else { return nil }
        self.init(host: String(host), port: port)
    }

    var text: String { host.contains(":") ? "[\(host)]:\(port)" : "\(host):\(port)" }
}

/// A private network that this Mac is on.
struct LocalNetwork: Equatable, Hashable, Identifiable, Sendable {
    /// Such as "en0".
    let interface: String
    /// Such as "Wi-Fi".
    let label: String
    let host: String
    var id: String { interface + "/" + host }
    var title: String { "\(label) · \(host)" }
}

struct NetworkState: Equatable, Sendable {
    /// The one that the system prefers comes first.
    var networks = [LocalNetwork]()
    /// How the Mac reaches other networks. Two networks can hand out the same address, but
    /// changing between them always passes through a different route.
    var route = [String]()
}

/// Follows the private networks of this Mac. All of the work is off the main actor.
enum NetworkWatcher {
    /// Reports at once and after every change, until the result is called.
    @MainActor
    static func watch(_ report: @escaping @MainActor (NetworkState) -> Void) -> @MainActor () -> Void {
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { path in
            let state = NetworkState(networks: networks(on: path), route: route(of: path))
            // Unlike a task, this keeps the order.
            DispatchQueue.main.async { MainActor.assumeIsolated { report(state) } }
        }
        monitor.start(queue: DispatchQueue(label: "org.spoke.networks", qos: .userInitiated))
        return { monitor.cancel() }
    }

    private static func route(of path: NWPath) -> [String] {
        [path.status == .satisfied ? "connected" : "none"]
            + path.availableInterfaces.map(\.name) + path.gateways.map { "\($0)" }
    }

    private static func networks(on path: NWPath) -> [LocalNetwork] {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0 else { return [] }
        defer { freeifaddrs(first) }

        var hosts = [String: (v4: [String], v6: [String])]()
        for entry in sequence(first: first, next: { $0?.pointee.ifa_next }) {
            guard let entry = entry?.pointee, let address = entry.ifa_addr else { continue }
            let flags = Int32(bitPattern: entry.ifa_flags)
            // Leaves out loopback, VPNs and anything without a connection.
            guard flags & (IFF_UP | IFF_RUNNING) == IFF_UP | IFF_RUNNING,
                  flags & (IFF_LOOPBACK | IFF_POINTOPOINT) == 0,
                  let host = privateHost(address) else { continue }
            let name = String(cString: entry.ifa_name)
            if host.contains(":") {
                hosts[name, default: ([], [])].v6.append(host)
            } else {
                hosts[name, default: ([], [])].v4.append(host)
            }
        }

        let labels = labels()
        let order = path.availableInterfaces.map(\.name)
        let rank = { (name: String) in order.firstIndex(of: name) ?? order.count }
        return hosts.sorted { (rank($0.key), $0.key) < (rank($1.key), $1.key) }.flatMap { name, found in
            // An IPv6 address is only of use where there is nothing simpler.
            (found.v4.isEmpty ? found.v6 : found.v4).map {
                LocalNetwork(interface: name, label: labels[name] ?? name, host: $0)
            }
        }
    }

    /// The address if it can only be reached from the same private network, or else nil.
    static func privateHost(_ address: UnsafePointer<sockaddr>) -> String? {
        switch Int32(address.pointee.sa_family) {
        case AF_INET:
            return address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { pointer in
                var ip = pointer.pointee.sin_addr
                let bytes = withUnsafeBytes(of: &ip) { Array($0) }
                let isPrivate = bytes[0] == 10 || bytes[0] == 172 && (16...31).contains(bytes[1])
                    || bytes[0] == 192 && bytes[1] == 168
                return isPrivate ? text(AF_INET, &ip) : nil
            }
        case AF_INET6:
            return address.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { pointer in
                var ip = pointer.pointee.sin6_addr
                let isPrivate = withUnsafeBytes(of: &ip) { $0[0] & 0xFE == 0xFC }
                return isPrivate ? text(AF_INET6, &ip) : nil
            }
        default: return nil
        }
    }

    private static func text(_ family: Int32, _ ip: UnsafeRawPointer) -> String? {
        var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        guard inet_ntop(family, ip, &buffer, socklen_t(buffer.count)) != nil else { return nil }
        return String(cString: buffer)
    }

    /// The names from System Settings.
    private static func labels() -> [String: String] {
        let interfaces = SCNetworkInterfaceCopyAll() as? [SCNetworkInterface] ?? []
        return interfaces.reduce(into: [:]) { labels, interface in
            if let name = SCNetworkInterfaceGetBSDName(interface) as String? {
                labels[name] = SCNetworkInterfaceGetLocalizedDisplayName(interface) as String?
            }
        }
    }
}
#endif
