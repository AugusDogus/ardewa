#include <cmath>
#include <cstdio>
#include <limits>
#include <optional>
#include <string>
#include <vector>

#include "chrome/browser/ardia/ac_cli_token_grants.h"

namespace {

int g_failures = 0;

void Expect(bool condition, const char* what) {
  if (!condition) {
    std::printf("FAIL: %s\n", what);
    ++g_failures;
  }
}

std::string Token(int n) {
  return "token-" + std::to_string(n) + "-abcdefghijklmnopqrstuvwxyz";
}

void AGrantedTokenIsAcceptedOnlyWhileItsApprovalLasts() {
  ardia::TokenGrants grants;
  std::optional<std::string> token =
      grants.Issue("k-approval", 130.0, 100.0, Token(1));
  Expect(token == Token(1), "a timed approval gets its own token");
  Expect(grants.GrantFor(Token(1), 129.9) == std::string("k-approval"),
         "the token names its approval before the deadline");
  Expect(!grants.GrantFor(Token(1), 130.0),
         "the token stops at the deadline, not a moment after");
  Expect(!grants.GrantFor(Token(2), 110.0), "an unknown token names nothing");
  Expect(!grants.GrantFor("", 110.0), "an empty token names nothing");
  Expect(!grants.GrantFor(Token(1).substr(0, 10), 110.0),
         "a prefix of a token names nothing");
  std::vector<std::string> expired = grants.TakeExpired(130.0);
  Expect(expired.size() == 1 && expired[0] == "k-approval",
         "the expired approval is handed back to close its sessions");
  Expect(grants.size() == 0, "an expired grant is forgotten");
}

void RevokingAGrantRefusesItsTokenAtOnce() {
  ardia::TokenGrants grants;
  grants.Issue("c42", std::nullopt, 100.0, Token(1));
  grants.Issue("k-other", std::nullopt, 100.0, Token(2));
  Expect(grants.Revoke("c42"), "a live grant is revoked");
  Expect(!grants.GrantFor(Token(1), 100.0), "a revoked token is refused");
  Expect(grants.GrantFor(Token(2), 100.0) == std::string("k-other"),
         "another approval's token still works");
  Expect(!grants.Revoke("c42"), "revoking twice finds nothing");
  Expect(!grants.Revoke("never"), "revoking an unknown grant finds nothing");
}

void AskingAgainKeepsTheTokenAndMovesTheDeadline() {
  ardia::TokenGrants grants;
  std::optional<ardia::TokenGrants::Issued> first =
      grants.IssueInstance("k-a", 130.0, 100.0, Token(1));
  Expect(first && first->token == Token(1) && !first->replaced_expired,
         "a new grant gets its own generation");
  Expect(grants.LiveInstance("k-a", first->generation, 120.0),
         "a live grant instance reports live before its deadline");
  std::optional<ardia::TokenGrants::Issued> again =
      grants.IssueInstance("k-a", 200.0, 120.0, Token(2));
  Expect(again && again->token == Token(1) &&
             again->generation == first->generation &&
             !again->replaced_expired,
         "a live grant hands out the token and generation it has");
  Expect(grants.GrantFor(Token(1), 150.0) == std::string("k-a"),
         "a renewed approval moves the deadline");
  Expect(!grants.GrantFor(Token(2), 150.0), "the unused fresh token isn't kept");
  Expect(!grants.LiveInstance("k-a", first->generation, 200.0),
         "an expired grant instance is no longer live at its deadline");
  std::optional<ardia::TokenGrants::Issued> after =
      grants.IssueInstance("k-a", 400.0, 250.0, Token(3));
  Expect(after && after->token == Token(3) && after->replaced_expired &&
             after->generation > first->generation,
         "an expired grant gets a new token and a new generation");
  Expect(!grants.LiveInstance("k-a", first->generation, 260.0),
         "the replaced generation stays dead even while the grant id is reused");
  Expect(grants.LiveInstance("k-a", after->generation, 260.0),
         "the replacement generation is live");
  Expect(!grants.GrantFor(Token(1), 260.0), "the old token stays dead");
  std::optional<ardia::TokenGrants::Match> matched =
      grants.MatchFor(Token(3), 260.0);
  Expect(matched && matched->grant == "k-a" &&
             matched->generation == after->generation,
         "matching returns both grant id and generation");
  Expect(grants.UpdateDeadline("k-a", std::nullopt, 260.0),
         "updating an existing live grant changes its deadline");
  Expect(grants.LiveInstance("k-a", after->generation, 999.0),
         "updated deadline keeps the same grant generation live");
  Expect(grants.Revoke("k-a"), "revoke removes the grant");
  Expect(!grants.UpdateDeadline("k-a", std::nullopt, 260.0),
         "updating a revoked grant never recreates it");
  Expect(grants.size() == 0, "update-only never inserts a missing grant");
}

void HostileGrantsAndDeadlinesAreRefused() {
  ardia::TokenGrants grants;
  using namespace std::string_literals;
  const std::string bad_ids[] = {""s,
                           "has space",
                           "line\nbreak",
                           "slash/",
                           "quote\"",
                           "nul\0x"s,
                           "\xe2\x80\xa8"};
  for (const std::string& id : bad_ids) {
    Expect(!grants.Issue(id, std::nullopt, 100.0, Token(1)),
           "a malformed grant id is refused");
  }
  Expect(!grants.Issue(std::string(ardia::kMaxTokenGrantIdBytes + 1, 'a'),
                       std::nullopt, 100.0, Token(1)),
         "an overlong grant id is refused");
  Expect(!grants.Issue("k", 90.0, 100.0, Token(1)),
         "a deadline already past is refused");
  Expect(!grants.Issue("k", std::numeric_limits<double>::infinity(), 100.0,
                       Token(1)),
         "an infinite deadline is refused");
  Expect(!grants.Issue("k", std::nan(""), 100.0, Token(1)),
         "a NaN deadline is refused");
  Expect(!grants.Issue("k", std::nullopt, std::nan(""), Token(1)),
         "a NaN clock is refused");
  Expect(!grants.Issue("k", std::nullopt, 100.0, ""),
         "an empty token is never issued");
  grants.Issue("k1", std::nullopt, 100.0, Token(1));
  Expect(!grants.Issue("k2", std::nullopt, 100.0, Token(1)),
         "a token already held by another grant is never reused");
  Expect(grants.size() == 1, "nothing refused was kept");
}

void GrantsAreBounded() {
  ardia::TokenGrants grants;
  for (size_t i = 0; i < ardia::kMaxTokenGrants; ++i) {
    Expect(grants.Issue("g" + std::to_string(i), std::nullopt, 100.0,
                        Token(static_cast<int>(i)))
               .has_value(),
           "grants up to the cap are issued");
  }
  Expect(!grants.Issue("over", std::nullopt, 100.0, Token(9999)),
         "a grant past the cap is refused");
  grants.Revoke("g0");
  Expect(grants.Issue("over", std::nullopt, 100.0, Token(9999)).has_value(),
         "a revoked slot is reused");
}

void TheNextDeadlineIsTheEarliest() {
  ardia::TokenGrants grants;
  Expect(!grants.NextDeadline(), "no grants, no deadline");
  grants.Issue("a", std::nullopt, 100.0, Token(1));
  Expect(!grants.NextDeadline(), "an untimed grant has no deadline");
  grants.Issue("b", 300.0, 100.0, Token(2));
  grants.Issue("c", 200.0, 100.0, Token(3));
  Expect(grants.NextDeadline() == 200.0, "the earliest deadline wins");
  grants.Clear();
  Expect(grants.size() == 0 && !grants.GrantFor(Token(1), 100.0),
         "clearing forgets every token");
}

}

int main() {
  AGrantedTokenIsAcceptedOnlyWhileItsApprovalLasts();
  RevokingAGrantRefusesItsTokenAtOnce();
  AskingAgainKeepsTheTokenAndMovesTheDeadline();
  HostileGrantsAndDeadlinesAreRefused();
  GrantsAreBounded();
  TheNextDeadlineIsTheEarliest();
  if (g_failures) {
    std::printf("%d failures\n", g_failures);
    return 1;
  }
  std::printf("token grant scenarios passed\n");
  return 0;
}
