#pragma once

#include <string>

#include "components/password_manager/core/browser/password_store/stored_credential.h"

namespace ardia {

inline std::string PasswordLoginRevision(
    const password_manager::StoredCredential& credential,
    bool account) {
  if (!credential.primary_key) {
    return {};
  }
  return std::string(account ? "a:" : "p:") +
         std::to_string(credential.primary_key->value()) + ":" +
         std::to_string(credential.date_password_modified.ToDeltaSinceWindowsEpoch().InMicroseconds());
}

}
