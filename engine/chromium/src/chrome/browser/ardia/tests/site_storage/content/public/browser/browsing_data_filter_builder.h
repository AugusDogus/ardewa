#pragma once
#include <memory>
#include <string>
#include <utility>
#include "net/cookies/cookie_partition_key_collection.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
namespace content {
class BrowsingDataFilterBuilder {
 public:
  enum class Mode { kDelete, kPreserve };
  static std::unique_ptr<BrowsingDataFilterBuilder> Create(Mode) {
    return std::make_unique<BrowsingDataFilterBuilder>();
  }
  void AddRegisterableDomain(const std::string& registrable) { domain = registrable; }
  void SetCookiePartitionKeyCollection(net::CookiePartitionKeyCollection collection) {
    partitions = std::move(collection);
  }
  network::mojom::CookieDeletionFilterPtr BuildCookieDeletionFilter() {
    auto filter = network::mojom::CookieDeletionFilter::New();
    filter->domain = domain;
    filter->cookie_partition_key_collection = partitions;
    return filter;
  }
  std::string domain;
  net::CookiePartitionKeyCollection partitions;
};
}
