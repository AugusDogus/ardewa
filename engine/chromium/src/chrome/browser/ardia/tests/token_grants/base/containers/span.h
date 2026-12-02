#pragma once
#include <string_view>

namespace base {
inline std::string_view as_byte_span(std::string_view text) {
  return text;
}
}
