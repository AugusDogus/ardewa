// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_EXTENSION_MIRROR_INTERNAL_H_
#define CHROME_BROWSER_ARDIA_AC_EXTENSION_MIRROR_INTERNAL_H_

#include <string>
#include <string_view>

#include "base/memory/scoped_refptr.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_id.h"
#include "extensions/common/mojom/api_permission_id.mojom-shared.h"

class Profile;

namespace content {
class BrowserContext;
}

namespace ardia::mirror {

Profile* PrimaryProfile(const Call& call);

Profile* PrimaryProfile(content::BrowserContext* context);

bool ForPrivateSession(const Call& call);

scoped_refptr<const extensions::Extension> EnabledExtension(
    Profile* profile,
    const std::string& id);

scoped_refptr<const extensions::Extension> CallerExtension(Call& call,
                                                           Reply& reply);

scoped_refptr<const extensions::Extension> ExtensionFor(
    Call& call,
    Reply& reply,
    extensions::mojom::APIPermissionID permission,
    std::string_view permission_name);


}

#endif
