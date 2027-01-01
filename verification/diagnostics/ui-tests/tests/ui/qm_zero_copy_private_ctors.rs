// SPDX-License-Identifier: Apache-2.0
use up_rust::ZeroCopyDomain;

fn forge_zero_copy_domain() -> ZeroCopyDomain {
    ZeroCopyDomain(7)
}

fn main() {
    let _ = forge_zero_copy_domain;
}
