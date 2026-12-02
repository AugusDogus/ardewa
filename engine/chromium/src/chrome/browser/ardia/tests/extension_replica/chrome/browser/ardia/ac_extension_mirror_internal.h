#pragma once
#include <string>
#include <string_view>
#include "base/memory/scoped_refptr.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_id.h"
#include "extensions/common/mojom/api_permission_id.mojom-shared.h"
namespace ardia::mirror {
inline Profile* PrimaryProfile(const Call& call) { return call.profile(); }
inline Profile* PrimaryProfile(content::BrowserContext* context) { return static_cast<Profile*>(context); }
inline bool ForPrivateSession(const Call&) { return false; }
inline scoped_refptr<const extensions::Extension> EnabledExtension(Profile*, const std::string& id) {
  return scoped_refptr<const extensions::Extension>(new extensions::Extension(id));
}
inline scoped_refptr<const extensions::Extension> CallerExtension(Call& call, Reply&) {
  return EnabledExtension(call.profile(), call.String("id"));
}
inline scoped_refptr<const extensions::Extension> ExtensionFor(Call& call, Reply& reply,
                                                               extensions::mojom::APIPermissionID,
                                                               std::string_view) {
  return CallerExtension(call, reply);
}
}
