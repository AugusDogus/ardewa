#pragma once

#include <algorithm>
#include <cstddef>
#include <map>
#include <optional>
#include <string>
#include <tuple>
#include <utility>
#include <vector>

#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "chrome/browser/ardia/ac_password_login_revision.h"
#include "components/password_manager/core/browser/password_manager_util.h"
#include "components/password_manager/core/browser/password_string.h"
#include "url/gurl.h"

namespace ardia {

inline constexpr size_t kMaxReplaceArgsBytes = 256 * 1024;
using PartialRevisions = std::map<std::string, password_manager::PasswordString>;

struct Login {
  std::string realm;
  GURL url;
  std::u16string username;
};

inline std::optional<Login> LoginAt(const std::string& origin, const std::string& username) {
  const GURL url(origin);
  if (!url.is_valid()) {
    return std::nullopt;
  }
  std::string realm = password_manager_util::GetSignonRealm(url);
  if (realm != origin + "/") {
    return std::nullopt;
  }
  return Login{std::move(realm), url, base::UTF8ToUTF16(username)};
}

inline bool SameLogin(const password_manager::StoredCredential& credential, const Login& login) {
  std::string_view origin(login.realm);
  origin.remove_suffix(1);
  return credential.username_value == login.username &&
         (credential.signon_realm == login.realm || credential.signon_realm == origin);
}

inline base::Time PasswordModified(const password_manager::StoredCredential& credential) {
  return credential.date_password_modified.is_null() ? credential.date_created
                                                     : credential.date_password_modified;
}

inline bool IsRankedLogin(const password_manager::StoredCredential& row, const Login& login) {
  return SameLogin(row, login) && !row.blocked_by_user && !row.password_value.empty();
}

inline bool RetainedLoginsAreUnchanged(
    const std::vector<password_manager::StoredCredential>& retained,
    const std::vector<password_manager::StoredCredential>& live,
    const Login& login,
    const std::u16string& password) {
  const auto key = [](const password_manager::StoredCredential& row) {
    return std::tie(row.primary_key, row.signon_realm, row.url, row.username_element,
                    row.username_value, row.password_element);
  };
  const auto matches = [&](const auto& before, const auto& after) {
    return IsRankedLogin(after, login) && key(before) == key(after) &&
           PasswordModified(before) == PasswordModified(after) &&
           before.password_value == after.password_value;
  };
  return std::ranges::all_of(retained, [&](const auto& before) {
    return std::ranges::any_of(live, [&](const auto& after) { return matches(before, after); });
  }) && std::ranges::all_of(live, [&](const auto& after) {
    return !IsRankedLogin(after, login) || after.password_value == password ||
           std::ranges::any_of(retained, [&](const auto& before) { return matches(before, after); });
  });
}

inline bool Replaceable(const password_manager::StoredCredential& credential, const Login& login) {
  return SameLogin(credential, login) && !credential.blocked_by_user &&
         !credential.federation_origin.IsValid();
}

inline bool HoldsKeyOf(const password_manager::StoredCredential& credential, const Login& login) {
  return SameLogin(credential, login) && credential.url == login.url &&
         credential.username_element.empty() && credential.password_element.empty();
}

struct Written {
  bool account;
  GURL url;
  std::string signon_realm;
  std::u16string username_element;
  std::u16string username_value;
  std::u16string password_element;
  std::string revision;

  static Written Of(const password_manager::StoredCredential& credential, bool account) {
    return Written{account,
                   credential.url,
                   credential.signon_realm,
                   credential.username_element,
                   credential.username_value,
                   credential.password_element,
                   PasswordLoginRevision(credential, account)};
  }

  bool IsFormOf(const password_manager::StoredCredential& credential) const {
    return credential.url == url && credential.signon_realm == signon_realm &&
           credential.username_element == username_element && credential.username_value == username_value &&
           credential.password_element == password_element;
  }
};

inline password_manager::PasswordString StoredPassword(const std::u16string& password) {
  std::u16string copy = password;
  password_manager::PasswordString stored(std::move(copy));
  Cleanse(copy);
  return stored;
}

inline std::optional<PartialRevisions> ReadPartialRevisions(const Call& call) {
  PartialRevisions revisions;
  const auto* entry = call.args().Find("partialRevisions");
  if (!entry) {
    return revisions;
  }
  const auto* dict = entry->GetIfDict();
  if (!dict) {
    return std::nullopt;
  }
  for (auto [revision, value] : *dict) {
    const std::string* password = value.GetIfString();
    if (revision.empty() || !password || password->empty()) {
      return std::nullopt;
    }
    std::u16string plaintext = base::UTF8ToUTF16(*password);
    revisions.emplace(revision, StoredPassword(plaintext));
    Cleanse(plaintext);
  }
  return revisions;
}

inline std::string PartialRevisionsJson(const std::vector<std::string>& revisions) {
  std::string partial = "{\"partial\":[";
  for (const std::string& revision : revisions) {
    if (partial.back() != '[') {
      partial += ',';
    }
    partial += "\"" + revision + "\"";
  }
  partial += "]}";
  return partial;
}

}
