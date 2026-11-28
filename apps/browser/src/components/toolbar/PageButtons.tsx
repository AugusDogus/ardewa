import { Button } from "../ui";
import { useIsBookmarked } from "../../state/browser/hooks";
import { toggleBookmarkOfTab } from "../../state/bookmarks/actions";
import { useBookmarksShown } from "../../state/bookmarks/hooks";
import { copyPageUrl } from "../../state/site/selection";
import { useShortcutHint, withShortcut } from "../../state/commands/commandShortcuts";
import type { ToolbarPalette } from "../ui/toolbarColors";

type PageButtonProps = { tab: { id: string; url: string }; palette: ToolbarPalette; windowId: string };

export function PageButton(props: PageButtonProps) {
  return useBookmarksShown() ? <BookmarkButton {...props} /> : <CopyUrlButton {...props} />;
}

export function CopyUrlButton({ tab, palette }: PageButtonProps) {
  const copyHint = useShortcutHint("copyUrl");
  return <Button variant="icon" toolbar palette={palette} icon="link" look="field" onPress={() => void copyPageUrl(tab.id)} tooltip={withShortcut("Copy URL", copyHint)} />;
}

export function BookmarkButton({ tab, palette, windowId }: PageButtonProps) {
  const bookmarkHint = useShortcutHint("bookmarkPage");
  const bookmarked = useIsBookmarked(tab.url);
  return (
    <Button variant="icon" toolbar palette={palette} icon={bookmarked ? "bookmark.fill" : "bookmark"} look="field" onPress={() => toggleBookmarkOfTab(windowId, tab.id)} tooltip={bookmarked ? "Remove Bookmark" : withShortcut("Bookmark This Page", bookmarkHint)} />
  );
}
