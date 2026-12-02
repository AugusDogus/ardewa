// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_token_grants.h"

#include <cmath>
#include <utility>

#include "base/containers/span.h"
#include "crypto/secure_util.h"

namespace ardia {

namespace {

bool GrantIdByte(char c) {
  return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
         (c >= '0' && c <= '9') || c == '-' || c == '_' || c == '.' ||
         c == ':';
}

bool LiveAt(const std::optional<double>& until, double now) {
  return !until || *until > now;
}

}

TokenGrants::TokenGrants() = default;
TokenGrants::~TokenGrants() = default;

bool TokenGrants::ValidGrantId(std::string_view grant) {
  if (grant.empty() || grant.size() > kMaxTokenGrantIdBytes) {
    return false;
  }
  for (char c : grant) {
    if (!GrantIdByte(c)) {
      return false;
    }
  }
  return true;
}

std::optional<std::string> TokenGrants::Issue(std::string_view grant,
                                              std::optional<double> until,
                                              double now,
                                              std::string fresh_token) {
  std::optional<Issued> issued =
      IssueInstance(grant, until, now, std::move(fresh_token));
  return issued ? std::optional<std::string>(std::move(issued->token))
                : std::nullopt;
}

std::optional<TokenGrants::Issued> TokenGrants::IssueInstance(
    std::string_view grant,
    std::optional<double> until,
    double now,
    std::string fresh_token) {
  if (!ValidGrantId(grant) || fresh_token.empty() || !std::isfinite(now) ||
      (until && (!std::isfinite(*until) || *until <= now))) {
    return std::nullopt;
  }
  auto found = grants_.find(grant);
  if (found != grants_.end() && LiveAt(found->second.until, now)) {
    found->second.until = until;
    return Issued{found->second.token, found->second.generation, false};
  }
  bool replaced_expired = false;
  if (found != grants_.end()) {
    grants_.erase(found);
    replaced_expired = true;
  }
  if (grants_.size() >= kMaxTokenGrants) {
    return std::nullopt;
  }
  for (const auto& [id, held] : grants_) {
    if (held.token == fresh_token) {
      return std::nullopt;
    }
  }
  const uint64_t generation = next_generation_++;
  std::string token = fresh_token;
  grants_.emplace(std::string(grant),
                  Grant{std::move(fresh_token), until, generation});
  return Issued{std::move(token), generation, replaced_expired};
}

bool TokenGrants::UpdateDeadline(std::string_view grant,
                                 std::optional<double> until,
                                 double now) {
  if (!ValidGrantId(grant) || !std::isfinite(now) ||
      (until && (!std::isfinite(*until) || *until <= now))) {
    return false;
  }
  auto found = grants_.find(grant);
  if (found == grants_.end() || !LiveAt(found->second.until, now)) {
    return false;
  }
  found->second.until = until;
  return true;
}

bool TokenGrants::Revoke(std::string_view grant) {
  auto found = grants_.find(grant);
  if (found == grants_.end()) {
    return false;
  }
  grants_.erase(found);
  return true;
}

std::optional<std::string> TokenGrants::GrantFor(std::string_view token,
                                                 double now) const {
  std::optional<Match> match = MatchFor(token, now);
  return match ? std::optional<std::string>(std::move(match->grant))
               : std::nullopt;
}

std::optional<TokenGrants::Match> TokenGrants::MatchFor(std::string_view token,
                                                        double now) const {
  std::optional<Match> match;
  for (const auto& [id, held] : grants_) {
    const bool same = held.token.size() == token.size() &&
                      crypto::SecureMemEqual(base::as_byte_span(held.token),
                                             base::as_byte_span(token));
    if (same && !match && LiveAt(held.until, now)) {
      match = Match{id, held.generation};
    }
  }
  return match;
}

bool TokenGrants::Live(std::string_view grant, double now) const {
  auto found = grants_.find(grant);
  return found != grants_.end() && LiveAt(found->second.until, now);
}

bool TokenGrants::LiveInstance(std::string_view grant,
                               uint64_t generation,
                               double now) const {
  auto found = grants_.find(grant);
  return found != grants_.end() && found->second.generation == generation &&
         LiveAt(found->second.until, now);
}

std::vector<std::string> TokenGrants::TakeExpired(double now) {
  std::vector<std::string> expired;
  for (auto it = grants_.begin(); it != grants_.end();) {
    if (LiveAt(it->second.until, now)) {
      ++it;
      continue;
    }
    expired.push_back(it->first);
    it = grants_.erase(it);
  }
  return expired;
}

std::optional<double> TokenGrants::NextDeadline() const {
  std::optional<double> next;
  for (const auto& [id, held] : grants_) {
    if (held.until && (!next || *held.until < *next)) {
      next = held.until;
    }
  }
  return next;
}

void TokenGrants::Clear() {
  grants_.clear();
}

}
