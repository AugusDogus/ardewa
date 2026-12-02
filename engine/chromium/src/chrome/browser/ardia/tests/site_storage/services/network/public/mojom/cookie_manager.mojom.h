#pragma once
#include <algorithm>
#include <cstdint>
#include <memory>
#include <string>
#include <utility>
#include <vector>
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/cookie_partition_key_collection.h"
#include "site_storage_tasks.h"
#include "url/gurl.h"
namespace network::mojom {
struct CookieDeletionFilter {
  static std::unique_ptr<CookieDeletionFilter> New() { return std::make_unique<CookieDeletionFilter>(); }
  std::string domain;
  net::CookiePartitionKeyCollection cookie_partition_key_collection;
  bool partitioned_state_only = false;
};
using CookieDeletionFilterPtr = std::unique_ptr<CookieDeletionFilter>;
struct StoredCookie {
  std::string name;
  std::string host;
  std::string partition_site;
};
class CookieManager {
 public:
  template <typename Callback>
  void DeleteCookies(CookieDeletionFilterPtr filter, Callback callback) {
    test::Post([this, filter = std::move(filter), callback = std::move(callback)]() mutable {
      auto domain_matches = [](const std::string& host, const std::string& domain) {
        if (domain.empty() || host.empty()) return false;
        const std::string reg = net::registry_controlled_domains::GetDomainAndRegistry(
            GURL("https://" + host + "/"),
            net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
        return (reg.empty() ? host : reg) == domain;
      };
      uint32_t deleted = 0;
      std::vector<StoredCookie> kept;
      for (const StoredCookie& cookie : cookies) {
        const bool match = filter->partitioned_state_only
                               ? (!cookie.partition_site.empty() &&
                                  filter->cookie_partition_key_collection.Contains(cookie.partition_site))
                               : (domain_matches(cookie.host, filter->domain) &&
                                  (cookie.partition_site.empty() ||
                                   filter->cookie_partition_key_collection.Contains(cookie.partition_site)));
        if (match) {
          ++deleted;
        } else {
          kept.push_back(cookie);
        }
      }
      cookies = std::move(kept);
      std::move(callback)(deleted);
    });
  }
  std::vector<StoredCookie> cookies;
};
}
