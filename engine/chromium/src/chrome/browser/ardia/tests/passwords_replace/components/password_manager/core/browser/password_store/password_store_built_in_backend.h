#pragma once
#include <vector>
#include "base/functional/callback.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/password_manager/core/browser/password_string.h"
namespace password_manager {
class PasswordStoreBuiltInBackend {
 public:
  virtual ~PasswordStoreBuiltInBackend() = default;
  static PasswordStoreBuiltInBackend* FromStore(PasswordStoreInterface* store);
  virtual void UpdateLoginsIfUnchangedAsync(std::vector<StoredCredential> creds,
                                             std::vector<StoredCredential> previous,
                                             base::OnceCallback<void(bool)> callback) = 0;
  virtual void AddLoginIfAbsentAsync(StoredCredential cred, base::OnceCallback<void(bool)> callback) = 0;
  virtual void RemoveLoginsIfUnchangedAsync(std::vector<StoredCredential> creds,
                                            base::OnceCallback<void(bool)> callback) = 0;
};
}
