#pragma once
#include "url/gurl.h"
namespace net {
class SchemefulSite {
 public:
  SchemefulSite() = default;
  explicit SchemefulSite(const GURL& url) : url_(url) {}
  GURL GetURL() const { return url_; }
  bool operator==(const SchemefulSite& other) const { return url_.spec() == other.url_.spec(); }

 private:
  GURL url_;
};
}
