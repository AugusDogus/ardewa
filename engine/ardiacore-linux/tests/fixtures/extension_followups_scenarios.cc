#include <cstdio>
#include <string>

#include "ardia/linux/ac_linux_extension_shortcuts.h"

namespace shortcuts = ardia::linux_extension_shortcuts;

namespace {

int failures = 0;

void Expect(bool condition, const char* what) {
  if (condition) return;
  std::printf("FAILED: %s\n", what);
  ++failures;
}

constexpr int kShift = 1 << 1;
constexpr int kControl = 1 << 2;
constexpr int kAlt = 1 << 3;

void ShortcutBookScenarios() {
  shortcuts::ShortcutBook book;
  const shortcuts::Key action{'Y', kControl | kShift};
  const shortcuts::Key named{'K', kAlt | kShift};
  const shortcuts::Key legacy{'U', kControl | kShift};
  const std::string id(32, 'a');
  const std::string other(32, 'b');
  book.Register(action, id, "_execute_action");
  book.Register(named, id, "toggle-feature");
  book.Register(legacy, other, "_execute_browser_action");

  shortcuts::Decision decision = book.Decide(action, false, false);
  Expect(decision.route == shortcuts::Route::kAction && decision.extension_id == id, "action shortcut opens the action");
  decision = book.Decide(action, true, false);
  Expect(decision.route == shortcuts::Route::kSwallow, "a held action key is swallowed instead of reopening");
  decision = book.Decide(legacy, false, false);
  Expect(decision.route == shortcuts::Route::kAction && decision.extension_id == other, "browser action alias opens the action");
  decision = book.Decide(named, false, false);
  Expect(decision.route == shortcuts::Route::kCommand && decision.command == "toggle-feature", "named command dispatches");
  decision = book.Decide(named, true, false);
  Expect(decision.route == shortcuts::Route::kCommand, "named commands repeat like Chromium");
  decision = book.Decide(shortcuts::Key{'Y', kControl}, false, false);
  Expect(decision.route == shortcuts::Route::kNone, "modifiers must match exactly");

  decision = book.Decide(action, false, true);
  Expect(decision.route == shortcuts::Route::kNone && decision.extension_id.empty(), "an Ardia shortcut is never shadowed by an action");
  decision = book.Decide(named, false, true);
  Expect(decision.route == shortcuts::Route::kNone, "an Ardia shortcut is never shadowed by a command");

  book.Unregister(named);
  Expect(!book.Contains(named) && book.Decide(named, false, false).route == shortcuts::Route::kNone, "unregistered commands stop");
  book.Register(action, other, "renamed");
  decision = book.Decide(action, false, false);
  Expect(decision.route == shortcuts::Route::kCommand && decision.extension_id == other, "re-registration replaces the target");
  Expect(book.size() == 2, "book size");

  Expect(shortcuts::IsActionCommand("_execute_action") && shortcuts::IsActionCommand("_execute_page_action") &&
             shortcuts::IsActionCommand("_execute_browser_action"),
         "action command names");
  Expect(!shortcuts::IsActionCommand("_execute_side_panel") && !shortcuts::IsActionCommand(""), "other names are commands");
}

}

int main() {
  ShortcutBookScenarios();
  if (failures) return 1;
  std::printf("extension follow-up scenarios passed\n");
  return 0;
}
