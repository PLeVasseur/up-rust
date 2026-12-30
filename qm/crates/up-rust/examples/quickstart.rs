// SPDX-License-Identifier: Apache-2.0
//! `up-rust` quickstart: a status, a message with the application's own codec, a listener, and the
//! three ways to send.
//!
//! Run it from the repository root:
//!
//! ```text
//! cargo run --manifest-path qm/Cargo.toml --example quickstart
//! ```

use std::error::Error;
use std::sync::Arc;

// Compile the example executor here without enabling a runtime in the SDK.
#[path = "../src/rt.rs"]
pub mod rt;
use rt::block_on;
use up_rust::{
    AdmissionPath, BoxFuture, EncodingId, InMemoryTransport, LoanRequest, OwnedBudget, OwnedFrame,
    OwnedRouteConfig, RouteDirection, RouteSetup, TransportHandle, TransportId, UAttributes, UCode,
    UListener, UMessage, UOwnedTransport, UStatus, UTransport, UUri, UZeroCopyByteTransport,
    UuidGenerator, WireDecoder, WireEncoder, forward_loan,
};

/// The application's codec. A real one comes from a wire crate; `up-rust` has none.
struct Text;

const TEXT: EncodingId = EncodingId(0xF000);

impl WireEncoder<str> for Text {
    fn encode(&self, value: &str, out: &mut Vec<u8>) -> Result<(), UStatus> {
        out.extend_from_slice(value.as_bytes());
        Ok(())
    }
}

impl WireDecoder<String> for Text {
    fn decode(&self, bytes: &[u8]) -> Result<String, UStatus> {
        String::from_utf8(bytes.to_vec())
            .map_err(|_| UStatus::fail(UCode::InvalidArgument, "the payload is not UTF-8"))
    }
}

struct Printer;

impl UListener for Printer {
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match message.decode(&Text) {
                Ok(text) => println!("listener: {text:?} from {}", message.attributes().source()),
                Err(status) => println!("listener: {status}"),
            }
        })
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    // Statuses.
    let missing = UStatus::fail(UCode::NotFound, "no such entity");
    println!("status: {} or {missing}", UStatus::ok());

    // A header names the topic and says how the payload is encoded.
    struct ExampleDraw;
    impl up_rust::platform::EntropySource for ExampleDraw {
        fn fill_u64(&self) -> Result<u64, up_rust::UStatus> {
            Ok(42)
        }
    }
    // Example only. Supply a vetted entropy source in production.
    let ids = UuidGenerator::with_providers(
        std::sync::Arc::new(up_rust::platform::SystemWallClock),
        std::sync::Arc::new(ExampleDraw),
    );
    let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
    let header = || -> Result<UAttributes, Box<dyn Error>> {
        Ok(UAttributes::publish(ids.generate()?, topic.clone())?.with_encoding(TEXT))
    };

    let bus = Arc::new(InMemoryTransport::try_new(TransportId(1))?);
    let handle = TransportHandle::new(TransportId(1))
        .with_classic(bus.clone())?
        .with_owned(bus.clone())?
        .with_zero_copy(bus.clone())?;
    println!("handle: {:?}", handle.capabilities());

    // Classic: send a message, and a listener gets it.
    let listener = block_on(bus.register_listener(&topic, None, Arc::new(Printer)))?;
    block_on(handle.send_owned(UMessage::encode(header()?, "classic", &Text)?))?;
    block_on(listener.drain())?;

    // Owned: reserve room on a prepared route, then hand the frame over.
    let budget = OwnedBudget::new()
        .with_sender_limit(1)
        .with_receiver_limit(4)
        .with_return_limit(4)
        .with_work_limit(8)
        .with_max_payload_bytes(256);
    let both = RouteDirection::Bidirectional;
    let route = bus.prepare_owned_route(OwnedRouteConfig::new(both, &topic, None, budget)?)?;
    let frame = OwnedFrame::from(UMessage::encode(header()?, "owned", &Text)?);
    block_on(
        block_on(bus.reserve_owned(route, frame.try_payload_len()?))?
            .commit(frame)
            .map_err(|e| e.abandon())?,
    )?;
    let received = block_on(bus.receive_owned(route))?.try_into_message()?;
    println!("owned: {:?}", received.decode(&Text)?);

    // Zero-copy: write into the loaned slot, publish it, read it in place.
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, both, 64, 256)?;
    let route = bus.prepare_loan_route(setup)?;
    let (header, text) = (header()?, b"zero-copy");
    let request = LoanRequest::new(route, &header, Some(text.len()))?;
    let filled = block_on(bus.reserve_loan(request))?
        .write_all(text)
        .map_err(|refused| refused.abandon())?;
    block_on(filled.commit()?)?;

    // Another transport gets the frame with one copy, because it has memory of its own.
    let other = InMemoryTransport::try_new(TransportId(2))?;
    let there = other.prepare_loan_route(setup)?;
    let loan = block_on(bus.receive_loan(route))?;
    let path = block_on(forward_loan(loan, &other, there)).map_err(|refused| refused.abandon())?;
    let loan = block_on(other.receive_loan(there))?;
    let text = loan.with_payload(|payload| payload.map(|bytes| Text.decode(bytes)))?;
    println!(
        "zero-copy: {:?} after {} copy",
        text.transpose()?,
        path.copies()
    );
    loan.return_loan().map_err(|refused| refused.abandon())?;

    println!("quickstart OK");
    Ok(())
}
