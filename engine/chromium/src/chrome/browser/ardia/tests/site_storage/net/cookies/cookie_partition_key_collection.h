#pragma once
#include <algorithm>
#include <string>
#include <vector>
#include "base/containers/flat_set.h"
#include "net/base/schemeful_site.h"
#include "net/cookies/cookie_partition_key.h"
namespace net {
class CookiePartitionKeyCollection {
 public:
  CookiePartitionKeyCollection() = default;
  explicit CookiePartitionKeyCollection(base::flat_set<CookiePartitionKey> keys)
      : keys_(keys.begin(), keys.end()) {}
  static CookiePartitionKeyCollection MatchesSite(const SchemefulSite& site) {
    base::flat_set<CookiePartitionKey> keys;
    keys.insert(CookiePartitionKey{site.spec});
    return CookiePartitionKeyCollection(std::move(keys));
  }
  const std::vector<CookiePartitionKey>& PartitionKeys() const { return keys_; }
  bool Contains(const std::string& site) const {
    return std::ranges::any_of(keys_, [&](const CookiePartitionKey& k) { return k.site == site; });
  }

 private:
  std::vector<CookiePartitionKey> keys_;
};
}
