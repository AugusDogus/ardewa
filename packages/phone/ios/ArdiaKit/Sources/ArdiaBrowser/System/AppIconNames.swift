import Foundation

public enum AppIconNames {
  public static let defaultID = "default"
  static let alternatePrefix = "AppIcon-"
  static let previewPrefix = "AppIconPreview"

  public static func alternateName(for id: String) -> String? {
    id == defaultID ? nil : alternatePrefix + id
  }

  public static func id(forAlternateName name: String?) -> String {
    guard let name, !name.isEmpty else { return defaultID }
    guard name.hasPrefix(alternatePrefix), name.count > alternatePrefix.count else { return name }
    return String(name.dropFirst(alternatePrefix.count))
  }

  public static func choices(info: [String: Any]?, supportsAlternates: Bool) -> [String] {
    guard supportsAlternates,
          let icons = info?["CFBundleIcons"] as? [String: Any],
          let alternates = icons["CFBundleAlternateIcons"] as? [String: Any]
    else { return [defaultID] }
    let ids = alternates.keys
      .filter { $0.hasPrefix(alternatePrefix) && $0.count > alternatePrefix.count }
      .map { id(forAlternateName: $0) }
      .filter { $0 != defaultID }
      .sorted()
    return [defaultID] + ids
  }

  public static func previewImageName(for id: String?) -> String {
    guard let id, !id.isEmpty, id != defaultID else { return previewPrefix }
    return "\(previewPrefix)-\(id)"
  }
}
