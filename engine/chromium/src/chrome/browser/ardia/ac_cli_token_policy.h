// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_POLICY_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_POLICY_H_

#include <memory>
#include <string>
#include <string_view>

#include "ardia/core/ac_content_hooks.h"
#include "base/functional/callback_forward.h"
#include "base/values.h"

class GURL;

namespace content {
class DevToolsAgentHost;
class DevToolsAgentHostClient;
class RenderFrameHost;
class WebContents;
}

namespace ardia {

std::unique_ptr<ArdiaDevToolsTokenClient> CreateTokenClient(
    content::DevToolsAgentHostClient* client,
    content::DevToolsAgentHost* host,
    std::string grant,
    base::RepeatingCallback<bool()> still_live,
    base::RepeatingClosure close);

bool IsTokenClient(content::DevToolsAgentHostClient* root_client);

int CloseTokenClientsOf(std::string_view grant);

bool TokenRefusedUrl(const GURL& url);

bool TokenContentsRefused(content::WebContents* contents);

bool TokenFrameRefused(content::RenderFrameHost* frame);

bool TokenTargetRefused(content::DevToolsAgentHost* host);

bool TokenClientMayAttach(content::DevToolsAgentHostClient* root_client,
                          content::DevToolsAgentHost* host);

base::DictValue TokenCommandTotals();

}

#endif
