// SPDX-License-Identifier: Apache-2.0
use up_rust::{LoanRequest, RouteHandle, UAttributes};

fn forge_loan_request<'a>(route: RouteHandle, attributes: &'a UAttributes) -> LoanRequest<'a> {
    LoanRequest {
        route,
        attributes,
        payload_len: None,
    }
}

fn main() {
    let _ = forge_loan_request;
}
