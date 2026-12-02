// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_GRANTS_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_GRANTS_H_

#include <cstddef>
#include <cstdint>
#include <functional>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace ardia {

inline constexpr size_t kMaxTokenGrants = 64;
inline constexpr size_t kMaxTokenGrantIdBytes = 64;

class TokenGrants {
 public:
  TokenGrants();
  ~TokenGrants();
  TokenGrants(const TokenGrants&) = delete;
  TokenGrants& operator=(const TokenGrants&) = delete;

  static bool ValidGrantId(std::string_view grant);

  struct Issued {
    std::string token;
    uint64_t generation = 0;
    bool replaced_expired = false;
  };

  struct Match {
    std::string grant;
    uint64_t generation = 0;
  };

  std::optional<std::string> Issue(std::string_view grant,
                                   std::optional<double> until,
                                   double now,
                                   std::string fresh_token);
  std::optional<Issued> IssueInstance(std::string_view grant,
                                      std::optional<double> until,
                                      double now,
                                      std::string fresh_token);
  bool UpdateDeadline(std::string_view grant,
                      std::optional<double> until,
                      double now);
  bool Revoke(std::string_view grant);
  std::optional<std::string> GrantFor(std::string_view token,
                                      double now) const;
  std::optional<Match> MatchFor(std::string_view token, double now) const;
  bool Live(std::string_view grant, double now) const;
  bool LiveInstance(std::string_view grant,
                    uint64_t generation,
                    double now) const;
  std::vector<std::string> TakeExpired(double now);
  std::optional<double> NextDeadline() const;
  void Clear();
  size_t size() const { return grants_.size(); }

 private:
  struct Grant {
    std::string token;
    std::optional<double> until;
    uint64_t generation = 0;
  };

  uint64_t next_generation_ = 1;
  std::map<std::string, Grant, std::less<>> grants_;
};

}

#endif
