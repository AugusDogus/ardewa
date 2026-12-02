#pragma once
#include <string_view>

namespace crypto {
inline int g_secure_compares = 0;

inline bool SecureMemEqual(std::string_view a, std::string_view b) {
  ++g_secure_compares;
  if (a.size() != b.size()) {
    return false;
  }
  unsigned char diff = 0;
  for (size_t i = 0; i < a.size(); ++i) {
    diff |= static_cast<unsigned char>(a[i] ^ b[i]);
  }
  return diff == 0;
}
}
