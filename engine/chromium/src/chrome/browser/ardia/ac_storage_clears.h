// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_STORAGE_CLEARS_H_
#define CHROME_BROWSER_ARDIA_AC_STORAGE_CLEARS_H_

#include <cstdint>
#include <map>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/callback.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace ardia {

inline GURL SiteOf(std::string_view spec) {
  GURL url(spec);
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.host().empty()) {
    return GURL();
  }
  return url::Origin::Create(url).GetURL();
}

inline std::string RegistrableDomainOf(const GURL& site) {
  std::string domain = net::registry_controlled_domains::GetDomainAndRegistry(
      site, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  return domain.empty() ? std::string(site.host()) : domain;
}

class StorageClears : public ProfileState {
 public:
  using ProfileState::ProfileState;

  struct Mark {
    uint64_t every_site = 0;
    uint64_t this_site = 0;
    bool operator==(const Mark&) const = default;
  };

  Mark MarkFor(const std::string& domain) const {
    auto site = sites_.find(domain);
    return {every_site_, site == sites_.end() ? 0 : site->second};
  }

  bool Clearing(const std::string& domain) const {
    auto site = clearing_sites_.find(domain);
    return clearing_every_site_ > 0 ||
           (site != clearing_sites_.end() && site->second > 0);
  }

  bool StillAsMarked(const std::string& domain, const Mark& mark) const {
    return MarkFor(domain) == mark && !Clearing(domain);
  }

  void BeganEverySite() {
    ++every_site_;
    ++clearing_every_site_;
  }

  void EndedEverySite() {
    ++every_site_;
    if (clearing_every_site_ > 0) {
      --clearing_every_site_;
    }
  }

  void BeganSite(const std::string& domain) {
    ++sites_[domain];
    ++clearing_sites_[domain];
  }

  void EndedSite(const std::string& domain) {
    ++sites_[domain];
    auto site = clearing_sites_.find(domain);
    if (site != clearing_sites_.end() && --site->second <= 0) {
      clearing_sites_.erase(site);
    }
  }

  void BeganWrite(const std::string& domain) {
    ++writes_in_flight_all_;
    ++writes_in_flight_[domain];
  }

  void EndedWrite(const std::string& domain) {
    if (writes_in_flight_all_ > 0) {
      --writes_in_flight_all_;
    }
    auto site = writes_in_flight_.find(domain);
    if (site != writes_in_flight_.end() && --site->second <= 0) {
      writes_in_flight_.erase(site);
    }
    FlushWaiters(domain);
  }

  void WhenSiteWritesDrained(const std::string& domain,
                             base::OnceCallback<void()> ready) {
    if (!HasWritesFor(domain)) {
      std::move(ready).Run();
      return;
    }
    site_waiters_[domain].push_back(std::move(ready));
  }

  void WhenAllWritesDrained(base::OnceCallback<void()> ready) {
    if (writes_in_flight_all_ == 0) {
      std::move(ready).Run();
      return;
    }
    all_waiters_.push_back(std::move(ready));
  }

 private:
  bool HasWritesFor(const std::string& domain) const {
    auto site = writes_in_flight_.find(domain);
    return site != writes_in_flight_.end() && site->second > 0;
  }

  void FlushWaiters(const std::string& domain) {
    if (!HasWritesFor(domain)) {
      auto it = site_waiters_.find(domain);
      if (it != site_waiters_.end()) {
        std::vector<base::OnceCallback<void()>> ready = std::move(it->second);
        site_waiters_.erase(it);
        for (base::OnceCallback<void()>& callback : ready) {
          std::move(callback).Run();
        }
      }
    }
    if (writes_in_flight_all_ == 0 && !all_waiters_.empty()) {
      std::vector<base::OnceCallback<void()>> ready = std::move(all_waiters_);
      all_waiters_.clear();
      for (base::OnceCallback<void()>& callback : ready) {
        std::move(callback).Run();
      }
    }
  }

  uint64_t every_site_ = 0;
  int clearing_every_site_ = 0;
  int writes_in_flight_all_ = 0;
  std::map<std::string, uint64_t> sites_;
  std::map<std::string, int> clearing_sites_;
  std::map<std::string, int> writes_in_flight_;
  std::map<std::string, std::vector<base::OnceCallback<void()>>> site_waiters_;
  std::vector<base::OnceCallback<void()>> all_waiters_;
};

}

#endif
