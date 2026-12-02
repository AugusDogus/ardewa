#pragma once
#include <optional>
#include <string>
#include "base/types/expected.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/base/schemeful_site.h"
#include "url/gurl.h"
namespace net {
class CookiePartitionKey {
 public:
  static base::expected<std::optional<CookiePartitionKey>, std::string> FromStorage(const std::string& site,
                                                                                     bool cross_site) {
    if (site.empty()) return std::optional<CookiePartitionKey>();
    GURL url(site);
    if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.host().empty()) {
      return base::unexpected<std::string>("invalid partition site");
    }
    const std::string registrable = registry_controlled_domains::GetDomainAndRegistry(
        url, registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
    if (!registrable.empty() && registrable != url.host()) {
      return base::unexpected<std::string>("non-canonical partition site");
    }
    CookiePartitionKey key;
    key.site_ = SchemefulSite(url);
    key.cross_site = cross_site;
    return std::optional<CookiePartitionKey>(key);
  }
  const SchemefulSite& site() const { return site_; }
  bool IsSerializeable() const { return site_.GetURL().is_valid(); }
  bool operator==(const CookiePartitionKey&) const = default;
  SchemefulSite site_;
  bool cross_site = false;
};
}
