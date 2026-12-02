import SwiftUI

#if canImport(UIKit)
public struct AppIconChoice: View {
  public static let ringGap: CGFloat = 3
  public static let ringWidth: CGFloat = 2
  private static let nameGap: CGFloat = 6
  private static let smallestNameScale: CGFloat = 0.7

  public var icon: String?
  public var title: String
  public var side: CGFloat
  public var isSelected: Bool
  @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

  private var ringCorner: CGFloat {
    side * min(scale, AppIconPreview.largestScale) * AppIconPreview.cornerRatio + Self.ringGap + Self.ringWidth
  }

  public init(icon: String?, title: String, side: CGFloat = 60, isSelected: Bool) {
    self.icon = icon
    self.title = title
    self.side = side
    self.isSelected = isSelected
  }

  public var body: some View {
    VStack(spacing: Self.nameGap) {
      AppIconPreview(side: side, icon: icon)
        .padding(Self.ringGap + Self.ringWidth)
        .overlay {
          if isSelected {
            RoundedRectangle(cornerRadius: ringCorner, style: .continuous).strokeBorder(.tint, lineWidth: Self.ringWidth)
          }
        }
      Text(verbatim: title)
        .font(.footnote.weight(isSelected ? .semibold : .regular))
        .foregroundStyle(.primary)
        .lineLimit(1)
        .minimumScaleFactor(Self.smallestNameScale)
    }
    .frame(maxWidth: .infinity)
    .contentShape(Rectangle())
  }
}
#endif
