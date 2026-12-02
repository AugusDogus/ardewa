#pragma once
#include <string>
#include "url/gurl.h"
namespace net {
struct SchemefulSite {
  SchemefulSite() = default;
  explicit SchemefulSite(const GURL& url) : spec(url.spec()) {}
  std::string spec;
};
}
