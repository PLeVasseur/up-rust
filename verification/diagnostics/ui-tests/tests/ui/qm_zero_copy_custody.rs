// SPDX-License-Identifier: Apache-2.0
use up_rust::{FilledLoan, ReadLoan, WriteLoan};

fn filled_loan_use_after_commit(loan: FilledLoan<'_>) {
    let _ = loan.commit();
    let _ = loan.payload_len();
}

fn read_loan_use_after_return(loan: ReadLoan<'_>) {
    let _ = loan.return_loan();
    let _ = loan.payload_len();
}

fn read_loan_slice_escapes_closure<'a>(loan: &'a ReadLoan<'a>) -> Option<&'a [u8]> {
    let mut escaped = None;
    let _ = loan.with_payload(|payload| {
        escaped = payload;
    });
    escaped
}

fn write_loan_use_after_move(loan: WriteLoan<'_>) {
    let moved = loan;
    let _ = loan.payload_len();
    let _ = moved.payload_len();
}

fn main() {
    let _ = (
        filled_loan_use_after_commit,
        read_loan_use_after_return,
        read_loan_slice_escapes_closure,
        write_loan_use_after_move,
    );
}
