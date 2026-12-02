#pragma once
#include <compare>
#include <string>
namespace net {
struct CookiePartitionKey {
  std::string site;
  auto operator<=>(const CookiePartitionKey&) const = default;
};
}
