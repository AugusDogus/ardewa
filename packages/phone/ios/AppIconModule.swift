import ArdiaBrowser
import ExpoModulesCore
import UIKit

public final class AppIconModule: Module {
  public func definition() -> ModuleDefinition {
    Name("ArdiaPhoneAppIcon")

    AsyncFunction("choices") { () -> [String] in
      MainActor.assumeIsolated { Self.choices() }
    }.runOnQueue(.main)

    AsyncFunction("current") { () -> String in
      MainActor.assumeIsolated { Self.current() }
    }.runOnQueue(.main)

    AsyncFunction("choose") { (id: String, promise: Promise) in
      PageViewModule.main(promise) { () -> String in
        guard Self.choices().contains(id) else {
          throw PagePayloads.error("ERR_APP_ICON_UNKNOWN", "This build has no app icon \(id)")
        }
        guard id != Self.current() else { return id }
        do {
          try await UIApplication.shared.setAlternateIconName(AppIconNames.alternateName(for: id))
        } catch {
          throw PagePayloads.error("ERR_APP_ICON_REFUSED", error.localizedDescription)
        }
        return Self.current()
      }
    }.runOnQueue(.main)
  }

  @MainActor
  private static func choices() -> [String] {
    AppIconNames.choices(info: Bundle.main.infoDictionary, supportsAlternates: UIApplication.shared.supportsAlternateIcons)
  }

  @MainActor
  private static func current() -> String {
    AppIconNames.id(forAlternateName: UIApplication.shared.alternateIconName)
  }
}
