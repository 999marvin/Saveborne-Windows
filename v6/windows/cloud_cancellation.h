#pragma once
#include "profile_store.h"
#include <memory>
#include <stdexcept>
namespace saveborne {
// The Rust ABI owns an Arc<AtomicBool>, not a C++ bool or atomic_bool. Keep the
// opaque token alive until every worker/stop-monitor call has returned.
class CloudCancellation final {
public:
    CloudCancellation():token_(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy){if(!token_)throw std::runtime_error("Cancellation unavailable");}
    const void* token()const noexcept{return token_.get();}
    void request()const noexcept{saveborne_cloud_cancel_request(token());}
    bool requested()const noexcept{return saveborne_cloud_cancel_requested(token())!=0;}
private:
    std::unique_ptr<void,decltype(&saveborne_cloud_cancel_destroy)> token_;
};
}
