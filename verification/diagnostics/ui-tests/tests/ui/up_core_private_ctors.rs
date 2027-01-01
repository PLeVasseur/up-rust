// SPDX-License-Identifier: Apache-2.0
use up_core::{AuthorityName, EntityId, UUri, UUID};

fn main() {
    let _bad_auth = AuthorityName {
        octets: [0u8; 128],
        byte_len: 0,
    };
    let _bad_uuid = UUID { bytes: [0u8; 16] };
    let _bad_uuri = UUri {
        authority_field: AuthorityName::empty(),
        entity_field: EntityId::from_parts(1, 1),
        major_field: 1,
        resource_field: 0x8001,
    };
}
