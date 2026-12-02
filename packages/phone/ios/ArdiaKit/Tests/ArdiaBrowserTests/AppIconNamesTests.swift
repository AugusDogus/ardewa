import ArdiaBrowser
import Testing

struct AppIconNamesTests {
  private func info(_ names: [String]) -> [String: Any] {
    let alternates = Dictionary(uniqueKeysWithValues: names.map { ($0, ["CFBundleIconName": $0] as [String: Any]) })
    return ["CFBundleIcons": ["CFBundlePrimaryIcon": ["CFBundleIconName": "AppIcon"], "CFBundleAlternateIcons": alternates] as [String: Any]]
  }

  @Test func `the default icon is no alternate, every other id is its AppIcon- set`() {
    #expect(AppIconNames.alternateName(for: "default") == nil)
    #expect(AppIconNames.alternateName(for: "plum") == "AppIcon-plum")
    #expect(AppIconNames.alternateName(for: "plum-flat") == "AppIcon-plum-flat")
  }

  @Test func `the system's alternate name reads back as the id`() {
    #expect(AppIconNames.id(forAlternateName: nil) == "default")
    #expect(AppIconNames.id(forAlternateName: "") == "default")
    #expect(AppIconNames.id(forAlternateName: "AppIcon-noir-flat") == "noir-flat")
    #expect(AppIconNames.id(forAlternateName: "Legacy") == "Legacy")
    #expect(AppIconNames.id(forAlternateName: "AppIcon-") == "AppIcon-")
  }

  @Test func `the choices are default then the alternates the bundle declares`() {
    let choices = AppIconNames.choices(info: info(["AppIcon-plum", "AppIcon-midnight-flat", "AppIcon-ocean"]), supportsAlternates: true)
    #expect(choices == ["default", "midnight-flat", "ocean", "plum"])
  }

  @Test func `a bundle without alternates, or a system that refuses them, offers only the default`() {
    #expect(AppIconNames.choices(info: nil, supportsAlternates: true) == ["default"])
    #expect(AppIconNames.choices(info: [:], supportsAlternates: true) == ["default"])
    #expect(AppIconNames.choices(info: ["CFBundleIcons": ["CFBundlePrimaryIcon": ["CFBundleIconName": "AppIcon"]]], supportsAlternates: true) == ["default"])
    #expect(AppIconNames.choices(info: info(["AppIcon-plum"]), supportsAlternates: false) == ["default"])
  }

  @Test func `names outside the AppIcon- family and a stray default are not offered`() {
    let choices = AppIconNames.choices(info: info(["Other", "AppIcon-", "AppIcon-default", "AppIcon-mono"]), supportsAlternates: true)
    #expect(choices == ["default", "mono"])
  }

  @Test func `each id previews with its own picture, the default with the original`() {
    #expect(AppIconNames.previewImageName(for: nil) == "AppIconPreview")
    #expect(AppIconNames.previewImageName(for: "") == "AppIconPreview")
    #expect(AppIconNames.previewImageName(for: "default") == "AppIconPreview")
    #expect(AppIconNames.previewImageName(for: "daylight-flat") == "AppIconPreview-daylight-flat")
  }
}
